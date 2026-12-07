use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute, queue,
    terminal::{
        self, BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen,
        LeaveAlternateScreen,
    },
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io;
use std::panic;

use crate::{
    buffer::Buffer,
    config::Config,
    fold::FoldState,
    git::GutterMark,
    highlight::{Highlighter, Span},
    input,
    keymap::Keymap,
    kitty::{self, ImageRequest},
    lsp_manager::{DiagnosticSeverity, LspManager},
    mode::Mode,
    notebook::Notebook,
    notebook_state::NotebookState,
    selection::Selection,
    ui,
    view::View,
};

// ---------------------------------------------------------------------------
// Termination-signal handling
// ---------------------------------------------------------------------------

/// Set by the signal handler to the number of a received catchable termination
/// signal (SIGTERM/SIGHUP/SIGINT), or 0 when none.  The run loop polls this and
/// shuts down gracefully — restoring the terminal and flushing recovery — which
/// the process otherwise can't do for these signals (and can never do for the
/// uncatchable SIGKILL).
static PENDING_SIGNAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Set once we've pushed the kitty keyboard-enhancement flags, so the matching
/// pop happens exactly once on teardown (and only when we actually pushed).
static KEYBOARD_ENHANCED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Signal handler: async-signal-safe — performs only an atomic store.
#[cfg(unix)]
extern "C" fn handle_term_signal(sig: libc::c_int) {
    PENDING_SIGNAL.store(sig, std::sync::atomic::Ordering::SeqCst);
}

/// Install handlers for the catchable termination signals.  SIGKILL and SIGSTOP
/// cannot be caught and are intentionally not listed.
#[cfg(unix)]
fn install_signal_handlers() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction =
            handle_term_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        // SA_RESETHAND: the handler fires once, then the signal reverts to its
        // default disposition.  Catching a termination signal only defers it —
        // the run loop still has to reach the point where it looks.  When the
        // loop is wedged that point never comes and `kill` appears to do
        // nothing, which is how two runaway processes survived a SIGTERM and
        // needed SIGKILL.  With this flag a second `kill` always lands.
        action.sa_flags = libc::SA_RESETHAND;
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            libc::sigaction(sig, &action, std::ptr::null_mut());
        }
    }
}

#[cfg(not(unix))]
fn install_signal_handlers() {}

/// Turns of the run loop, bumped once per iteration.  Lets the watchdog tell a
/// loop that is idle (turning over every 16 ms with nothing to do) from one
/// that is not running at all.
static LOOP_HEARTBEAT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Tear down and leave, from a thread that owns none of the editor's state.
///
/// Nothing is saved here beyond what `recovery::tick` has already flushed on
/// its debounce.  That is the deliberate trade: this path only runs when the
/// editor is unreachable — either its terminal is gone or its loop is wedged —
/// and a few seconds of unsaved edits is a far smaller loss than a process
/// that burns a core until the battery is flat.
#[cfg(unix)]
fn watchdog_exit(reason: &str) -> ! {
    // Best-effort.  If the terminal really is gone these writes go nowhere,
    // which costs nothing; if the loop merely wedged, they hand back a usable
    // terminal instead of a raw-mode one.
    let _ = restore_terminal();
    let msg = format!("sv: {reason} — exiting\n");
    unsafe {
        libc::write(libc::STDERR_FILENO, msg.as_ptr().cast(), msg.len());
        libc::_exit(128 + libc::SIGHUP);
    }
}

/// Watch the run loop from outside it.
///
/// The editor already checks for a hung-up terminal at the top of its loop,
/// and that check cannot save it: when `crossterm::event::poll` wedges, it
/// wedges *inside a single call*, so the top of the loop is never reached
/// again.  Every guard the loop performs on its own behalf shares that flaw.
/// So this runs on its own thread, where being stuck is observable rather
/// than fatal, and it watches for two things:
///
///   1. **The terminal is gone.**  Checked directly, not inferred from the
///      loop's progress — which is what makes it work while the loop is
///      wedged.  The loop is asked to shut down gracefully first (it flushes
///      recovery and restores the terminal properly); if it does not, this
///      thread leaves without it.
///   2. **A termination signal is pending and the loop is not turning over
///      to notice it.**  A deferred signal whose deferral point is
///      unreachable is an ignored signal.
///
/// Deliberately *not* watched: a fast-advancing heartbeat.  Spinning inside a
/// call freezes the heartbeat rather than racing it, so that signal would
/// have missed this bug entirely.
#[cfg(unix)]
fn spawn_watchdog() {
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;

    const TICK: Duration = Duration::from_millis(100);
    /// Consecutive ticks a hang-up must persist before it is believed.  Cheap
    /// insurance against a transient reading; the terminal is not coming back.
    const CONFIRM: u32 = 2;
    /// Ticks a loop that is still turning over gets to shut itself down.  It
    /// exits through `run()`, which flushes recovery and restores the terminal
    /// properly, so it is worth waiting for.
    const GRACE_RESPONSIVE: u32 = 10;
    /// Ticks a loop that is *not* turning over gets.  It is wedged inside a
    /// read and will never reach the point where it looks at the pending
    /// signal, so every one of these ticks is a core burning for nothing.
    const GRACE_WEDGED: u32 = 2;

    // Only a terminal can hang up in the way this guards against.  With stdin
    // redirected (`sv file < /dev/null`, a script, a harness) the same probe
    // reads as a permanent hang-up and would shut the editor down at once.
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1 {
        return;
    }

    let _ = std::thread::Builder::new()
        .name("sv-watchdog".into())
        .spawn(|| {
            let mut hung = 0u32;
            let mut stalled = 0u32;
            let mut last_beat = LOOP_HEARTBEAT.load(SeqCst);
            // The heartbeat as of the tick we asked the editor to stop, so we
            // can tell whether it has run at all since being asked.
            let mut beat_when_asked = 0u64;
            loop {
                std::thread::sleep(TICK);
                let beat = LOOP_HEARTBEAT.load(SeqCst);

                if stdin_hung_up() {
                    hung += 1;
                    if hung == CONFIRM {
                        // Ask nicely first: a loop that is still running takes
                        // this and leaves through the ordinary exit path.
                        PENDING_SIGNAL.store(libc::SIGHUP, SeqCst);
                        beat_when_asked = beat;
                    } else if hung > CONFIRM {
                        let responsive = beat != beat_when_asked;
                        let grace = if responsive { GRACE_RESPONSIVE } else { GRACE_WEDGED };
                        if hung >= CONFIRM + grace {
                            watchdog_exit("terminal hung up and the run loop did not stop");
                        }
                    }
                } else {
                    hung = 0;
                }

                // Independently: a termination signal was delivered and the
                // loop is not turning over to notice it.  A deferred signal
                // whose deferral point is unreachable is an ignored signal.
                stalled = if beat == last_beat { stalled + 1 } else { 0 };
                last_beat = beat;
                if PENDING_SIGNAL.load(SeqCst) != 0 && stalled >= GRACE_RESPONSIVE {
                    watchdog_exit("termination signal went unhandled by a stalled run loop");
                }
            }
        });
}

#[cfg(not(unix))]
fn spawn_watchdog() {}

/// Path of the key-event debug log (used only when `SV_DEBUG_KEYS` is set).
/// In the owner-only state dir: it holds everything typed, secrets included.
fn key_debug_log_path() -> std::path::PathBuf {
    crate::config::state_dir().unwrap_or_else(std::env::temp_dir).join("keys.log")
}

/// Append a received key event to the debug log (best-effort).
fn log_key_event(key: &crossterm::event::KeyEvent) {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    if let Ok(mut f) = opts.open(key_debug_log_path()) {
        let _ = writeln!(f, "{key:?}");
    }
}

/// The pending termination signal, if one has been received.
fn pending_signal() -> Option<i32> {
    match PENDING_SIGNAL.load(std::sync::atomic::Ordering::SeqCst) {
        0 => None,
        s => Some(s),
    }
}

/// True when stdin's controlling terminal has hung up (`POLLHUP`) — the
/// slave pty is still open but its master side has closed. A process
/// orphaned from its terminal session (e.g. reparented to init/launchd
/// before the terminal closed) never receives `SIGHUP` for this, and
/// crossterm's own `event::poll` can retry-loop forever *inside a single
/// call* reading the resulting stream of 0-byte reads — pinning a CPU core
/// indefinitely without ever returning to the caller. Checked with our own
/// zero-timeout `poll(2)` so we can detect it before ever making the call
/// that gets stuck.
#[cfg(unix)]
fn stdin_hung_up() -> bool {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
    if ready <= 0 {
        return false;
    }
    // Unambiguous: hung up, errored, or no longer a valid descriptor.
    if pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        return true;
    }
    // `POLLHUP` alone is not enough — which of these bits a hung-up pty sets
    // varies by platform, and testing only for it is why the previous version
    // of this function watched a terminal die for 34 hours without noticing.
    // Readable-with-nothing-to-read is EOF, and on a pty that means the master
    // has closed.  Asked with FIONREAD rather than an actual read, which on a
    // healthy terminal would swallow a keystroke.
    if pfd.revents & libc::POLLIN != 0 {
        let mut avail: libc::c_int = 0;
        if unsafe { libc::ioctl(libc::STDIN_FILENO, libc::FIONREAD, &mut avail) } == 0 {
            return avail == 0;
        }
    }
    false
}

#[cfg(not(unix))]
fn stdin_hung_up() -> bool {
    false
}

// ---------------------------------------------------------------------------
// Search state
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    /// Char index of every match's first char, ascending.
    pub matches: Vec<usize>,
    pub current: usize,
    /// The text `matches` was computed over.  An edit swaps the buffer's rope
    /// for another instance, which is how stale matches are recognised.
    pub searched: Option<ropey::Rope>,
    /// While the query is being typed: where the cursor was, and the query
    /// before it — what `Esc` puts back.
    pub origin: Option<(Selection, String)>,
}

impl SearchState {
    /// Chars in the query — the length of every match.
    pub fn match_len(&self) -> usize {
        self.query.chars().count()
    }

    /// True when `matches` describes `rope` as it is now.
    pub fn is_current(&self, rope: &ropey::Rope) -> bool {
        self.searched.as_ref().is_some_and(|r| r.is_instance(rope))
    }

    /// True when char `idx` of `rope` is inside a match worth highlighting.
    pub fn is_match(&self, rope: &ropey::Rope, idx: usize) -> bool {
        let before = self.matches.partition_point(|&m| m <= idx);
        before > 0 && idx < self.matches[before - 1] + self.match_len() && self.is_current(rope)
    }
}


// ---------------------------------------------------------------------------
// Grouped sub-state
// ---------------------------------------------------------------------------

/// The scratch buffer: notes that outlive a buffer switch but are never saved.
pub const SCRATCH_BUFFER: &str = "*scratch*";

/// The message log.  The one special buffer rebuilt from a live source on every
/// open, which is why it is never stashed.
pub const MESSAGES_BUFFER: &str = "*Messages*";

/// The SQL query buffer.  A `*…*` name, so nothing tries to save it.
pub const SQL_BUFFER: &str = "*sql*";
/// The version-control view's virtual identity.  It has no file behind it —
/// the repository is not a document — so it lives in the buffer list under a
/// name, like the scratch buffer.
pub const VCS_BUFFER: &str = "*git*";

/// Name prefix of the `*cell …*` buffers — a grid cell's full text opened for
/// reading (`*cell 3:price*`).  A family rather than one name, so it is matched
/// by prefix through `SourceId::is_virtual_kind`.
pub const CELL_BUFFER_PREFIX: &str = "*cell ";
/// Prefix of the buffers a commit message is written in (`*commit message*`).
pub const COMMIT_BUFFER_PREFIX: &str = "*commit ";
/// Prefix of the buffer one conflicted section is hand-edited in
/// (`*conflict 2 src/app.rs*`).  What is in it on the way out becomes that
/// section's resolution.
pub const CONFLICT_EDIT_PREFIX: &str = "*conflict ";

/// Terminal-graphics (Kitty/WezTerm) image state.
pub struct GraphicsState {
    /// Which terminal graphics backend is available (Kitty, WezTerm, or none).
    /// Detected once at startup from environment variables.
    pub terminal: kitty::GraphicsTerminal,
    /// Image draw requests collected by the last render pass.  Any view may
    /// fill this — `flush_images` places whatever is here after the draw, so a
    /// renderer that wants a raster does not have to know how images reach the
    /// terminal.
    pub pending: Vec<ImageRequest>,
    /// Whether the last flush left placements on screen.  Drives the clear
    /// pass: without it, images from a view we have since left would stay
    /// painted over the new one.
    pub placed: bool,
    /// Maps Arc-pointer-as-usize → Kitty image ID so pixel data is uploaded
    /// only once per image.  Must be cleared whenever outputs change or the
    /// terminal is resized (Kitty evicts pixel cache on resize).
    pub image_ids: std::collections::HashMap<usize, u32>,
    /// Counter for assigning unique Kitty image IDs (wraps at
    /// `kitty::MAX_PLACEHOLDER_ID`).
    pub next_id: u32,
    /// Size in cells of each image's virtual placement, by image ID, on
    /// terminals that draw images from placeholder cells.  An image wanted
    /// at another size is uploaded again under a new ID.
    pub virtual_sizes: std::collections::HashMap<u32, (u16, u16)>,
    /// What the terminal is currently showing, as `(image pointer, geometry)`
    /// per placement.  A frame whose images are identical to this needs no
    /// protocol traffic at all: re-issuing `a=d` plus one placement per image
    /// makes the terminal rescale every raster again, which is why a notebook
    /// full of figures got slower to page through the more figures it held.
    /// Cleared alongside `image_ids` wherever the pixel data behind a
    /// placement changes.
    pub last_placed: Vec<PlacementKey>,
    /// Terminal size at the last frame images were uploaded.  Used to detect
    /// resizes that invalidate Kitty's pixel cache.
    pub last_size: (u16, u16),
    /// Actual terminal cell pixel dimensions `(cell_h_px, cell_w_px)` queried
    /// from the OS via TIOCGWINSZ.  Used to size image placeholders precisely
    /// so they match what Kitty renders.  `None` until first successful query.
    pub cell_pixel_size: Option<(u16, u16)>,
}

impl GraphicsState {
    fn fresh_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = if id >= kitty::MAX_PLACEHOLDER_ID { 1 } else { id + 1 };
        id
    }
}

/// One placement as the terminal currently holds it: which image, where, how
/// big, and which source band of it.  Compared to decide whether a frame has to
/// touch the graphics protocol at all.
pub type PlacementKey = (usize, u16, u16, u16, u16, Option<(u32, u32)>);

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            terminal: kitty::GraphicsTerminal::detect(),
            pending: Vec::new(),
            placed: false,
            image_ids: std::collections::HashMap::new(),
            next_id: 1,
            virtual_sizes: std::collections::HashMap::new(),
            last_placed: Vec::new(),
            last_size: (0, 0),
            cell_pixel_size: None,
        }
    }
}

/// LSP completion-popup bookkeeping.
#[derive(Default)]
pub struct CompletionState {
    /// Word prefix at which the last completion popup was dismissed due to no
    /// matches.  While the current prefix extends this value, we skip firing new
    /// completion requests — typing more characters can only reduce results further.
    /// Cleared on Backspace, non-identifier chars, and trigger chars (`.` / `:`).
    pub suppressed_prefix: Option<String>,
    /// Absolute `items` index of the completion item awaiting a
    /// `completionItem/resolve` reply (for the `K` doc panel). At most one
    /// resolve is in flight; the reply fills this item's documentation.
    pub pending_resolve: Option<usize>,
    /// Char index the in-flight completion request was made at.
    ///
    /// A reply that arrives after the cursor has left that word is about the
    /// *previous* argument, and opening it hands the next keystrokes a list
    /// that cannot match — which then dismisses on "no matches" and suppresses
    /// every further request for that word, so typing `cm` after
    /// `plt.imshow(x, ` produced no popup at all.
    pub requested_at: Option<usize>,
    /// A `gk` documentation request that `textDocument/hover` answered with
    /// nothing, now being retried through the completion path.  See
    /// [`HoverFallback`].
    pub hover_fallback: Option<HoverFallback>,
}

/// Where a `gk` request is, once hover has come back empty.
///
/// pylsp's hover only answers when jedi's inferred definition's *name* is
/// exactly the word under the cursor, so an attribute whose definition is
/// named something else (`os.path` → `posixpath`) hovers as nothing at all —
/// while the very same symbol, asked for as a completion, resolves to a full
/// docstring.  That is the gap the user sees between `K` in the completion
/// popup and `gk` on the same identifier, so `gk` asks the second way when the
/// first says nothing.
#[derive(Debug, Clone)]
pub enum HoverFallback {
    /// A `textDocument/completion` is in flight; `word` is the label to match
    /// in the result.
    Completion { word: String },
    /// The matching item is being enriched by `completionItem/resolve`.
    Resolve { word: String, detail: Option<String> },
}

/// `gw` label-jump transient state.
#[derive(Default)]
pub struct JumpState {
    /// (char_pos, label) pairs computed when entering Jump mode.
    pub labels: Vec<(usize, String)>,
    /// Characters typed so far in Jump mode (used to filter labels).
    pub typed: String,
}

/// The transient minibuffer message plus the persistent message log that
/// powers the *Messages* special buffer.  `show` records to both, so the log
/// is complete by construction (no frame-diffing needed).
#[derive(Default)]
pub struct Messages {
    current: Option<String>,
    /// Chronological log of every message shown in the minibuffer.
    pub log: Vec<String>,
}

impl Messages {
    /// Show `msg` in the minibuffer and append it to the *Messages* log.
    pub fn show(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.log.push(msg.clone());
        self.current = Some(msg);
    }

    /// Clear the minibuffer (the log keeps everything shown so far).
    pub fn clear(&mut self) {
        self.current = None;
    }

    /// The message currently shown in the minibuffer, if any.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }
}

// ---------------------------------------------------------------------------
// Central application state
// ---------------------------------------------------------------------------

/// Background work in flight.  Each finishes on its own thread and is applied
/// by the run loop's poll; none of it ever blocks the UI.
#[derive(Default)]
pub struct Jobs {
    /// A table load.
    pub table: Option<crate::exec::table::TableLoad>,
    /// A read of the repository for the version-control view.
    pub vcs_load: Option<crate::vcs::load::RepoLoad>,
    /// A plan being applied.
    pub vcs: Option<crate::exec::vcs::VcsJob>,
    /// The branch name and gutter diff marks.
    pub git: Option<crate::git::GitRefresh>,
    /// An export.
    pub export: Option<crate::exec::ExportJob>,
    /// The live project grep, while its popup is open.
    pub grep: Option<crate::exec::grep::LiveGrep>,
}

/// Context captured when the `*sql*` query buffer is opened: switching into it
/// makes `app.buffer` that path-less buffer.
#[derive(Default)]
pub struct SqlContext {
    /// Directory a bare filename in a query resolves against.
    pub dir: Option<std::path::PathBuf>,
    /// What was on screen before — where `q` goes back to.
    pub origin: Option<crate::source::SourceId>,
}

/// The call signature shown in the minibuffer while typing arguments in
/// Insert mode (`textDocument/signatureHelp`).
#[derive(Default)]
pub struct SignatureHelp {
    /// The signature, or `None` outside a call.
    pub text: Option<String>,
    /// That call's keyword-argument names, merged into the completion popup as
    /// `name=` items (the server resolves these for calls its completion pass
    /// often does not).  Cleared with `text`.
    pub params: Vec<String>,
    /// When the last request was sent (throttle anchor).
    pub last_sent: Option<std::time::Instant>,
    /// A refresh arrived inside the throttle window; `exec::pump_signature_help`
    /// fires it once the window elapses, so the hint settles on the final cursor.
    pub deferred: bool,
}

/// Bookkeeping for `exec::poll_disk_change`.
#[derive(Default)]
pub struct DiskPoll {
    /// Earliest time of the next check (`None` = check now).
    pub next: Option<std::time::Instant>,
    /// The on-disk mtime already reported, so a change is announced once.
    pub warned: Option<std::time::SystemTime>,
}

/// Central application state.
pub struct App {
    pub buffer: Buffer,
    pub selection: Selection,
    pub scroll_row: usize,
    /// Wrapped rows of line `scroll_row` hidden above the viewport, so
    /// soft-wrapped text scrolls a row at a time (always 0 without wrap).
    pub scroll_sub: usize,
    pub scroll_col: usize,
    /// When the open file is next checked for changes made outside the editor.
    pub disk_poll: DiskPoll,
    pub mode: Mode,
    pub command_buf: String,
    /// Minibuffer message + the *Messages* log (see [`Messages`]).
    pub messages: Messages,
    pub clipboard: String,
    pub should_quit: bool,
    /// True once the first edit has been made in the current Insert session.
    /// Resets to false when leaving Insert mode. Used to coalesce undo entries.
    pub insert_session_active: bool,
    pub highlighter: Highlighter,
    pub highlight_spans: Vec<Span>,
    pub config: Config,
    pub keymap: Keymap,
    /// Loaded notebook + UI state, present when a `.ipynb` file is opened.
    pub notebook: Option<(Notebook, NotebookState)>,
    /// Every live Python kernel: one per notebook (Jupyter semantics — a `df` in
    /// one notebook must not answer a cell in another), plus the *active* one a
    /// view with no kernel of its own talks to.  Owned here rather than by the
    /// notebook so any view can reach an interpreter — see [`crate::compute`],
    /// including the rule that a view may only *borrow* a session and must
    /// tolerate it being absent, busy or restarted between frames.
    pub compute: crate::compute::ComputePool,
    /// Background work in flight, each polled once per frame by the run loop.
    pub jobs: Jobs,
    /// Where the `*sql*` query buffer resolves files and returns to.
    pub sql: SqlContext,
    /// The call-signature hint shown while typing arguments.
    pub signature: SignatureHelp,
    /// Open tabular data source + cursor state, present in the table view
    /// (`:csv`).  Mutually exclusive with `notebook`; while it is set
    /// `buffer` is a detached empty buffer, so nothing can write the data file.
    pub table: Option<crate::exec::table::Session>,
    /// The open version-control view, when it owns the screen.
    pub vcs: Option<crate::vcs::state::VcsState>,
    /// An open plot.  Like `table`, it owns the screen with `buffer` detached.
    pub plot: Option<crate::plot::PlotSession>,
    /// Land on the first conflicted file once the repository has been read
    /// (`:conflicts`, or an apply that stopped on a conflict).
    pub vcs_want_conflict: bool,
    /// While a `*conflict …*` buffer is open, which `(file, section)` of the
    /// resolver the text in it answers.
    pub conflict_edit: Option<(usize, usize)>,
    /// Local database files attached read-only (`:attach`), replayed onto every
    /// connection the editor opens.  Paths and names only: a remote or
    /// authenticated database is reached in the kernel by the user's own code,
    /// so nothing here is ever a credential.
    pub attachments: Vec<crate::table::Attachment>,
    /// While a `*cell …*` buffer is open, the table it was read out of (what
    /// `:bd` returns to) plus the settings the cell buffer overrode.
    pub table_cell_origin: Option<crate::exec::table::CellOrigin>,
    /// Per-cell highlight-span cache + shared highlighter for the notebook
    /// view.  Lives outside `notebook` so the renderer can borrow it mutably
    /// alongside an immutable borrow of the notebook itself.
    pub nb_highlight: crate::notebook_ui::CellHighlightCache,
    /// Terminal-graphics (Kitty/WezTerm) image state.
    pub graphics: GraphicsState,
    /// True while the full-screen focused-cell overlay (Enter from notebook nav)
    /// is active. Only meaningful while a notebook is open. The cell currently
    /// loaded into `buffer` is identified by the open notebook's
    /// `state.focused_cell` — see [`App::notebook_language`] / cell virtual paths.
    pub cell_focused_edit: bool,
    /// Active floating popup overlay, if any.
    pub popup: Option<crate::popup::Popup>,
    /// LSP client manager — one server per language.
    pub lsp: LspManager,
    /// Language id of the currently edited document (e.g. "python", "rust").
    pub lsp_language: Option<String>,
    /// Buffer search state (query, match list, current index, etc.).
    pub search: SearchState,
    /// Visible text rows in the editor area — updated each render frame.
    pub viewport_height: usize,
    /// Visible text columns — updated each render frame, used by scroll logic.
    pub viewport_width: usize,
    /// All file paths opened in this session (for the buffer picker).
    pub open_buffers: Vec<crate::source::SourceId>,
    /// Git diff marks for the current buffer, keyed by 0-indexed line number.
    pub git_diff: std::collections::HashMap<usize, GutterMark>,
    /// Current git branch name (refreshed in the background at startup and on write).
    pub git_branch: Option<String>,
    /// Code actions returned by the last LSP `textDocument/codeAction` request.
    /// Indexed by the popup item's `ConfirmPayload::CodeAction(idx)`.
    pub pending_code_actions: Vec<serde_json::Value>,
    /// `gw` label-jump transient state.
    pub jump: JumpState,
    /// Set after suspending and resuming the terminal (e.g. external file picker).
    /// Causes the render loop to call `terminal.clear()` once to force a full repaint.
    pub needs_clear: bool,
    /// True when `buffer.rope` has changed and `highlight_spans` needs recomputing.
    /// The render loop recomputes lazily once per frame instead of once per keystroke.
    pub highlights_dirty: bool,
    /// Buffer (`Buffer::id`) and char ranges `highlight_spans` covers; `None`
    /// once they are stale.
    pub highlight_window: Option<(u64, Vec<std::ops::Range<usize>>)>,
    /// Per-line diagnostic ranges for the current file, rebuilt on LSP diagnostics
    /// events and on file switches.  Avoids rebuilding this map every render frame.
    pub diag_by_line: std::collections::HashMap<usize, Vec<(usize, usize, DiagnosticSeverity)>>,
    /// Cursor colour written after the last frame, so the OSC write is skipped
    /// until the mode or theme changes it.
    pub last_cursor_color: Option<ratatui::style::Color>,
    /// Code fold state for the plain-text editor (fold ranges + which are closed).
    pub fold: FoldState,
    /// Persisted rope content for special buffers (currently only *scratch*).
    pub special_buffer_ropes: std::collections::HashMap<String, ropey::Rope>,
    /// When true, the next `FormattingResult` event will also trigger a save.
    pub pending_format_save: bool,
    /// LSP completion-popup bookkeeping (suppression prefix + in-flight resolve).
    pub completion: CompletionState,
    /// What every view left behind when it was navigated away from, keyed by
    /// the source it is a stash of — unsaved cells, unsaved edits and undo
    /// history, a grid's parse and cursor cell.  See [`crate::stash`].
    pub stashes: crate::stash::Stashes,
    /// Where the cursor was when a text buffer was last left, as `(line, column)`
    /// — the position a later switch back to it restores.  Kept apart from
    /// the stash because it outlives it: a buffer whose stash was dropped
    /// (or that was never stashed, like `*scratch*`) still deserves to reopen
    /// where it was left.  Lines/columns rather than a char index so the
    /// restore can go through `lsp::open_file_at`, which speaks positions.
    pub cursor_positions: std::collections::HashMap<crate::source::SourceId, (usize, usize)>,
    /// Crash-recovery bookkeeping (recovery dir, debounce, written-file index).
    pub recovery: crate::recovery::Recovery,
    /// Recovery prompts queued at startup / on open, shown one at a time.
    pub pending_recoveries: std::collections::VecDeque<crate::recovery::PendingRecovery>,
    /// The recovery currently shown in the prompt popup, awaiting a choice.
    pub active_recovery: Option<crate::recovery::PendingRecovery>,
    /// Most-recently-used command names for the palette (front = most recent).
    /// Empty / unused when `ui.command_history = "off"`.
    pub command_history: std::collections::VecDeque<String>,
    /// Parsed `ui.command_history` mode (off / session / global).
    pub command_history_mode: crate::config::CommandHistoryMode,
    /// "Boiling" Braille spinner shown in the status bar during background work
    /// (cell execution, in-flight LSP requests).  Advanced once per frame.
    pub spinner: crate::spinner::Spinner,
    /// True when the welcome/splash screen should be shown instead of the editor.
    /// Set on launch with no file argument; cleared on the first keypress.
    pub show_splash: bool,
}

impl App {
    /// The view that currently owns the screen and the keyboard.
    pub fn view(&self) -> View {
        debug_assert!(
            !(self.table.is_some() && self.notebook.is_some()),
            "a table and a notebook must never be open at once"
        );
        debug_assert!(
            !(self.vcs.is_some() && (self.table.is_some() || self.notebook.is_some())),
            "the version-control view must never share the screen with another view"
        );
        debug_assert!(
            !(self.plot.is_some() && (self.table.is_some() || self.notebook.is_some())),
            "a plot must never share the screen with another view"
        );
        if self.vcs.is_some() || self.jobs.vcs_load.is_some() {
            View::Vcs
        } else if self.plot.is_some() {
            View::Plot
        } else if self.table.is_some() {
            View::Table
        } else if self.in_notebook_nav() {
            View::Notebook
        } else {
            View::Text
        }
    }

    /// What is on screen right now, as a source identity.
    ///
    /// The one answer to "which thing is open" — used to record where a
    /// computed table should send `q` back to, to decide whether the current
    /// source has a file behind it, and to find our place in the buffer list.
    /// Exhaustive on purpose: a view that has no file must still be able to say
    /// what it is (a `SourceId::Virtual`), or it drops out of the buffer list
    /// and out of every "go back to where I was" path.
    pub fn current_source_id(&self) -> Option<crate::source::SourceId> {
        use crate::source::SourceId;
        match self.view() {
            // The view has no file behind it, so it is known by its name —
            // which is what keeps it in the buffer list and reachable by H/L.
            View::Vcs => Some(SourceId::virtual_named(VCS_BUFFER)),
            View::Table => self.table.as_ref().map(|s| s.id.clone()),
            View::Plot => self.plot.as_ref().map(|s| s.id.clone()),
            View::Notebook => self.notebook.as_ref().map(|(nb, _)| SourceId::of(&nb.path)),
            View::Text => self.buffer.path.as_deref().map(SourceId::of),
        }
    }

    /// Name of the table file currently loading in the background, if any.
    pub fn table_load_name(&self) -> Option<&str> {
        self.jobs.table.as_ref().map(|l| l.display_name())
    }

    /// Returns true when the focused-cell full-screen overlay is active.
    pub fn notebook_focused_edit(&self) -> bool {
        self.notebook.is_some() && self.cell_focused_edit
    }

    /// True while a notebook is open and the cursor is navigating between
    /// cells rather than editing focused-cell text in place (the notebook
    /// keymap override + cell-sync-after-edit only apply in this state).
    pub fn in_notebook_nav(&self) -> bool {
        self.notebook.is_some() && !self.notebook_focused_edit()
    }

    /// True while a `*cell …*` buffer — a table cell's text opened for reading
    /// — is the current buffer.  The view is still [`View::Text`]; this only
    /// selects the small `q`-closes-it keymap override.
    pub fn in_cell_buffer(&self) -> bool {
        self.table_cell_origin.is_some()
            && self
                .current_source_id()
                .is_some_and(|id| id.is_virtual_kind(CELL_BUFFER_PREFIX))
    }

    /// True while a commit message is being written.  The view is
    /// [`View::Text`]; this only selects the `q`-plans-it keymap override.
    pub fn in_commit_buffer(&self) -> bool {
        self.current_source_id()
            .is_some_and(|id| id.is_virtual_kind(COMMIT_BUFFER_PREFIX))
    }

    /// True while one conflicted section is being edited by hand.
    ///
    /// The view is [`View::Text`] — it really is an ordinary buffer, which is
    /// the point of the escape hatch — so this is what selects the keymap
    /// layer whose `q` takes the text back to the resolver.
    pub fn in_conflict_edit_buffer(&self) -> bool {
        self.current_source_id()
            .is_some_and(|id| id.is_virtual_kind(CONFLICT_EDIT_PREFIX))
    }

    /// True while the `*sql*` query buffer is the active buffer.
    ///
    /// An ordinary text buffer with one addition: the execute keys run its
    /// contents as a query (see `input::handle_key`), the way they run a cell.
    pub fn in_sql_buffer(&self) -> bool {
        self.current_source_id() == Some(crate::source::SourceId::virtual_named(SQL_BUFFER))
    }

    /// The kernel language of the open notebook (e.g. `"python"`), if any.
    /// This is the LSP `languageId` for every code cell.
    pub fn notebook_language(&self) -> Option<&str> {
        self.notebook
            .as_ref()
            .map(|(nb, _)| nb.metadata.kernel_language.as_str())
    }

    /// The language id for the document currently in the editor buffer.
    pub fn current_language(&self) -> Option<&str> {
        self.notebook_language().or(self.lsp_language.as_deref())
    }

    /// Indent width for the current buffer's language: the per-language
    /// `[languages.<lang>] indent_width` override when set, otherwise the
    /// global `editor.tab_width`.
    pub fn indent_width(&self) -> usize {
        self.current_language()
            .and_then(|l| self.config.languages.get(l))
            .and_then(|lc| lc.indent_width)
            .unwrap_or(self.config.editor.tab_width)
    }

    /// The string one indent level inserts in this buffer (spaces unless
    /// `editor.expand_tabs = false`).
    pub fn indent_unit(&self) -> String {
        crate::indent::unit(self.config.editor.expand_tabs, self.indent_width())
    }

    /// True when the text being edited is Markdown — a `.md`/`.qmd` buffer or
    /// the focused cell of a notebook when it is a markdown cell.
    pub fn buffer_is_markdown(&self) -> bool {
        if let Some((nb, state)) = self.notebook.as_ref() {
            nb.cells
                .get(state.focused_cell)
                .map(|c| c.cell_type == crate::notebook::CellType::Markdown)
                .unwrap_or(false)
        } else {
            self.highlighter.markdown
        }
    }

    /// Create a new App, opening `path` (through [`crate::exec::open_path`],
    /// like any other open) if provided.
    pub fn new(path: Option<&str>, config: Config) -> Self {
        let mut app = Self {
            buffer: Buffer::new_empty(),
            compute: crate::compute::ComputePool::default(),
            jobs: Jobs::default(),
            sql: SqlContext::default(),
            signature: SignatureHelp::default(),
            selection: Selection::point(0),
            scroll_row: 0,
            scroll_sub: 0,
            scroll_col: 0,
            disk_poll: DiskPoll::default(),
            mode: Mode::Normal,
            command_buf: String::new(),
            messages: Messages::default(),
            clipboard: String::new(),
            should_quit: false,
            insert_session_active: false,
            highlighter: Highlighter::new(None),
            highlight_spans: Vec::new(),
            highlight_window: None,
            config,
            keymap: Keymap::default_bindings(),
            notebook: None,
            table: None,
            attachments: Vec::new(),
            table_cell_origin: None,
            nb_highlight: crate::notebook_ui::CellHighlightCache::default(),
            vcs: None,
            plot: None,
            vcs_want_conflict: false,
            conflict_edit: None,
            graphics: GraphicsState::default(),
            cell_focused_edit: false,
            popup: None,
            lsp: LspManager::new(),
            lsp_language: None,
            search: SearchState::default(),
            viewport_height: 24,
            viewport_width: 80,
            // *scratch* and *Messages* are always present at the front of the buffer list.
            open_buffers: vec![
                crate::source::SourceId::virtual_named("scratch"),
                crate::source::SourceId::virtual_named("Messages"),
            ],
            git_diff: std::collections::HashMap::new(),
            git_branch: None,
            pending_code_actions: Vec::new(),
            jump: JumpState::default(),
            needs_clear: false,
            highlights_dirty: true,
            diag_by_line: std::collections::HashMap::new(),
            last_cursor_color: None,
            fold: FoldState::default(),
            pending_format_save: false,
            completion: CompletionState::default(),
            stashes: crate::stash::Stashes::default(),
            cursor_positions: std::collections::HashMap::new(),
            // Config-derived state is filled in by `apply_config` below.
            recovery: crate::recovery::Recovery::new(false),
            pending_recoveries: std::collections::VecDeque::new(),
            active_recovery: None,
            command_history: std::collections::VecDeque::new(),
            command_history_mode: crate::config::CommandHistoryMode::Off,
            spinner: crate::spinner::Spinner::default(),
            show_splash: true,
            special_buffer_ropes: {
                let mut m = std::collections::HashMap::new();
                m.insert(
                    SCRATCH_BUFFER.to_string(),
                    ropey::Rope::from_str(crate::exec::SCRATCH_INTRO),
                );
                m
            },
        };
        let warnings = app.apply_config();
        if let Some(p) = path {
            crate::exec::open_path(&mut app, std::path::Path::new(p));
        }
        // Text files start their own refresh; notebooks, tables and the
        // dashboard still want the branch.
        if app.jobs.git.is_none() {
            crate::exec::refresh_git(&mut app);
        }
        // After the open, so its "Opened …" doesn't bury a warning.
        for warning in warnings {
            app.messages.show(warning);
        }
        app
    }

    /// (Re)derive everything built from `self.config` rather than read from it
    /// on use: theme, undo cap, key bindings, command
    /// history and crash recovery.  Shared by startup and `:config-reload`, so
    /// a setting can't work at launch but be ignored by a reload.  Returns
    /// warnings about values that could not be applied.
    pub fn apply_config(&mut self) -> Vec<String> {
        let mut warnings: Vec<String> = crate::theme::init_from_config(&self.config).into_iter().collect();
        crate::buffer::configure_max_undo(self.config.editor.max_undo);

        let mut keymap = Keymap::default_bindings();
        warnings.extend(keymap.apply_custom_bindings(&self.config.keys));
        self.keymap = keymap;

        let mode = self.config.ui.command_history;
        if mode != self.command_history_mode {
            self.command_history_mode = mode;
            self.command_history = crate::history::load(mode);
        }

        if self.recovery.enabled != self.config.editor.crash_recovery {
            self.recovery = crate::recovery::Recovery::new(self.config.editor.crash_recovery);
        }
        warnings.extend(self.recovery.set_exclude(&self.config.editor.crash_recovery_exclude));
        warnings
    }
}

/// Set up terminal, run the event loop, then restore terminal.
///
/// `line` is a 1-based line to start on (the `+N` argument), centred on screen.
pub fn run(path: Option<&str>, line: Option<usize>) -> Result<()> {
    // Before anything else, and in particular before the terminal queries that
    // run during startup.  Losing the terminal is not a run-loop problem that
    // happens to occur elsewhere too: any read of the terminal can wedge, and
    // the palette query (`theme::query_cursor_colors`) has its own
    // spin, reached long before the run loop exists.  A watchdog that only
    // covers the loop leaves that whole window unguarded.
    spawn_watchdog();

    let (config, config_warning) = Config::load_reporting();
    let mut app = App::new(path, config);
    if let Some(warning) = config_warning {
        app.messages.show(warning);
    }

    // Surface any unsaved buffers recoverable from a previous unclean exit.
    crate::recovery::startup_scan(&mut app);

    let original_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // Best-effort: persist the latest recovery snapshot before unwinding.
        crate::recovery::flush_panic_snapshot();
        let _ = restore_terminal();
        original_hook(info);
    }));

    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;

    // Bracketed paste: without it the terminal replays a paste as ordinary
    // keystrokes, so every embedded newline runs the Enter handler and
    // auto-indent stacks on top of the pasted line's own indentation — a block
    // pasted into Insert mode staircases to the right. With it enabled the
    // whole paste arrives as one `Event::Paste` and is inserted verbatim.
    execute!(stdout, crossterm::event::EnableBracketedPaste)?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // Centring needs the real viewport height, which is only known once the
    // terminal exists.
    if let Some(n) = line {
        if let Ok(size) = terminal.size() {
            app.viewport_height = size.height.saturating_sub(2) as usize;
            app.viewport_width = size.width as usize;
        }
        crate::exec::execute(&mut app, &crate::command::Command::GotoLine(n));
        crate::exec::execute(&mut app, &crate::command::Command::ScrollCursorCenter);
    }

    // Paint the file BEFORE negotiating terminal capabilities. The keyboard
    // query below blocks for up to two seconds when nothing answers it (a raw
    // pty, an ssh hop, an editor launched from inside another TUI such as
    // visidata) — and with the alternate screen already entered, doing it
    // first leaves an empty screen with a lone cursor for that whole time,
    // which reads as a hang.
    draw_frame(&mut terminal, &mut app)?;

    negotiate_keyboard_enhancement(&mut app);

    // Catch terminating signals so we can restore the terminal and flush unsaved
    // work before dying (pkill/kill/SIGHUP on window close). SIGKILL is exempt.
    install_signal_handlers();

    let result = run_loop(&mut terminal, &mut app);

    // On a termination signal (which may have surfaced as an EINTR error from
    // the event poll, hence handling it here rather than only in the loop),
    // persist the latest unsaved edits before tearing anything down.  The
    // recovery files are kept — a signal kill is an unclean exit.
    let signal = pending_signal();
    if signal.is_some() {
        crate::recovery::flush_now(&mut app);
    }

    restore_terminal()?;

    // Re-raise the signal with the default disposition so the exit status
    // correctly reflects it (and SIGHUP propagates as expected).
    #[cfg(unix)]
    if let Some(sig) = signal {
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }

    result
}

/// Opt into the kitty keyboard protocol when the terminal supports it, so
/// modified keys like Shift+Enter / Ctrl+Enter are reported as distinct events
/// instead of collapsing into a bare Enter. DISAMBIGUATE_ESCAPE_CODES is the
/// safe level for this — it disambiguates modified special keys without
/// altering how ordinary text (incl. shifted symbols) is reported.
///
/// The support query can go unanswered (the reply lost in startup output, a
/// slow ssh hop timing out the poll), so on terminals *known* to implement the
/// protocol — Kitty and Ghostty — the flags are pushed even when the query
/// fails. Since the answer can't change the outcome there, the query is
/// skipped outright on those: it costs a two-second stall whenever the reply
/// doesn't come. WezTerm is not forced — it only speaks the protocol when the
/// user enables it, and then it answers the query anyway.
fn negotiate_keyboard_enhancement(app: &mut App) {
    let known_good = app.graphics.terminal.implements_kitty_keyboard();
    let support = (!known_good).then(terminal::supports_keyboard_enhancement);
    if matches!(support, Some(Ok(true))) || known_good {
        use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
        if execute!(io::stdout(), PushKeyboardEnhancementFlags(flags)).is_ok() {
            KEYBOARD_ENHANCED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    // Surface what was negotiated when key debugging is on (SV_DEBUG_KEYS=1).
    // `support = None` means the query was skipped as redundant.
    if std::env::var_os("SV_DEBUG_KEYS").is_some() {
        app.messages.show(format!(
            "keyboard enhancement: support={support:?} terminal={:?} active={}  (logging keys to {})",
            app.graphics.terminal,
            KEYBOARD_ENHANCED.load(std::sync::atomic::Ordering::SeqCst),
            key_debug_log_path().display(),
        ));
    }
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
) -> Result<()> {
    let debug_keys = std::env::var_os("SV_DEBUG_KEYS").is_some();
    // Draw only when something actually changed (a key was handled, an LSP or
    // kernel event was applied, the spinner is animating, the terminal was
    // resized).  When idle the loop just polls for events — zero render work,
    // zero tree-sitter work, instead of a full redraw 60× per second.
    let mut needs_redraw = true;
    'outer: loop {
        LOOP_HEARTBEAT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if needs_redraw {
            needs_redraw = false;
            draw_frame(terminal, app)?;
        }

        // A hung-up terminal (see `stdin_hung_up`) never delivers SIGHUP to an
        // orphaned process, and the crossterm poll below can spin forever
        // inside itself reading it — so check first and shut down the same
        // way a real SIGHUP would, rather than ever making that call.
        if stdin_hung_up() {
            #[cfg(unix)]
            PENDING_SIGNAL.store(libc::SIGHUP, std::sync::atomic::Ordering::SeqCst);
            break;
        }

        // Block up to 16 ms for the first event (keeps input latency low while
        // background channels are still polled regularly).  Once an event
        // arrives, drain every additional queued event before redrawing so a
        // key-repeat burst is consumed in a single frame.
        if event::poll(std::time::Duration::from_millis(16))? {
            loop {
                match event::read()? {
                    Event::Key(key) => {
                        if debug_keys {
                            log_key_event(&key);
                        }
                        // With the keyboard-enhancement protocol active some
                        // terminals also emit key-release events; only act on
                        // press/repeat.
                        if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                            input::handle_key(app, key);
                            needs_redraw = true;
                        }
                    }
                    Event::Paste(text) => {
                        input::handle_paste(app, &text);
                        needs_redraw = true;
                    }
                    Event::Resize(_, _) => {
                        needs_redraw = true;
                    }
                    _ => {}
                }
                // Same hang-up race as above, but for the drain loop: a pty
                // whose master side has closed reports POLLIN/EOF as
                // permanently "ready", so `event::poll(0)` below never goes
                // false and `event::read()` never errors — without this check
                // an orphaned process would spin here forever instead of
                // just failing to loop back to the outer check.
                if stdin_hung_up() {
                    #[cfg(unix)]
                    PENDING_SIGNAL.store(libc::SIGHUP, std::sync::atomic::Ordering::SeqCst);
                    break 'outer;
                }
                if !event::poll(std::time::Duration::from_millis(0))? {
                    break;
                }
            }
        }

        // Trailing edge of the signature-help throttle: fire a deferred
        // refresh once the rate-limit window has elapsed.
        crate::exec::pump_signature_help(app);

        // Background work: anything applied means the screen is stale.
        needs_redraw |= crate::exec::process_lsp_events(app);
        needs_redraw |= crate::exec::notebook::process_kernel_events(app);
        needs_redraw |= crate::exec::poll_git(app);
        needs_redraw |= crate::exec::poll_disk_change(app);
        needs_redraw |= crate::exec::poll_export(app);
        needs_redraw |= crate::exec::grep::poll(app);
        needs_redraw |= crate::exec::poll_table_load(app);
        needs_redraw |= crate::exec::vcs::poll(app);

        // Advance the status-bar spinner.  It's "active" whenever a notebook
        // cell is executing or queued, the kernel is booting, an LSP request
        // is in flight, or an export is running.
        let background_active = app
            .notebook
            .as_ref()
            .map(|(_, state)| !state.exec_queue.is_empty())
            .unwrap_or(false)
            // Any kernel booting or running something — including one belonging
            // to a notebook that isn't on screen.
            || app.compute.any_busy()
            || app.lsp.has_pending_requests()
            || app.jobs.export.is_some()
            || app.jobs.table.is_some()
            || crate::exec::grep::busy(app)
            // A repository read, a fetch, or a replay running its way through
            // a cherry-pick.
            || crate::exec::vcs::busy(app);
        // Redraw only when the glyph moves, not on every 16 ms turn.
        needs_redraw |= app.spinner.update(background_active);

        // Belt-and-braces: state flagged dirty by any path above.
        needs_redraw |= app.needs_clear || app.highlights_dirty;

        // Debounced crash-recovery flush of any unsaved buffers; nothing
        // handled this frame means nothing new to flush.
        crate::recovery::tick(app, needs_redraw);

        // (Messages are appended to the *Messages* log by `Messages::show`
        // at the moment they are shown — no per-frame diffing needed.)

        // A catchable termination signal was received: break promptly. run()
        // flushes recovery, restores the terminal, and re-raises the signal.
        if pending_signal().is_some() {
            break;
        }

        if app.should_quit {
            // Clean exit — nothing to recover next time.
            crate::recovery::cleanup_on_quit(app);
            break;
        }
    }
    Ok(())
}

/// Render one frame: refresh viewport dimensions, recompute scroll and any
/// stale highlights, draw the active view (splash / notebook / plain editor),
/// then flush Kitty images and the cursor shape.
fn draw_frame(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
) -> Result<()> {
    {
        // Update stored viewport dimensions, then recompute scroll, so the
        // scroll always reflects the current terminal size.
        if let Ok(size) = terminal.size() {
            app.viewport_height = size.height.saturating_sub(2) as usize;
            app.viewport_width = size.width as usize;
        }
        // Query actual terminal cell pixel dimensions (TIOCGWINSZ).
        // Used to size image placeholders to match Kitty's rendering exactly.
        if let Ok(ws) = crossterm::terminal::window_size() {
            if ws.columns > 0 && ws.rows > 0 && ws.width > 0 && ws.height > 0 {
                app.graphics.cell_pixel_size = Some((ws.height / ws.rows, ws.width / ws.columns));
            }
        }
        crate::exec::update_scroll(app);

        // Highlights are recomputed only for the lines around the screen, and
        // fold ranges only while a fold is closed (fold commands compute them on
        // demand).  Edits just set the dirty flag (and record themselves in the
        // highlighter, so re-parsing is incremental).
        if app.highlights_dirty {
            app.highlights_dirty = false;
            app.highlight_window = None;
            if app.fold.folded.is_empty() {
                app.fold.stale = true;
            } else {
                crate::exec::refresh_fold_ranges(app);
            }
        }
        refresh_highlight_window(app);
        // Matches found in text that is no longer on screen: stop drawing
        // them, and let go of the rope they were found in.
        if app.search.searched.is_some() && !app.search.is_current(&app.buffer.rope) {
            app.search.matches.clear();
            app.search.searched = None;
        }
        // After an external program (file picker etc.) suspends and resumes the
        // terminal, ratatui's diffing state is stale — force a full repaint.
        if app.needs_clear {
            app.needs_clear = false;
            let _ = terminal.clear();
            // An external program may have taken the screen — and with it any
            // Kitty placements — so the next flush must re-place rather than
            // recognise its own bookkeeping and skip.
            app.graphics.last_placed.clear();
        }

        // Where the view drew its text cursor, when it draws images and needs it
        // restored after the flush (see `flush_images`).  Views that emit no
        // images leave it `None`.
        let mut frame_cursor: Option<(u16, u16)> = None;

        // Hold the terminal's repaint until text, images and cursor are all
        // written: without it a scroll shows the moved text under last
        // frame's images, then the images vanish, then reappear.
        let _ = queue!(io::stdout(), BeginSynchronizedUpdate);
        let drawn = terminal.draw(|f| {
            crate::theme::fill_background(f);
            // A popup floats next to the text cursor, in views that have one.
            let popup_anchor = if app.show_splash {
                draw_splash(f, app);
                None
            } else {
                draw_view(f, app, &mut frame_cursor)
            };
            // Before the popup, which then simply draws over the image cells.
            if app.graphics.terminal.supports_placeholders() {
                let images = std::mem::take(&mut app.graphics.pending);
                for upload in paint_image_placeholders(&mut app.graphics, &images, f.buffer_mut()) {
                    if let Some(old) = upload.replaces {
                        let _ = kitty::free_image(old);
                    }
                    let _ = kitty::upload_virtual(upload.id, upload.rows, upload.cols, &upload.png);
                }
            }
            if let Some(ref popup) = app.popup {
                crate::popup_ui::render(f, popup, popup_anchor, &app.config.ui);
            }
        });

        if drawn.is_ok() {
            // Every view goes through the same flush: ratatui owns the screen
            // during the draw, so pixel data can only be written once it has
            // finished.
            flush_images(app, frame_cursor);
        }
        let _ = execute!(io::stdout(), EndSynchronizedUpdate);
        drawn?;

        // After the frame is shown: the palette query this may need can stall.
        let color = crate::theme::mode_color(&app.mode);
        if app.last_cursor_color != Some(color) {
            app.last_cursor_color = Some(color);
            crate::theme::query_cursor_colors();
            set_cursor_shape(color);
        }
    }
    Ok(())
}

/// Make `app.highlight_spans` cover every char the text view shows, with a
/// screen of margin around it so scrolling a little doesn't re-run the query.
/// Only the text view draws from these spans.
fn refresh_highlight_window(app: &mut App) {
    match app.view() {
        View::Text => {}
        View::Notebook | View::Table | View::Plot | View::Vcs => return,
    }
    let visible = crate::ui::visible_char_ranges(app);
    let covered = app.highlight_window.as_ref().is_some_and(|(id, window)| {
        *id == app.buffer.id
            && visible.iter().all(|v| window.iter().any(|w| w.start <= v.start && v.end <= w.end))
    });
    if covered {
        return;
    }
    let window = if app.highlighter.whole_document() {
        std::iter::once(0..app.buffer.rope.len_chars()).collect()
    } else {
        highlight_margin(&app.buffer.rope, &visible, app.viewport_width, app.viewport_height)
    };
    app.highlight_spans = app.highlighter.highlight_ranges(&app.buffer.rope, app.buffer.id, &window);
    app.highlight_window = Some((app.buffer.id, window));
}

/// `visible` grown by a screen's width either side of each row and a screen of
/// lines above and below, merged where they touch. Each margin is capped at a
/// screenful of chars, so a huge line never pulls in all of itself.
fn highlight_margin(
    rope: &ropey::Rope,
    visible: &[std::ops::Range<usize>],
    width: usize,
    height: usize,
) -> Vec<std::ops::Range<usize>> {
    let len = rope.len_chars();
    let screen = width * height;
    let mut window: Vec<std::ops::Range<usize>> = Vec::new();
    for v in visible {
        let r = v.start.saturating_sub(width)..(v.end + width).min(len);
        match window.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => window.push(r),
        }
    }
    if let Some(first) = window.first_mut() {
        let above = rope.line_to_char(rope.char_to_line(first.start).saturating_sub(height));
        first.start = above.max(first.start.saturating_sub(screen));
    }
    if let Some(last) = window.last_mut() {
        let below_line = (rope.char_to_line(last.end) + height + 1).min(rope.len_lines());
        last.end = rope.line_to_char(below_line).min(last.end + screen);
    }
    window
}

/// Draw the dashboard, with the command line under it while one is being typed.
fn draw_splash(f: &mut ratatui::Frame, app: &App) {
    let size = f.area();
    if !matches!(app.mode, crate::mode::Mode::Command) {
        crate::splash::render(f, size, app);
        return;
    }
    let splash_area = ratatui::layout::Rect { height: size.height.saturating_sub(1), ..size };
    crate::splash::render(f, splash_area, app);
    let cmd_area = ratatui::layout::Rect {
        y: size.y + size.height.saturating_sub(1),
        height: 1,
        ..size
    };
    crate::ui::render_command(f, app, cmd_area);
}

/// Draw the active view and return where its text cursor is, if it has one.
///
/// One arm per view.  Exhaustive on purpose (see `crate::view`): a new view
/// must state how it draws, rather than falling into the plain-text branch and
/// silently rendering an empty buffer.  The grid, graph and resolver draw
/// their own cursor (a highlighted cell, block or pane), so have no text
/// cursor.  The notebook's cursor is also stored in `frame_cursor` so it can
/// be restored after the Kitty image flush moves the terminal cursor.
fn draw_view(
    f: &mut ratatui::Frame,
    app: &mut App,
    frame_cursor: &mut Option<(u16, u16)>,
) -> Option<(u16, u16)> {
    let chrome = crate::view::Chrome::split(f.area());
    match app.view() {
        View::Vcs => {
            let chrome = chrome?;
            if let Some(state) = app.vcs.as_ref() {
                crate::vcs_ui::render(f, chrome.content, state, &app.keymap);
            }
            ui::render_chrome(f, app, &chrome);
            None
        }
        View::Table => {
            let chrome = chrome?;
            if let Some(session) = app.table.as_ref() {
                crate::table_ui::render(f, chrome.content, session, &app.config.table);
            }
            ui::render_chrome(f, app, &chrome);
            None
        }
        View::Plot => {
            let chrome = chrome?;
            if let Some(session) = app.plot.as_ref() {
                crate::plot_ui::render(f, chrome.content, session);
            }
            ui::render_chrome(f, app, &chrome);
            None
        }
        // The focused cell is in app.buffer.
        View::Notebook => {
            let chrome = chrome?;
            let (nb, state) = app.notebook.as_ref()?;
            let active = crate::notebook_ui::ActiveCellView {
                rope: &app.buffer.rope,
                cursor: app.selection.head,
                sel_anchor: app.selection.anchor,
                output_row: state.output_row,
                output_col: state.output_col,
                output_anchor: state.output_anchor,
                mode: &app.mode,
                jump_labels: &app.jump.labels,
                jump_typed: &app.jump.typed,
                word_wrap: app.config.editor.word_wrap,
                search: Some(&app.search),
            };
            let (images, cursor) = crate::notebook_ui::render(
                f,
                chrome.content,
                state,
                nb,
                crate::notebook_ui::RenderInputs {
                    active: &active,
                    diagnostics: &app.lsp.diagnostics,
                    nb_config: &app.config.notebook,
                    cell_px: app.graphics.cell_pixel_size,
                    cache: &mut app.nb_highlight,
                },
            );
            app.graphics.pending = images;
            ui::render_chrome(f, app, &chrome);
            *frame_cursor = cursor;
            cursor
        }
        // Plain text editor, and the notebook's full-screen focused-cell
        // overlay, which is edited exactly like a file.
        View::Text => {
            ui::render(f, app);
            ui::cursor_screen_pos(app, f.area())
        }
    }
}

/// An image the terminal must be sent before the frame's cells refer to it.
struct VirtualUpload {
    id: u32,
    rows: u16,
    cols: u16,
    png: crate::notebook::Png,
    /// The ID this image had at another size, to be freed.
    replaces: Option<u32>,
}

/// Write `images` into the frame as Kitty Unicode placeholders: each cell an
/// image covers names the image (foreground colour) and which cell of it to
/// show (combining marks).  The terminal draws the picture wherever those
/// cells are, so scrolling, clipping at the viewport edge and a popup on top
/// are all ordinary text output — nothing is deleted or re-placed per frame.
///
/// Returns the images not yet uploaded at the size this frame shows them.
fn paint_image_placeholders(
    graphics: &mut GraphicsState,
    images: &[ImageRequest],
    buf: &mut ratatui::buffer::Buffer,
) -> Vec<VirtualUpload> {
    let mut uploads = Vec::new();
    for req in images {
        let ptr_key = req.png.key();
        let size = (req.cols, req.full_rows);
        let known = graphics.image_ids.get(&ptr_key).copied();
        let id = match known.filter(|id| graphics.virtual_sizes.get(id) == Some(&size)) {
            Some(id) => id,
            None => {
                let id = graphics.fresh_id();
                if let Some(old) = known {
                    graphics.virtual_sizes.remove(&old);
                }
                graphics.image_ids.insert(ptr_key, id);
                graphics.virtual_sizes.insert(id, size);
                uploads.push(VirtualUpload {
                    id,
                    rows: req.full_rows,
                    cols: req.cols,
                    png: req.png.clone(),
                    replaces: known,
                });
                id
            }
        };

        let fg = kitty::placeholder_color(id);
        let area = buf.area;
        for r in 0..req.rows {
            for c in 0..req.cols {
                let (x, y) = (req.col + c, req.row + r);
                if x >= area.right() || y >= area.bottom() {
                    continue;
                }
                let Some(symbol) = kitty::placeholder_symbol(req.skip_rows + r, c) else {
                    continue;
                };
                // Reset first: a stray underline colour would be read as a
                // placement id.
                let cell = &mut buf[(x, y)];
                let bg = cell.bg;
                cell.reset();
                cell.set_symbol(&symbol).set_fg(fg).set_bg(bg);
            }
        }
    }
    uploads
}

/// Place the images the frame just asked for, and clear the previous frame's.
///
/// View-agnostic on purpose: a renderer's whole contract is to push
/// [`ImageRequest`]s onto `app.graphics.pending`, and this decides how (and
/// whether) they reach the terminal.  `cursor` is where the view drew its text
/// cursor — placing an image leaves the terminal cursor at that image's origin,
/// so it has to be put back or the block cursor appears stuck on the image.
///
/// Images are suppressed entirely while a popup is open: a float drawn by
/// ratatui cannot cover a Kitty raster, so the image would sit on top of it.
fn flush_images(app: &mut App, cursor: Option<(u16, u16)>) {
    // Placeholder terminals got their images as cells, during the draw.
    if !app.graphics.terminal.supports_graphics() || app.graphics.terminal.supports_placeholders() {
        app.graphics.pending.clear();
        return;
    }

    // If the terminal was resized, Kitty evicts its pixel cache, so any cached
    // image IDs are invalid — drop them so the next placement re-uploads.
    let cur_size = (app.viewport_width as u16, app.viewport_height as u16);
    if cur_size != app.graphics.last_size {
        app.graphics.image_ids.clear();
        app.graphics.last_placed.clear();
        app.graphics.last_size = cur_size;
    }

    let images = std::mem::take(&mut app.graphics.pending);
    // A popup owns the screen, and a raster is painted over whatever ratatui
    // drew — so while one is up the images come down and stay down.
    let images = if app.popup.is_some() { Vec::new() } else { images };

    // What this frame wants on screen.  A frame that wants exactly what is
    // already there does nothing: the alternative is `a=d` plus one placement
    // per image on every keystroke, which makes the terminal rescale every
    // figure again — the cost the user feels as lag in a notebook full of
    // plots, and it grows with each one.
    let want: Vec<PlacementKey> = images
        .iter()
        .map(|req| {
            (
                req.png.key(),
                req.col,
                req.row,
                req.rows,
                req.cols,
                req.crop,
            )
        })
        .collect();
    if want == app.graphics.last_placed {
        restore_cursor(cursor);
        return;
    }

    // Clear last frame's placements so images that scrolled off screen, were
    // replaced, or belong to a view we have since left disappear.  Keyed on
    // `placed` rather than on `image_ids` so a command that empties the ID
    // cache (`:notebook-clear-outputs`) still gets its placements taken down.
    if app.graphics.placed || !images.is_empty() {
        let _ = kitty::clear_images();
    }

    app.graphics.last_placed = want;
    if images.is_empty() {
        app.graphics.placed = false;
        return;
    }

    for req in &images {
        let ptr_key = req.png.key();
        if let Some(&kid) = app.graphics.image_ids.get(&ptr_key) {
            // Pixel data already cached in the terminal — re-place cheaply.
            let _ = kitty::place_image(req.col, req.row, kid, req.rows, req.cols, req.crop);
        } else {
            // First time seeing this image — upload pixel data once.
            let kid = app.graphics.fresh_id();
            let _ = kitty::upload_and_place(req.col, req.row, kid, req.rows, req.cols, req.crop, &req.png);
            app.graphics.image_ids.insert(ptr_key, kid);
        }
    }
    app.graphics.placed = true;

    restore_cursor(cursor);
}

/// Put the cursor back where the view drew it.  (`None` when the view has no
/// visible cursor — a rendered markdown cell, the grid — in which case ratatui
/// already hid it.)
fn restore_cursor(cursor: Option<(u16, u16)>) {
    if let Some((cx, cy)) = cursor {
        use std::io::Write;
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[{};{}H", cy + 1, cx + 1);
        let _ = out.flush();
    }
}

fn restore_terminal() -> Result<()> {
    use std::io::Write;
    terminal::disable_raw_mode()?;
    let mut stdout = io::stdout();
    // Release the keyboard-enhancement flags if we pushed them. `swap` makes a
    // second restore (e.g. panic hook then normal exit) a no-op.
    if KEYBOARD_ENHANCED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let _ = execute!(stdout, crossterm::event::PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout, crossterm::event::DisableBracketedPaste);
    execute!(
        stdout,
        LeaveAlternateScreen,
        crossterm::cursor::SetCursorStyle::DefaultUserShape,
    )?;
    let _ = write!(stdout, "\x1b]112\x07");
    let _ = stdout.flush();
    Ok(())
}

fn set_cursor_shape(color: ratatui::style::Color) {
    use crossterm::cursor::SetCursorStyle;
    use std::io::Write;
    let _ = execute!(io::stdout(), SetCursorStyle::SteadyBlock);
    if let Some(color_spec) = crate::theme::color_to_osc_spec(color) {
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1b]12;{}\x07", color_spec);
        let _ = stdout.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect};

    /// On a huge single line, highlighting queries only the part around the
    /// screen; querying the whole line took half a second per frame.
    #[test]
    fn highlighting_a_huge_line_covers_only_the_part_on_screen() {
        let mut app = App::new(None, crate::config::Config::load());
        app.highlighter = Highlighter::new(Some(std::path::Path::new("x.json")));
        app.viewport_width = 80;
        app.viewport_height = 20;
        let text = format!("[{}1]", "1, ".repeat(100_000));
        app.buffer.rope = ropey::Rope::from_str(&text);
        app.selection = crate::selection::Selection::point(text.len() - 2);

        crate::exec::update_scroll(&mut app);
        refresh_highlight_window(&mut app);

        let last_number = text.len() - 2;
        assert!(
            app.highlight_spans.iter().any(|&(s, e, _)| s <= last_number && last_number < e),
            "the number under the cursor is highlighted"
        );
        assert!(app.highlight_spans.len() < 1_000, "{} spans", app.highlight_spans.len());
    }

    fn request(png: &crate::notebook::Png, row: u16, skip_rows: u16, rows: u16) -> ImageRequest {
        ImageRequest {
            col: 2,
            row,
            rows,
            cols: 4,
            crop: None,
            skip_rows,
            full_rows: 5,
            png: png.clone(),
        }
    }

    /// An image is uploaded once; after that, moving or clipping it is only a
    /// matter of which placeholder cells the frame holds.
    #[test]
    fn a_scrolled_image_is_repainted_as_cells_without_a_new_upload() {
        let mut graphics =
            GraphicsState { terminal: kitty::GraphicsTerminal::Kitty, ..Default::default() };
        let png = crate::notebook::Png::from_bytes(&[0u8; 8]);
        let area = Rect::new(0, 0, 10, 6);

        // Whole image on screen: uploaded, and drawn from its first row.
        let mut buf = Buffer::empty(area);
        let uploads = paint_image_placeholders(&mut graphics, &[request(&png, 1, 0, 5)], &mut buf);
        assert_eq!(uploads.len(), 1);
        assert_eq!((uploads[0].rows, uploads[0].cols, uploads[0].replaces), (5, 4, None));
        let id = uploads[0].id;
        assert_eq!(buf[(2, 1)].symbol(), kitty::placeholder_symbol(0, 0).unwrap());
        assert_eq!(buf[(5, 5)].symbol(), kitty::placeholder_symbol(4, 3).unwrap());
        assert_eq!(buf[(2, 1)].fg, kitty::placeholder_color(id));
        assert_eq!(buf[(6, 1)].symbol(), " ", "nothing past the image's width");

        // Scrolled two rows off the top: no upload, and the top row of the
        // screen now shows the image's third row.
        let mut buf = Buffer::empty(area);
        let uploads = paint_image_placeholders(&mut graphics, &[request(&png, 0, 2, 3)], &mut buf);
        assert!(uploads.is_empty());
        assert_eq!(buf[(2, 0)].symbol(), kitty::placeholder_symbol(2, 0).unwrap());
        assert_eq!(buf[(2, 3)].symbol(), " ");

        // Wanted at another size: uploaded again, and the old copy is freed.
        let mut resized = request(&png, 0, 0, 5);
        resized.cols = 6;
        let uploads = paint_image_placeholders(&mut graphics, &[resized], &mut Buffer::empty(area));
        assert_eq!(uploads[0].replaces, Some(id));
    }
}
