mod attach;
mod bridge;
mod buffers;
mod doctor;
pub(crate) mod edit;
mod export;
mod format;
pub(crate) mod grep;
mod lsp;
pub(crate) mod notebook;
mod pickers;
pub(crate) mod plot;
mod scroll;
mod search;
pub(crate) mod settings;
pub(crate) mod sql;
pub(crate) mod table;
pub(crate) mod vcs;
mod text;

pub use buffers::{
    is_special_path, open_as_notebook, open_path, poll_disk_change, switch_to_special_buffer,
};
pub use export::{poll_export, ExportJob};
pub(crate) use buffers::{create_new_file, create_new_notebook, SCRATCH_INTRO};
pub use lsp::{
    apply_code_action, jump_to_location, lsp_did_change, lsp_did_change_insert,
    lsp_did_change_remove, lsp_signature_help, process_lsp_events, pump_signature_help,
    refresh_completion_doc,
};
pub use scroll::{normalize_cursor_folds, update_scroll};
pub use table::{is_table_path, poll_table_load};
// The minibuffer prompts' answers land here (`input::handle_prompt`).
pub(crate) use table::{apply_filter as table_filter, apply_group as table_group_by};
pub(crate) use attach::attach as attach_database;
pub use search::{search_cancel, search_confirm, search_update};

// Names used by `execute()` and by sibling submodules via `super::…`.
use buffers::{
    navigate_buffer, register_buffer,
    take_stashed_file_buffer, teardown_current_buffer, unsaved_buffer_names,
};
use format::run_shell_formatter;
use scroll::normalize_cursor_folds_directional;

use crate::{
    app::App,
    command::Command,
    jump,
    lsp_manager::LspRequestKind,
    mode::{FindDir, Mode},
    motion,
    popup::KeyHint,
    selection::Selection,
};

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Switch to the named theme (built-in or user theme file), keeping the
/// `[theme]` config overrides applied on top.  The choice lasts for the
/// session; the message points at the config key that persists it.
pub fn apply_theme(app: &mut App, name: &str) {
    match crate::theme::load_and_set(name, &app.config.theme.overrides) {
        Ok(display) => {
            app.config.theme.name = name.to_string();
            app.messages.show(format!(
                "Theme: {display}  (persist with `name = \"{name}\"` under [theme] in :config)"
            ));
        }
        Err(e) => app.messages.show(format!("Theme error: {e}")),
    }
}

/// Live-preview the theme currently selected in the theme picker, without
/// committing it (no `config.theme.name` update, no message).  Called after
/// every handled key while the picker is open, so scrolling the list restyles
/// the editor in real time.  Errors (e.g. an unparsable user theme file) are
/// ignored — the previous theme simply stays active.
pub fn preview_selected_theme(app: &mut App) {
    let Some(popup) = app.popup.as_ref() else { return };
    if popup.on_confirm != crate::popup::PopupTarget::SwitchTheme {
        return;
    }
    let crate::popup::PopupContent::List(ref state) = popup.content else { return };
    let Some(name) = state.selected_item().map(|it| it.label.clone()) else { return };
    let _ = crate::theme::load_and_set(&name, &app.config.theme.overrides);
}

/// Restore the committed theme (`config.theme.name`) after the theme picker
/// is dismissed without confirming a selection.
pub fn revert_theme_preview(app: &mut App) {
    let name = app.config.theme.name.clone();
    if let Err(e) = crate::theme::load_and_set(&name, &app.config.theme.overrides) {
        // The committed theme should always load (it loaded before the
        // preview); surface the anomaly rather than dying.
        app.messages.show(format!("Theme error: {e}"));
    }
}

/// Execute a single command against the application state.
pub fn execute(app: &mut App, cmd: &Command) {
    let extend = app.mode == Mode::Select;
    if matches!(
        cmd,
        Command::EnterFoldMode
            | Command::FoldToggle
            | Command::FoldToggleAll
            | Command::FoldClose
            | Command::FoldOpen
            | Command::FoldCloseAll
            | Command::FoldOpenAll
            | Command::FoldCloseType
            | Command::FoldOpenType
    ) {
        ensure_fold_ranges(app);
    }

    // One arm per view (see `crate::view`).  A view that owns the screen gets
    // to reinterpret commands against its own data before the text path sees
    // them — in the grid, motions become cell movement and the editing commands
    // are refused.  Everything it does not consume — `:q`, the palette,
    // `:theme`, buffer switching — falls through unchanged.
    match app.view() {
        crate::view::View::Table => {
            if table::handle(app, cmd) {
                return;
            }
        }
        crate::view::View::Plot => {
            if plot::handle(app, cmd) {
                return;
            }
        }
        // The version-control view reinterprets the motions against its
        // panels, owns the version-control and conflict commands, and refuses
        // the rest.
        crate::view::View::Vcs => {
            if vcs::handle(app, cmd) {
                return;
            }
        }
        // The notebook edits its focused cell *in* `app.buffer`, so the text
        // path is its path; its only interception is the output-block browsing
        // just below.  Plain text needs none at all.
        crate::view::View::Notebook | crate::view::View::Text => {}
    }

    // Falling through is fine for a command that needs no rope — `:q`, `:bd`,
    // `:sql`, entering a sub-mode all mean the same thing in every view.  What
    // must never fall through is a command `crate::view::refusal` classifies:
    // in a view whose buffer is detached and path-less, those would read or
    // write an empty rope.  A bufferless view consuming its commands without
    // consulting `refusal` is exactly the bug this catches.
    debug_assert!(
        app.view().has_text_buffer() || crate::view::refusal(cmd).is_none(),
        "{} needs a text buffer but reached the text path in a bufferless view",
        cmd.name()
    );

    // Capture cursor line before the command so we can detect movement direction.
    let pre_exec_line: usize = {
        let rope = &app.buffer.rope;
        if rope.len_chars() == 0 {
            0
        } else {
            let pos = app.selection.head.min(rope.len_chars());
            rope.char_to_line(pos)
        }
    };

    // While browsing a cell's output block (`output_row`), horizontal/word/
    // line motions move a read-only text cursor over the output itself (see
    // `output_motion`) instead of the hidden source — the output has no
    // horizontal *scroll*, but the cursor and an optional selection (Select
    // mode) still move within it, exactly like the plain buffer. j/k/paging
    // keep navigating the block below (handled further down).
    let browsing_output = app.notebook.as_ref().map(|(_, s)| s.output_row.is_some()).unwrap_or(false);
    if browsing_output {
        let handled = match cmd {
            Command::MoveLeft => Some(notebook::output_motion(app, extend, motion::move_left)),
            Command::MoveRight => Some(notebook::output_motion(app, extend, motion::move_right)),
            Command::MoveWordForward => Some(notebook::output_motion(app, extend, motion::move_word_forward)),
            Command::MoveWordBackward => Some(notebook::output_motion(app, extend, motion::move_word_backward)),
            Command::MoveWordEnd => Some(notebook::output_motion(app, extend, motion::move_word_end)),
            Command::MoveBigWordForward => Some(notebook::output_motion(app, extend, motion::move_big_word_forward)),
            Command::MoveBigWordBackward => Some(notebook::output_motion(app, extend, motion::move_big_word_backward)),
            Command::MoveBigWordEnd => Some(notebook::output_motion(app, extend, motion::move_big_word_end)),
            Command::MoveLineStart => Some(notebook::output_motion(app, extend, motion::move_line_start)),
            Command::MoveLineFirstNonWs => Some(notebook::output_motion(app, extend, motion::move_line_first_non_ws)),
            Command::MoveLineEnd => Some(notebook::output_motion(app, extend, motion::move_line_end)),
            _ => None,
        };
        if let Some(moved) = handled {
            if moved {
                update_scroll(app);
            }
            return;
        }
    }

    // Browsing a cell's output block (`output_row`) is a transient state owned
    // by continued vertical motion — including paging, which is just a run of
    // single steps — plus the commands above (handled and returned already)
    // and mode/yank transitions that operate on the output selection itself;
    // any other command snaps the cursor back to the cell source.
    if !matches!(
        cmd,
        Command::MoveUp | Command::MoveDown | Command::PageUp | Command::PageDown
            // Reads output_row to resolve which traceback frame the cursor is on.
            | Command::NotebookFollowError
            | Command::EnterSelect | Command::EnterNormal | Command::YankSelection
    ) {
        if let Some((_, state)) = app.notebook.as_mut() {
            state.clear_output_browsing();
        }
    }

    match cmd {
        // --- Motions ---
        Command::MoveLeft         => app.selection = motion::move_left(&app.buffer.rope, app.selection, extend),
        Command::MoveRight        => app.selection = motion::move_right(&app.buffer.rope, app.selection, extend),
        Command::MoveUp => {
            // In a notebook, vertical motion flows continuously: through the
            // focused cell's source, up through the previous cell's output
            // block, and into its source — see `notebook_move_up`. In Select
            // mode this only continues an *already active* output-text
            // selection (extending it row by row); it never starts one, so
            // Select-mode motion over the source is unaffected.
            let extending_output = extend && browsing_output;
            if (!extend || extending_output) && notebook::notebook_vertical(app) && notebook::notebook_move_up(app, extend) {
                return;
            }
            // Soft-wrapped text moves by the rows on screen, not by logical
            // lines — `k` out of the middle of a wrapped paragraph goes up one
            // row of it, the way it looks like it should.
            if !visual_move(app, extend, false) {
                app.selection = motion::move_up(&app.buffer.rope, app.selection, extend);
            }
        }
        Command::MoveDown => {
            // In a notebook, `j` past the last source line descends into the
            // cell's output block (so long errors/streams scroll into view),
            // then crosses into the next cell — see `notebook_move_down`. See
            // `MoveUp` above for the Select-mode caveat.
            let extending_output = extend && browsing_output;
            if (!extend || extending_output) && notebook::notebook_vertical(app) && notebook::notebook_move_down(app, extend) {
                return;
            }
            if !visual_move(app, extend, true) {
                app.selection = motion::move_down(&app.buffer.rope, app.selection, extend);
            }
        }
        Command::MoveWordForward => app.selection = motion::move_word_forward(&app.buffer.rope, app.selection, extend),
        Command::MoveWordBackward => app.selection = motion::move_word_backward(&app.buffer.rope, app.selection, extend),
        Command::MoveWordEnd      => app.selection = motion::move_word_end(&app.buffer.rope, app.selection, extend),
        Command::MoveBigWordForward  => app.selection = motion::move_big_word_forward(&app.buffer.rope, app.selection, extend),
        Command::MoveBigWordBackward => app.selection = motion::move_big_word_backward(&app.buffer.rope, app.selection, extend),
        Command::MoveBigWordEnd      => app.selection = motion::move_big_word_end(&app.buffer.rope, app.selection, extend),
        Command::MoveLineStart       => app.selection = motion::move_line_start(&app.buffer.rope, app.selection, extend),
        Command::MoveLineFirstNonWs  => app.selection = motion::move_line_first_non_ws(&app.buffer.rope, app.selection, extend),
        Command::MoveLineEnd         => app.selection = motion::move_line_end(&app.buffer.rope, app.selection, extend),
        // A notebook's document is the whole cell stack, so these leave the
        // focused cell — except while selecting, which one cell must contain.
        Command::GotoFileStart => {
            if !extend {
                notebook::focus_edge_cell(app, false);
            }
            app.selection = motion::goto_file_start(&app.buffer.rope, app.selection, extend);
        }
        Command::GotoFileEnd => {
            if !extend {
                notebook::focus_edge_cell(app, true);
            }
            app.selection = motion::goto_file_end(&app.buffer.rope, app.selection, extend);
        }
        Command::GotoLine(n)  => app.selection = motion::goto_line(&app.buffer.rope, app.selection, *n, extend),
        Command::SelectLine   => app.selection = motion::select_line(&app.buffer.rope, app.selection),
        Command::SelectAll    => app.selection = motion::select_all(&app.buffer.rope),

        // --- Popup / UI ---
        Command::OpenCommandPalette  => { pickers::command_palette(app);  return; }
        Command::GrepBuffer          => { pickers::grep_buffer(app);      return; }
        Command::GrepProject         => { grep::grep_project(app);        return; }
        Command::OpenBufferPicker    => { pickers::buffer_picker(app);    return; }
        Command::OpenSymbolPicker    => { pickers::symbol_picker(app);    return; }
        Command::OpenFilePicker      => { pickers::file_picker(app);      return; }
        Command::OpenDiagnosticPicker => { pickers::diagnostic_picker(app); return; }
        Command::OpenThemePicker     => { pickers::theme_picker(app);      return; }
        Command::SwitchTheme(name)   => { apply_theme(app, name);          return; }

        // --- Sub-mode entries ---
        Command::EnterGotoMode => {
            let extend = app.mode == Mode::Select;
            app.mode = Mode::Goto { extend };
            app.popup = Some(crate::popup::Popup::which_key("g", prefix_hints(app, 'g')));
            return;
        }
        Command::EnterJumpMode => {
            let extend = app.mode == Mode::Select;
            // Label only what is actually on screen.  In a notebook the
            // buffer is the focused *cell*, so its visible line range comes
            // from the cell-stack scroll anchor — `app.scroll_row` belongs to
            // the plain editor and would label from the top of the cell,
            // leaving a scrolled long cell with no visible labels at all.
            let (first_line, rows) = if app.in_notebook_nav() {
                scroll::notebook_visible_source_lines(app).unwrap_or((0, 0))
            } else {
                (app.scroll_row, app.viewport_height)
            };
            let positions = jump::visible_word_starts(&app.buffer.rope, first_line, rows);
            let jump_keys: Vec<char> = app.config.ui.jump_keys.chars().collect();
            app.jump.labels = jump::generate_labels(&positions, &jump_keys);
            app.jump.typed = String::new();
            app.popup = None;
            app.mode = Mode::Jump { extend };
            return;
        }
        Command::FindCharForward => {
            app.mode = Mode::FindChar { dir: FindDir::Forward, till: false, extend };
            app.popup = Some(crate::popup::Popup::which_key(
                "f",
                vec![KeyHint::binding("any char", "move cursor to next occurrence")],
            ));
            return;
        }
        Command::TillCharForward => {
            app.mode = Mode::FindChar { dir: FindDir::Forward, till: true, extend };
            app.popup = Some(crate::popup::Popup::which_key(
                "t",
                vec![KeyHint::binding("any char", "move cursor till next occurrence")],
            ));
            return;
        }
        Command::FindCharBackward => {
            app.mode = Mode::FindChar { dir: FindDir::Backward, till: false, extend };
            app.popup = Some(crate::popup::Popup::which_key(
                "F",
                vec![KeyHint::binding("any char", "move cursor to previous occurrence")],
            ));
            return;
        }
        Command::TillCharBackward => {
            app.mode = Mode::FindChar { dir: FindDir::Backward, till: true, extend };
            app.popup = Some(crate::popup::Popup::which_key(
                "T",
                vec![KeyHint::binding("any char", "move cursor till previous occurrence")],
            ));
            return;
        }

        // --- Editing ---
        Command::DeleteSelection => {
            text::delete_selection(app);
            if app.mode == Mode::Select {
                app.mode = Mode::Normal;
            }
        }
        Command::ChangeSelection => {
            text::delete_selection(app);
            app.mode = Mode::Insert;
        }
        Command::YankSelection => {
            if browsing_output {
                if let Some(text) = notebook::yank_output_selection(app) {
                    let n = text.chars().count();
                    app.clipboard = text.clone();
                    crate::clipboard::write(&text);
                    app.messages.show(format!("Yanked {n} chars from output"));
                    if let Some((_, s)) = app.notebook.as_mut() {
                        s.output_anchor = None;
                    }
                    if app.mode == Mode::Select {
                        app.mode = Mode::Normal;
                    }
                    return;
                }
            }
            text::yank_selection(app);
            if app.mode == Mode::Select {
                app.mode = Mode::Normal;
            }
        }
        Command::PasteAfter  => text::paste_after(app),
        Command::PasteBefore => text::paste_before(app),
        Command::Undo | Command::Redo => text::undo_redo(app, matches!(cmd, Command::Redo)),
        Command::OpenLineBelow => {
            text::open_line_below(app);
            return;
        }
        Command::OpenLineAbove => {
            text::open_line_above(app);
            return;
        }

        // --- Mode transitions ---
        Command::EnterInsert => {
            app.mode = Mode::Insert;
            return;
        }
        Command::EnterInsertAfter => {
            app.selection = Selection::point(text::after_cursor(app, app.selection.head));
            app.mode = Mode::Insert;
            return;
        }
        Command::EnterInsertAtLineStart => {
            app.selection = motion::move_line_first_non_ws(&app.buffer.rope, app.selection, false);
            app.mode = Mode::Insert;
            return;
        }
        Command::EnterInsertAtLineEnd => {
            let le = motion::move_line_end(&app.buffer.rope, app.selection, false);
            app.selection = Selection::point(text::after_cursor(app, le.head));
            app.mode = Mode::Insert;
            return;
        }
        Command::EnterNormal => {
            if app.mode == Mode::Insert {
                app.insert_session_active = false;
                let rope = &app.buffer.rope;
                let pos = app.selection.head;
                let ls = if rope.len_chars() > 0 {
                    let li = rope.char_to_line(pos.min(rope.len_chars()));
                    rope.line_to_char(li)
                } else {
                    0
                };
                app.selection = Selection::point(if pos > ls { pos - 1 } else { pos });
            } else {
                app.selection = Selection::point(app.selection.head);
                // Esc with nothing else to leave turns the match highlight off.
                if app.mode == Mode::Normal {
                    search::clear_highlight(app);
                }
            }
            app.mode = Mode::Normal;
            // The call-signature hint only makes sense while typing arguments.
            app.signature.text = None;
            // Collapse (don't end) an active output-text selection: stay on
            // the same output row/col, just drop the anchor — mirrors how
            // Esc collapses `app.selection` above instead of leaving the cell.
            if let Some((_, s)) = app.notebook.as_mut() {
                s.output_anchor = None;
            }
            return;
        }
        Command::EnterSelect => {
            app.mode = Mode::Select;
            // Seed the output-selection anchor at the current position so a
            // `y` right after entering Select mode (before any motion) still
            // yanks — see `Command::YankSelection`.
            if let Some((_, s)) = app.notebook.as_mut() {
                if let Some(row) = s.output_row {
                    s.output_anchor = Some((row, s.output_col));
                }
            }
            return;
        }
        Command::EnterCommandMode => {
            app.mode = Mode::Command;
            app.command_buf.clear();
            return;
        }

        Command::ToggleGitGutter => {
            settings::toggle(app, "editor.git_gutter");
            return;
        }

        // --- Text objects (`m`) ---
        Command::EnterMatchMode => {
            let from_select = app.mode == Mode::Select;
            app.mode = Mode::Match { scope: None, from_select };
            app.popup = Some(crate::popup::Popup::which_key("m", match_prefix_hints()));
            return;
        }
        Command::SelectTextObject(object, scope) => {
            select_text_object(app, *object, *scope);
            return;
        }
        Command::MatchBracket => {
            match_bracket(app);
            return;
        }

        // --- Code folding ---
        Command::EnterFoldMode => {
            app.mode = crate::mode::Mode::Fold;
            app.popup = Some(crate::popup::Popup::which_key("z", prefix_hints(app, 'z')));
            return;
        }
        Command::FoldToggle => {
            app.fold.toggle_at_line(cursor_line(app));
            normalize_cursor_folds(app);
            return;
        }
        Command::FoldClose => {
            if !app.fold.close_at_line(cursor_line(app)) {
                app.messages.show("Nothing to fold here");
            }
            normalize_cursor_folds(app);
            return;
        }
        Command::FoldOpen => {
            if !app.fold.open_at_line(cursor_line(app)) {
                app.messages.show("No fold to open here");
            }
            return;
        }
        Command::FoldToggleAll => {
            if app.fold.folded.is_empty() {
                app.fold.close_all();
                normalize_cursor_folds(app);
            } else {
                app.fold.open_all();
            }
            return;
        }
        Command::FoldCloseAll => {
            app.fold.close_all();
            normalize_cursor_folds(app);
            return;
        }
        Command::FoldOpenAll => {
            app.fold.open_all();
            return;
        }
        Command::FoldCloseType | Command::FoldOpenType => {
            fold_by_type(app, matches!(cmd, Command::FoldCloseType));
            return;
        }

        // --- File / application ---
        Command::Write | Command::WriteForce => {
            buffers::write_buffer(app, matches!(cmd, Command::WriteForce));
            return;
        }
        Command::WriteAs(_) if app.buffer.path.as_deref().map(is_special_path).unwrap_or(false) => {
            app.messages.show("Special buffer — nothing to save");
            return;
        }
        Command::WriteAs(_) if app.notebook.is_some() => {
            app.messages.show("Notebook — :write-as saves the focused cell's text only; use :w to save the notebook");
            return;
        }
        Command::WriteAs(path) => {
            let path = path.clone();
            let old_lang = app.lsp_language.clone();
            let old_path = app.buffer.path.clone();

            let result = app.buffer.save(Some(&path), false);
            let ok = report_save(app, result, |app| {
                app.messages.show(format!("Saved {path}"));
                refresh_git(app);
            });
            if !ok {
                return;
            }

            // The buffer now lives at a new path — its identity (highlighter,
            // language, LSP registration, buffer-list membership) must follow
            // it, the same way `open_file_at` sets these up for a freshly
            // opened file.
            if let Some(new_path) = app.buffer.path.clone() {
                if let (Some(lang), Some(old_path)) = (old_lang, old_path) {
                    if old_path != new_path {
                        app.lsp.did_close(&lang, &old_path);
                    }
                }

                app.lsp_language = crate::lang::lang_for_path(&new_path).map(str::to_owned);
                app.highlighter = crate::highlight::Highlighter::new(Some(&new_path));
                edit::limit_large_buffer(app);
                recompute_highlights(app);

                if let Some(lang) = app.lsp_language.clone() {
                    let file_dir = new_path.parent().filter(|p| !p.as_os_str().is_empty());
                    if let Some(server_config) = app.config.language_servers.get(&lang).cloned() {
                        app.lsp.ensure_server(&lang, &server_config, file_dir);
                    }
                    if app.lsp.is_ready(&lang) {
                        let text = app.buffer.rope.to_string();
                        app.lsp.did_open(&lang, &new_path, &text);
                    }
                }

                register_buffer(&mut app.open_buffers, &new_path);
                rebuild_diag_cache(app);
            }
            return;
        }
        Command::NewFile => {
            app.command_buf.clear();
            app.mode = Mode::Prompt { kind: crate::mode::PromptKind::NewFile };
            return;
        }
        Command::NewNotebook => {
            app.command_buf.clear();
            app.mode = Mode::Prompt { kind: crate::mode::PromptKind::NewNotebook };
            return;
        }
        Command::Quit => {
            // Sweep EVERY buffer in the session, not just the active one — a
            // modified notebook or file stashed by a buffer switch would
            // otherwise be silently discarded (and its recovery file deleted
            // by the clean-exit cleanup).
            let unsaved = unsaved_buffer_names(app);
            if unsaved.is_empty() {
                app.should_quit = true;
            } else {
                app.messages.show(format!(
                    "Unsaved changes in {} — :w to write, :q! to force quit",
                    unsaved.join(", ")
                ));
            }
            return;
        }
        Command::ForceQuit => {
            app.should_quit = true;
            return;
        }
        Command::Reload => {
            buffers::reload(app);
            return;
        }
        Command::WriteQuit => {
            buffers::write_and_quit(app);
            return;
        }

        Command::BufferClose | Command::BufferForceClose => {
            buffers::close_buffer(app, matches!(cmd, Command::BufferForceClose));
            return;
        }

        Command::BufferNext => {
            navigate_buffer(app, 1);
            return;
        }
        Command::BufferPrev => {
            navigate_buffer(app, -1);
            return;
        }
        Command::SwitchToScratch => {
            switch_to_special_buffer(app, crate::app::SCRATCH_BUFFER);
            return;
        }
        Command::SwitchToMessages => {
            switch_to_special_buffer(app, crate::app::MESSAGES_BUFFER);
            return;
        }

        Command::ToggleLineNumbers => {
            settings::toggle(app, "editor.line_numbers");
            return;
        }
        Command::ToggleRelativeLineNumbers => {
            settings::toggle(app, "editor.relative_line_numbers");
            return;
        }

        // --- Scripting ---
        Command::Shell(cmd_str) => {
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(cmd_str)
                .output();
            match output {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let msg = if !stdout.is_empty() {
                        stdout.chars().take(200).collect::<String>()
                    } else if !stderr.is_empty() {
                        stderr.chars().take(200).collect::<String>()
                    } else {
                        format!("exit code: {}", out.status)
                    };
                    app.messages.show(msg);
                }
                Err(e) => app.messages.show(format!("shell error: {e}")),
            }
            return;
        }

        // --- Notebook commands ---
        Command::NotebookNextCell => {
            let target = app.notebook.as_ref()
                .map(|(_, s)| s.focused_cell + 1)
                .unwrap_or(0);
            notebook::switch_focused_cell(app, target);
            return;
        }
        Command::NotebookPrevCell => {
            let target = app.notebook.as_ref()
                .map(|(_, s)| s.focused_cell.saturating_sub(1))
                .unwrap_or(0);
            notebook::switch_focused_cell(app, target);
            return;
        }
        Command::NotebookExecuteCell => {
            notebook::execute_focused_cell(app);
            return;
        }
        Command::NotebookRestartKernel => {
            notebook::restart_kernel(app);
            return;
        }
        Command::NotebookInterruptKernel => {
            notebook::interrupt_kernel(app);
            return;
        }
        Command::NotebookExecuteAndAdvance => {
            execute(app, &Command::NotebookExecuteCell);
            execute(app, &Command::NotebookNextCell);
            return;
        }
        Command::NotebookExecuteAllCells => {
            notebook::execute_all_cells(app, false);
            return;
        }
        Command::NotebookExecuteCellsBelow => {
            notebook::execute_all_cells(app, true);
            return;
        }
        Command::ExportDocument(fmt) => {
            export::start_export(app, fmt);
            return;
        }
        Command::NotebookUndoStructural | Command::NotebookRedoStructural => {
            let redo = matches!(cmd, Command::NotebookRedoStructural);
            notebook::structural_history_step(app, redo);
            return;
        }
        Command::NotebookNewCellBelow => {
            notebook::insert_new_cell(app, false);
            return;
        }
        Command::NotebookNewCellAbove => {
            notebook::insert_new_cell(app, true);
            return;
        }
        Command::NotebookDeleteCell => {
            notebook::delete_cell(app);
            return;
        }
        Command::NotebookClearOutputs => {
            notebook::clear_outputs(app);
            return;
        }
        Command::NotebookCellToMarkdown | Command::NotebookCellToCode => {
            notebook::convert_cell(app, matches!(cmd, Command::NotebookCellToMarkdown));
            return;
        }
        Command::NotebookGotoError => {
            notebook::goto_focused_cell_error(app);
            return;
        }
        Command::NotebookFollowError => {
            notebook::follow_output_error_link(app);
            return;
        }

        // --- Notebook cell folding ---
        Command::NotebookToggleFoldCell => {
            if let Some((_, ref mut state)) = app.notebook {
                let idx = state.focused_cell;
                state.toggle_cell_fold(idx);
            }
            return;
        }
        Command::NotebookToggleOutputExpand => {
            let Some((nb, state)) = app.notebook.as_mut() else {
                app.messages.show("Not a notebook");
                return;
            };
            let idx = state.focused_cell;
            let has_output = nb.cells.get(idx).map(|c| !c.outputs.is_empty()).unwrap_or(false);
            if !has_output {
                app.messages.show("Cell has no output");
                return;
            }
            // The cursor may be parked deep in the output block; collapsing
            // shrinks it under them, so drop back to the source.
            state.output_row = None;
            let expanded = state.toggle_output_expand(idx);
            app.messages.show(if expanded {
                "Output expanded — j/k scrolls the whole block"
            } else {
                "Output collapsed"
            });
            update_scroll(app);
            return;
        }
        Command::NotebookToggleAllFolds => {
            if let Some((ref nb, ref mut state)) = app.notebook {
                let count = nb.cells.len();
                // If any non-focused cell is unfolded, fold all; otherwise unfold all.
                let any_unfolded = (0..count)
                    .any(|i| i != state.focused_cell && !state.folded_cells.contains(&i));
                if any_unfolded {
                    state.fold_all_cells(count);
                } else {
                    state.unfold_all_cells();
                }
            }
            return;
        }

        // --- Cell edit overlay ---
        Command::NotebookOpenCellEdit => {
            app.cell_focused_edit = true;
            app.mode = Mode::Normal;
            return;
        }
        Command::NotebookCloseCellEdit => {
            app.cell_focused_edit = false;
            app.mode = Mode::Normal;
            // Flush the edited cell to the LSP servers (notebook-sync or
            // per-cell plain doc, chosen per server by the manager).
            let nb_info = app.notebook.as_ref()
                .map(|(nb, _)| (nb.metadata.kernel_language.clone(), nb.path.clone()));
            if let (Some((lang, nb_path)), Some(path)) = (nb_info, app.buffer.path.clone()) {
                let notebook_uri = crate::lsp::path_to_uri(&nb_path);
                let cell_uri = crate::lsp::path_to_uri(&path);
                let text = app.buffer.rope.to_string();
                app.lsp.notebook_did_change_cell(&lang, &notebook_uri, &cell_uri, &text);
            }
            return;
        }

        // --- Notebook ---
        // Open the current `.ipynb` buffer as a notebook. A no-op when one is
        // already open (there's no separate notebook navigation mode anymore —
        // cell navigation is J/K within Normal mode).
        Command::EnterNotebook => {
            if app.notebook.is_none()
                && app.buffer.path.as_ref()
                    .and_then(|p| p.extension())
                    .and_then(|e| e.to_str()) == Some("ipynb")
            {
                if let Some(path) = app.buffer.path.clone() {
                    open_as_notebook(app, &path);
                }
            }
            return;
        }

        // --- Search ---
        Command::SearchForward | Command::SearchBackward => {
            search::begin(app, matches!(cmd, Command::SearchForward));
            return;
        }
        Command::SearchNext => {
            search::search_jump(app, false);
            return;
        }
        Command::SearchPrev => {
            search::search_jump(app, true);
            return;
        }

        // --- Page scroll ---
        // A page is just N vertical steps, so in a notebook it flows across
        // cells and through output blocks exactly like `j`/`k` — otherwise it
        // would stall at the edges of the focused cell. In Select mode it
        // extends the selection to the landing line, same as `j`/`k` (and, as
        // with them, stays inside the focused cell rather than crossing into
        // another cell's source, which the selection can't span).
        Command::PageDown => {
            let half = (app.viewport_height / 2).max(1);
            for _ in 0..half {
                let extending_output = extend && browsing_output;
                if (!extend || extending_output) && notebook::notebook_vertical(app) && notebook::notebook_move_down(app, extend) {
                    continue;
                }
                if !visual_move(app, extend, true) {
                    app.selection = motion::move_down(&app.buffer.rope, app.selection, extend);
                }
            }
        }
        Command::PageUp => {
            let half = (app.viewport_height / 2).max(1);
            for _ in 0..half {
                let extending_output = extend && browsing_output;
                if (!extend || extending_output) && notebook::notebook_vertical(app) && notebook::notebook_move_up(app, extend) {
                    continue;
                }
                if !visual_move(app, extend, false) {
                    app.selection = motion::move_up(&app.buffer.rope, app.selection, extend);
                }
            }
        }

        // --- LSP ---
        Command::LspShowDocumentation => { lsp::lsp_request(app, LspRequestKind::Hover);          return; }
        Command::LspGotoDefinition   => { lsp::lsp_request(app, LspRequestKind::Definition);      return; }
        Command::LspGotoReferences   => { lsp::lsp_request(app, LspRequestKind::References);      return; }
        Command::LspGotoTypeDefinition => { lsp::lsp_request(app, LspRequestKind::TypeDefinition); return; }
        Command::LspGotoImplementation => { lsp::lsp_request(app, LspRequestKind::Implementation); return; }
        Command::LspRequestCompletion => { lsp::lsp_request(app, LspRequestKind::Completion);     return; }
        Command::LspCodeActions      => { lsp::lsp_code_actions_request(app);                     return; }
        Command::LspDoctor           => { doctor::lsp_doctor(app);                               return; }
        Command::FormatDocument => {
            if run_shell_formatter(app) {
                return; // handled (success or failure message already set)
            }
            // No shell formatter configured — fall back to LSP.
            let Some((lang, path)) = lsp::require_lang_path(
                app,
                "No formatter configured for this file type",
                "Save the file before formatting",
            ) else {
                return;
            };
            if !app.lsp.is_ready(&lang) {
                app.messages.show("No formatter configured (add [formatters.python] to config, or wait for LSP)");
                return;
            }
            let tab_size = app.config.editor.tab_width;
            if !app.lsp.format_document(&lang, &path, tab_size, true) {
                app.messages.show("No formatter configured — add [formatters.<lang>] to your config");
            }
            return;
        }
        Command::OpenConfig => {
            let path = match crate::config::config_file_path() {
                Some(p) => p,
                None => {
                    app.messages.show("Could not determine config file path");
                    return;
                }
            };
            if !path.exists() {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&path, "");
            }
            lsp::open_file_at(app, &path, 0, 0);
            return;
        }
        Command::ReloadConfig => {
            let (config, warning) = crate::config::Config::load_reporting();
            let warnings: Vec<String> =
                warning.into_iter().chain(settings::replace_config(app, config)).collect();
            if warnings.is_empty() {
                app.messages.show("Config reloaded");
            }
            for w in warnings {
                app.messages.show(w);
            }
            return;
        }
        Command::Set(arg) => {
            settings::set(app, arg);
            return;
        }
        Command::Toggle(key) => {
            settings::toggle(app, key);
            return;
        }

        // --- Editing (continued) ---
        Command::CommentRegion => {
            text::comment_region(app);
            if app.mode == Mode::Select {
                app.mode = Mode::Normal;
            }
        }
        Command::IndentRegion => text::indent_region(app),
        Command::DedentRegion => text::dedent_region(app),

        Command::KillToEndOfLine => {
            let pos = app.selection.head;
            if app.buffer.rope.len_chars() > 0 {
                let eol = motion::move_line_end(&app.buffer.rope, Selection::point(pos), false).head;
                if pos <= eol {
                    app.selection = Selection::new(pos, eol);
                    text::delete_selection(app);
                }
            }
            if app.mode == Mode::Select {
                app.mode = Mode::Normal;
            }
            return;
        }

        Command::ScrollCursorCenter => {
            let rope = &app.buffer.rope;
            let cursor_line = if rope.len_chars() > 0 {
                rope.char_to_line(app.selection.head.min(rope.len_chars()))
            } else {
                0
            };
            let half = (app.viewport_height / 2).max(1);
            app.scroll_row = cursor_line.saturating_sub(half);
            app.scroll_row = app.fold.normalize_scroll_row(app.scroll_row);
            app.scroll_sub = 0;
            return;
        }

        Command::ToggleWordWrap => {
            settings::toggle(app, "editor.word_wrap");
            return;
        }
        Command::ShowDashboard => {
            app.show_splash = true;
            return;
        }

        // --- Tabular data view ---
        // (In the table view these are handled by `table::handle` above.)
        Command::OpenAsTable => {
            table::open_current_as_table(app);
            return;
        }
        Command::TableClose => {
            app.messages.show("No table open");
            return;
        }
        Command::TableCloseCell => {
            if !table::close_cell_buffer(app) {
                app.messages.show("Not a table cell buffer");
            }
            return;
        }
        Command::TableCloseDerived => {
            app.messages.show("No table open");
            return;
        }
        // A local database file is a path, not a secret — see `exec::attach`.
        Command::Attach(arg) => {
            // Bare `:attach` needs a path, and the palette can only ever invoke
            // it bare — so ask for one in the minibuffer, the same way
            // `:new-file` / `:new-notebook` do, instead of answering with a
            // listing the user did not ask for.
            if arg.trim().is_empty() {
                app.command_buf.clear();
                app.mode = Mode::Prompt { kind: crate::mode::PromptKind::Attach };
                return;
            }
            attach::attach(app, arg);
            return;
        }
        Command::Detach(arg) => {
            attach::detach(app, arg);
            return;
        }
        // The kernel bridge: what the user's own code built, in the grid.
        Command::KernelVariables => {
            bridge::list_variables(app);
            return;
        }
        Command::ViewVariable(name) => {
            bridge::view_variable(app, name);
            return;
        }
        Command::SchemaBrowser => {
            attach::open_schema_browser(app);
            return;
        }
        Command::SqlBuffer => {
            sql::open_buffer(app);
            return;
        }
        Command::SqlRun => {
            sql::run(app);
            return;
        }

        // --- Version control ---
        //
        // `version-control` and `conflicts` are the doors in.  Everything else
        // acts on the view's selection, so it is handled by `vcs::handle`
        // above and only reaches here when the view is *not* open — which is
        // worth saying rather than silently ignoring.
        Command::VcsOpen => {
            vcs::open(app);
            return;
        }
        // Reachable from anywhere: a conflict is a state the *repository* is
        // in, not a property of what happens to be open.
        Command::ConflictOpen => {
            vcs::open_conflicts(app);
            return;
        }
        Command::ConflictTakeSide
        | Command::ConflictTakeLeft
        | Command::ConflictTakeRight
        | Command::ConflictTakeLeftAll
        | Command::ConflictTakeRightAll
        | Command::ConflictNextHunk
        | Command::ConflictPrevHunk
        | Command::ConflictToggleBase
        | Command::ConflictEditHunk
        | Command::ConflictWriteFile
        | Command::ConflictHelp
        | Command::VcsClose
        | Command::VcsRefresh
        | Command::VcsEnter
        | Command::VcsFocusNext
        | Command::VcsNextFile
        | Command::VcsPrevFile
        | Command::VcsToggleStage
        | Command::VcsDiscard
        | Command::VcsStageAll
        | Command::VcsUnstageAll
        | Command::VcsBranchMenu
        | Command::VcsStashMenu
        | Command::VcsLogMenu
        | Command::VcsSwitch
        | Command::VcsDeleteBranch
        | Command::VcsMerge
        | Command::VcsRebase
        | Command::VcsStashPop
        | Command::VcsStashApply
        | Command::VcsStashDrop
        | Command::VcsCherryPick
        | Command::VcsRevert
        | Command::VcsResetSoft
        | Command::VcsResetMixed
        | Command::VcsContinue
        | Command::VcsAbort
        | Command::VcsUndoEdit
        | Command::VcsRemoveStep
        | Command::VcsReset
        | Command::VcsApply
        | Command::VcsUndo
        | Command::VcsGitStatus
        | Command::VcsHelp
        | Command::VcsNewBranch(_)
        | Command::VcsCommit(_)
        | Command::VcsAmend(_)
        | Command::VcsRenameBranch(_)
        | Command::VcsStashPush(_)
        | Command::VcsTag(_) => {
            app.messages.show(format!(
                "`{}` works in the version-control view (`:vc` opens it)",
                cmd.name()
            ));
            return;
        }
        // A display preference, so it works from anywhere — the grid does not
        // have to be open to set how the next one is drawn.
        Command::TableToggleSparkline => {
            settings::toggle(app, "table.column_sparkline");
            return;
        }
        Command::TableSort
        | Command::TableFilter
        | Command::TableGroupBy
        | Command::TableUndoTransform
        | Command::TableClearTransforms
        | Command::TableOpenCell
        | Command::TablePeekCell
        | Command::TableYankCell
        | Command::TableYankRow
        | Command::TableColumnSummary
        | Command::TableColumnFrequency
        | Command::TablePlot(_)
        | Command::TableScatter(_)
        | Command::TableLine(_)
        | Command::TableHistogram(_)
        | Command::TablePlotAgainst => {
            app.messages.show("No table open");
            return;
        }
        Command::PlotClose | Command::PlotLogX | Command::PlotLogY => {
            app.messages.show("No plot open");
            return;
        }
    }

    // If a motion landed the cursor inside a hidden fold, snap out direction-aware.
    normalize_cursor_folds_directional(app, pre_exec_line);
    update_scroll(app);
}

/// How the text on screen is soft-wrapped, if it is.
///
/// The two views wrap by different rules and each must be followed exactly:
/// the plain editor breaks **hard** at the text width, notebook cells break at
/// **word boundaries**. Both widths and both rules come from what the renderer
/// itself uses, so a visual `j` always lands on the row drawn below the cursor.
enum WrapKind {
    /// Plain editor (`editor.word_wrap`), hard break at `width` display columns.
    Hard { width: usize },
    /// Notebook cell source, word-wrapped to `width` columns.
    Words { width: usize },
}

fn wrap_kind(app: &App) -> Option<WrapKind> {
    if app.in_notebook_nav() {
        return scroll::focused_cell_wrap_width(app)
            .filter(|w| *w > 0)
            .map(|width| WrapKind::Words { width });
    }
    if !app.config.editor.word_wrap {
        return None;
    }
    match crate::ui::text_width(app) {
        0 => None,
        width => Some(WrapKind::Hard { width }),
    }
}

/// Char offsets within `line` at which each of its visual rows starts, by
/// the rule the view on screen wraps with.
fn wrap_row_starts(app: &App, kind: &WrapKind, line: usize) -> Vec<usize> {
    let rope = &app.buffer.rope;
    match *kind {
        WrapKind::Hard { width } => crate::render_util::wrap_row_starts(
            rope.line(line),
            width,
            app.config.editor.tab_width,
        ),
        WrapKind::Words { width } => {
            let text = rope.line(line).to_string();
            crate::render_util::wrap_segments(text.trim_end_matches(['\n', '\r']), width)
                .into_iter()
                .map(|(off, _)| off)
                .collect()
        }
    }
}

/// Move the cursor one *visual* row when the text is soft-wrapped.  Returns
/// false when nothing is wrapped, leaving the caller to move by logical lines.
///
/// Without this a wrapped paragraph is a single `j`: the cursor leaves the
/// three rows it visibly occupies and lands on the next paragraph.
pub(crate) fn visual_move(app: &mut App, extend: bool, down: bool) -> bool {
    let Some(kind) = wrap_kind(app) else {
        return false;
    };
    let new_sel = {
        let rope = &app.buffer.rope;
        let starts = |line: usize| wrap_row_starts(app, &kind, line);
        let wrap = motion::Wrap { row_starts: &starts, tab_width: app.config.editor.tab_width };
        if down {
            motion::move_visual_down(rope, app.selection, extend, &wrap)
        } else {
            motion::move_visual_up(rope, app.selection, extend, &wrap)
        }
    };
    app.selection = new_sel;
    true
}

/// `(visual row index, row count)` for the cursor's logical line, or `(0, 1)`
/// when nothing wraps.
fn cursor_visual_row(app: &App) -> (usize, usize) {
    let Some(kind) = wrap_kind(app) else {
        return (0, 1);
    };
    let rope = &app.buffer.rope;
    let starts = |line: usize| wrap_row_starts(app, &kind, line);
    let wrap = motion::Wrap { row_starts: &starts, tab_width: app.config.editor.tab_width };
    motion::visual_row_of(rope, app.selection.head, &wrap)
}

/// Chars between the start of the cursor's visual row and the cursor — the
/// column to keep when `j`/`k` carry it into another notebook cell.
fn cursor_row_col(app: &App) -> usize {
    let rope = &app.buffer.rope;
    let pos = app.selection.head.min(rope.len_chars());
    let line = rope.char_to_line(pos);
    let off = pos - rope.line_to_char(line);
    let row_start = wrap_kind(app)
        .and_then(|kind| wrap_row_starts(app, &kind, line).into_iter().rfind(|&s| s <= off))
        .unwrap_or(0);
    off - row_start
}

/// Put the cursor `col` chars into the first (or, with `last_row`, the last)
/// visual row of `line`, clamped to that row.
fn place_cursor_on_row(app: &mut App, line: usize, last_row: bool, col: usize) {
    let rope = &app.buffer.rope;
    if rope.len_chars() == 0 {
        app.selection = Selection::point(0);
        return;
    }
    let line = line.min(rope.len_lines().saturating_sub(1));
    let content = rope.line(line).chars().take_while(|c| !matches!(c, '\n' | '\r')).count();
    let mut starts = match wrap_kind(app) {
        Some(kind) => wrap_row_starts(app, &kind, line),
        None => vec![0],
    };
    // A line exactly filling its rows has a trailing row with nothing on it.
    starts.retain(|&s| s == 0 || s < content);
    let row = if last_row { starts.len() - 1 } else { 0 };
    let row_end = starts.get(row + 1).copied().unwrap_or(content);
    let off = (starts[row] + col).min(row_end.saturating_sub(1)).max(starts[row]);
    app.selection = Selection::point(rope.line_to_char(line) + off);
}

/// True when the cursor is on the last visual row of its line — the point at
/// which `j` should leave the cell rather than move down inside it.
fn at_last_visual_row(app: &App) -> bool {
    let (idx, rows) = cursor_visual_row(app);
    idx + 1 >= rows
}

/// True when the cursor is on the first visual row of its line.
fn at_first_visual_row(app: &App) -> bool {
    cursor_visual_row(app).0 == 0
}

/// Which-key hints for the `prefix` sub-mode (`g`, `z`), generated from the
/// keymap: what the current view binds after `prefix`, less what can't run
/// here right now.  Rebinding a key in `[keys]` changes the popup with it.
pub(crate) fn prefix_hints(app: &App, prefix: char) -> Vec<KeyHint> {
    let layer = crate::input::keymap_layer(app);
    // A bufferless view lists only its own meanings: the text ones it would
    // inherit are refused there.
    let text = app.view().has_text_buffer();
    app.keymap
        .continuations(layer, &[crate::keymap::KeyBinding::char(prefix)], text)
        .into_iter()
        .filter_map(|(key, binding)| {
            let label = if text { hint_label(app, binding)? } else { binding.describe() };
            Some(KeyHint::binding(&crate::keymap::format_key_binding(&key), &label))
        })
        .collect()
}

/// A text view's popup label for `binding`, or `None` when it can't run now.
fn hint_label(app: &App, binding: &crate::keymap::Binding) -> Option<String> {
    let cmd = binding.cmds.first()?;
    let lsp_ready = || app.current_language().is_some_and(|l| app.lsp.is_ready(l));
    match cmd {
        Command::LspCodeActions
        | Command::LspShowDocumentation
        | Command::LspGotoDefinition
        | Command::LspGotoReferences
        | Command::LspGotoTypeDefinition
        | Command::LspGotoImplementation
            if !lsp_ready() =>
        {
            None
        }
        Command::KernelVariables if app.compute.active_key().is_none() => None,
        Command::NotebookToggleOutputExpand if app.notebook.is_none() => None,
        // Only inside a foldable block, named so the effect is unambiguous.
        Command::FoldCloseType | Command::FoldOpenType => {
            let what = app.fold.type_at_line(cursor_line(app))?.describe();
            let verb = if matches!(cmd, Command::FoldCloseType) { "fold" } else { "unfold" };
            Some(format!("{verb} every {what} block"))
        }
        _ => Some(binding.describe()),
    }
}

/// The buffer line the cursor is on (0 for an empty buffer).
fn cursor_line(app: &App) -> usize {
    let rope = &app.buffer.rope;
    if rope.len_chars() == 0 {
        return 0;
    }
    rope.char_to_line(app.selection.head.min(rope.len_chars()))
}

/// The `m` sub-mode's first key.  Kept beside the object list because the two
/// popups are one gesture, and pinned by `match_hints_only_advertise_real_keys`.
fn match_prefix_hints() -> Vec<KeyHint> {
    MATCH_PREFIX_KEYS.iter().map(|(k, d)| KeyHint::binding(k, d)).collect()
}

/// Every key `handle_match` answers before a scope is chosen.
const MATCH_PREFIX_KEYS: &[(&str, &str)] = &[
    ("i", "select inside an object"),
    ("o", "select outside an object, delimiters included"),
    ("m", "jump to the matching bracket"),
];

/// The object keys, labelled.  Only the objects this buffer can actually
/// produce: `mif` in a plain text file would have nothing to parse.
pub(crate) fn match_object_hints(app: &App) -> Vec<KeyHint> {
    use crate::textobject::TextObject;
    let hint = KeyHint::binding;
    let mut hints = vec![
        hint("w", "word"),
        hint("W", "WORD, to the whitespace"),
        hint("m", "nearest bracket pair"),
        hint("(", "parentheses  [b, )]"),
        hint("[", "brackets  [r, ]]"),
        hint("{", "braces  [B, }]"),
        hint("<", "angle brackets  [>]"),
        hint("\"", "double quotes"),
        hint("'", "single quotes"),
        hint("`", "backticks"),
        hint("p", "paragraph"),
    ];
    let language = app.highlighter.language;
    for (key, label, object) in [
        ("f", "function  [syntax]", TextObject::Function),
        ("c", "class or type  [syntax]", TextObject::Class),
        ("a", "parameter or argument  [syntax]", TextObject::Parameter),
    ] {
        if crate::textobject::available(language, object) {
            hints.push(hint(key, label));
        }
    }
    hints
}

/// Select the object at the cursor, leaving the editor in Select mode so the
/// usual operators (`d`, `y`, `c`) act on it.
fn select_text_object(
    app: &mut App,
    object: crate::textobject::TextObject,
    scope: crate::textobject::Scope,
) {
    let language = app.highlighter.language;
    if !crate::textobject::available(language, object) {
        app.messages.show(format!(
            "No {} object here — this buffer has no syntax tree",
            object.describe()
        ));
        return;
    }
    match crate::textobject::range(&app.buffer.rope, language, app.selection.head, object, scope) {
        Some((start, end)) => {
            app.selection = crate::selection::Selection::new(start, end);
            app.mode = Mode::Select;
            update_scroll(app);
        }
        None => app.messages.show(format!("No {} here", object.describe())),
    }
}

/// `mm`: to the other half of the pair at (or around) the cursor, extending the
/// selection when one is being made.
fn match_bracket(app: &mut App) {
    match crate::textobject::matching_bracket(&app.buffer.rope, app.selection.head) {
        Some(pos) => {
            app.selection = if app.mode == Mode::Select {
                crate::selection::Selection::new(app.selection.anchor, pos)
            } else {
                crate::selection::Selection::point(pos)
            };
            update_scroll(app);
        }
        None => app.messages.show("No matching bracket here"),
    }
}

/// Fold (or unfold) every block of the same kind, depth and key as the one the
/// cursor is in — the "collapse all the records that look like this" operation.
fn fold_by_type(app: &mut App, close: bool) {
    let line = cursor_line(app);
    let Some(ty) = app.fold.type_at_line(line) else {
        app.messages.show("Cursor is not inside a foldable block");
        return;
    };
    let what = ty.describe();
    let n = if close {
        app.fold.close_type(&ty)
    } else {
        app.fold.open_type(&ty)
    };
    // The count is the point: it tells you whether you just collapsed the 128
    // sibling records you expected or one stray block.
    let total = app.fold.starts_of_type(&ty).len();
    app.messages.show(if n == 0 {
        format!(
            "All {total} {what} block{} already {}",
            if total == 1 { "" } else { "s" },
            if close { "folded" } else { "open" }
        )
    } else {
        format!(
            "{} {n} of {total} {what} block{}",
            if close { "Folded" } else { "Unfolded" },
            if total == 1 { "" } else { "s" }
        )
    });
    if close {
        normalize_cursor_folds(app);
    }
}

/// Execute a slice of commands in order.
pub fn run_many(app: &mut App, cmds: &[Command]) {
    for cmd in cmds {
        execute(app, cmd);
    }
}

/// Mark highlight spans as stale.  The render loop recomputes them once per
/// frame, so callers don't pay the tree-sitter cost on every keystroke.
pub fn recompute_highlights(app: &mut App) {
    app.highlights_dirty = true;
}

/// Recompute the buffer's fold ranges, dropping closed folds that no longer start a range.
pub fn refresh_fold_ranges(app: &mut App) {
    app.fold.ranges = app.highlighter.fold_ranges(&app.buffer.rope, app.buffer.id);
    app.fold.stale = false;
    let valid: std::collections::BTreeSet<usize> = app.fold.ranges.iter().map(|r| r.start).collect();
    app.fold.folded.retain(|s| valid.contains(s));
}

/// Bring fold ranges up to date before a fold command reads them.
fn ensure_fold_ranges(app: &mut App) {
    if app.fold.stale {
        refresh_fold_ranges(app);
    }
}

/// Kick off a background git refresh (branch + per-line diff marks for the
/// current buffer).  The result is applied by the run loop when it arrives —
/// a slow or absent git can never block the UI.
pub fn refresh_git(app: &mut App) {
    let path = if app.notebook.is_some() {
        None // notebook buffers have virtual paths; no per-line diff applies
    } else {
        app.buffer.path.clone().filter(|p| !is_special_path(p))
    };
    app.jobs.git = Some(crate::git::refresh(path));
}

/// Report the outcome of a save: on success runs `on_ok` (typically a
/// "Saved …" message, possibly plus a git refresh) and returns `true`; on
/// failure shows "Error: {e}" and returns `false`.
pub(crate) fn report_save<E: std::fmt::Display>(
    app: &mut App,
    result: Result<(), E>,
    on_ok: impl FnOnce(&mut App),
) -> bool {
    match result {
        Ok(()) => {
            on_ok(app);
            true
        }
        Err(e) => {
            app.messages.show(format!("Error: {e}"));
            false
        }
    }
}

/// Apply a finished background git refresh, if one is ready.  Returns true
/// when state changed (the caller should redraw).
pub fn poll_git(app: &mut App) -> bool {
    let Some(pending) = &app.jobs.git else { return false };
    let Some(info) = pending.poll() else { return false };
    app.jobs.git = None;
    app.git_branch = info.branch;
    app.git_diff = if app.config.editor.git_gutter {
        info.diff
    } else {
        Default::default()
    };
    true
}

/// Rebuild the per-line diagnostic cache for the current buffer.
/// Call this after diagnostics change or after switching files.
pub fn rebuild_diag_cache(app: &mut App) {
    app.diag_by_line.clear();
    if let Some(ref path) = app.buffer.path {
        let key = crate::lsp::diagnostic_key(path);
        if let Some(diags) = app.lsp.diagnostics.get(&key) {
            for d in diags {
                app.diag_by_line
                    .entry(d.line)
                    .or_default()
                    .push((d.col_start, d.col_end, d.severity.clone()));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ropey::Rope;

    // --- Code folding ---------------------------------------------------

    /// The JSON log shape the type-folding feature exists for: repeated
    /// records, each with the same keys.
    const JSON_LOG: &str = "{\n  \"entries\": [\n    {\n      \"ts\": 1,\n      \"payload\": {\n        \"a\": 1\n      }\n    },\n    {\n      \"ts\": 2,\n      \"payload\": {\n        \"a\": 2\n      }\n    }\n  ]\n}\n";

    fn app_with_json(src: &str) -> App {
        let mut app = App::new(None, Config::load());
        app.viewport_height = 40;
        app.viewport_width = 80;
        app.buffer.rope = Rope::from_str(src);
        app.fold.ranges =
            crate::fold::compute_fold_ranges(&app.buffer.rope, crate::highlight::Language::Json);
        assert!(!app.fold.ranges.is_empty(), "fixture must have folds");
        app
    }

    fn goto_line(app: &mut App, line: usize) {
        app.selection = Selection::point(app.buffer.rope.line_to_char(line));
    }

    /// `zo`/`zc` used to run the notebook output-expand command in every view,
    /// so in a plain file they answered "Not a notebook" and folding was only
    /// reachable through `za`.
    #[test]
    fn zo_and_zc_fold_a_plain_text_buffer_instead_of_asking_for_a_notebook() {
        let mut app = app_with_json(JSON_LOG);
        goto_line(&mut app, 5); // inside the first payload

        execute(&mut app, &Command::FoldClose);
        assert_eq!(app.fold.folded.iter().copied().collect::<Vec<_>>(), vec![4]);
        assert_ne!(app.messages.current(), Some("Not a notebook"));

        execute(&mut app, &Command::FoldOpen);
        assert!(app.fold.folded.is_empty());
    }

    /// Closing a fold the cursor is inside must not leave the cursor on a
    /// hidden line — it has to come back to the fold's visible start.
    #[test]
    fn closing_a_fold_brings_the_cursor_out_of_the_hidden_lines() {
        let mut app = app_with_json(JSON_LOG);
        goto_line(&mut app, 5);
        execute(&mut app, &Command::FoldClose);
        let line = app.buffer.rope.char_to_line(app.selection.head);
        assert_eq!(line, 4, "cursor sits on the fold indicator, not inside it");
        assert!(!app.fold.is_hidden(line));
    }

    #[test]
    fn zt_folds_every_record_of_the_same_shape_and_says_how_many() {
        let mut app = app_with_json(JSON_LOG);
        goto_line(&mut app, 3); // a field inside the first record

        execute(&mut app, &Command::FoldCloseType);
        assert_eq!(
            app.fold.folded.iter().copied().collect::<Vec<_>>(),
            vec![2, 8],
            "both records fold, from a cursor inside only one of them"
        );
        let msg = app.messages.current().unwrap_or_default().to_string();
        assert!(msg.contains('2'), "the count is the point: {msg}");

        execute(&mut app, &Command::FoldOpenType);
        assert!(app.fold.folded.is_empty());
    }

    #[test]
    fn zt_outside_any_block_explains_itself_rather_than_doing_nothing() {
        let mut app = app_with_json(JSON_LOG);
        app.fold.ranges.clear(); // as if the cursor sat in unstructured text
        execute(&mut app, &Command::FoldCloseType);
        assert_eq!(
            app.messages.current(),
            Some("Cursor is not inside a foldable block")
        );
    }

    #[test]
    fn zm_and_zr_close_and_open_everything() {
        let mut app = app_with_json(JSON_LOG);
        execute(&mut app, &Command::FoldCloseAll);
        assert_eq!(app.fold.folded.len(), app.fold.ranges.len());
        execute(&mut app, &Command::FoldOpenAll);
        assert!(app.fold.folded.is_empty());
    }

    /// Every key the `z` popup advertises dispatches the command it names.
    #[test]
    fn fold_hints_only_advertise_real_bindings() {
        let mut app = app_with_json(JSON_LOG);
        goto_line(&mut app, 5); // inside a block, so `t`/`T` are offered too
        let hints = prefix_hints(&app, 'z');
        assert!(
            hints.iter().any(|h| h.key == "t"),
            "inside a foldable block the type folds must be offered"
        );
        assert_hints_dispatch(&app, 'z', &hints);
    }

    /// Each hint's key must be bound after `prefix` in the view's keymap.
    fn assert_hints_dispatch(app: &App, prefix: char, hints: &[KeyHint]) {
        use crate::keymap::KeyBinding;
        for h in hints {
            let seq = [KeyBinding::char(prefix), KeyBinding::parse(&h.key).expect("key")];
            assert!(
                app.keymap.lookup_layered(crate::input::keymap_layer(app), &seq).is_some(),
                "{prefix}{} is advertised as {:?} but dispatches nothing",
                h.key,
                h.description
            );
        }
    }

    /// The type folds are meaningless with the cursor outside every block, so
    /// they are not advertised there.
    #[test]
    fn fold_hints_omit_the_type_folds_outside_a_block() {
        let mut app = app_with_json(JSON_LOG);
        app.fold.ranges.clear();
        let hints = prefix_hints(&app, 'z');
        assert!(!hints.iter().any(|h| h.key == "t" || h.key == "T"));
    }

    /// The which-key popup is a promise about what the next keypress does, so
    /// every key it advertises must be one the `g` sub-mode actually
    /// dispatches — in every view, since the table view has its own list.
    /// `j`/`k` follow the rows on screen once `:wrap` is on, and go back to
    /// logical lines when it is off.  Driven through `execute` so the wiring —
    /// wrap width from the renderer, geometry choice, scroll — is exercised.
    #[test]
    fn j_and_k_move_by_visual_row_when_wrapping_is_on() {
        let mut app = App::new(None, Config::load());
        app.viewport_width = 20; // gutter 5 + 1 git → 14 columns of text
        app.viewport_height = 20;
        app.config.editor.line_numbers = true;
        app.config.editor.git_gutter = true;
        app.config.editor.word_wrap = true;
        // One long paragraph over three visual rows, then a short line.
        app.buffer.rope = Rope::from_str(&format!("{}\nshort\n", "x".repeat(40)));
        app.selection = Selection::point(0);

        let width = crate::ui::text_width(&app);
        assert!(width > 0 && width < 40, "the paragraph must wrap");

        execute(&mut app, &Command::MoveDown);
        assert_eq!(app.selection.head, width, "one row down, same logical line");
        execute(&mut app, &Command::MoveDown);
        assert_eq!(app.selection.head, width * 2);
        execute(&mut app, &Command::MoveUp);
        assert_eq!(app.selection.head, width);

        // With wrapping off the same `j` skips the whole paragraph.
        app.config.editor.word_wrap = false;
        app.selection = Selection::point(0);
        execute(&mut app, &Command::MoveDown);
        assert_eq!(app.selection.head, 41, "start of \"short\"");
    }

    /// The point of visual motion is that the cursor goes where it looks like
    /// it will: one `j` must move it exactly one *screen* row, as the renderer
    /// places it.
    #[test]
    fn one_j_moves_the_cursor_exactly_one_screen_row() {
        let mut app = App::new(None, Config::load());
        app.viewport_width = 30;
        app.viewport_height = 20;
        app.config.editor.word_wrap = true;
        app.buffer.rope = Rope::from_str(&format!("{}\ntail\n", "abcde ".repeat(20)));
        app.selection = Selection::point(0);

        let area = ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: app.viewport_width as u16,
            height: app.viewport_height as u16,
        };
        let before = crate::ui::cursor_screen_pos(&app, area).expect("cursor on screen");
        execute(&mut app, &Command::MoveDown);
        let after = crate::ui::cursor_screen_pos(&app, area).expect("cursor on screen");
        assert_eq!(after.1, before.1 + 1, "one row down");
        assert_eq!(after.0, before.0, "same column");
    }

    // --- Text objects (`m`) ---------------------------------------------

    fn app_with_source(src: &str, name: &str) -> App {
        let mut app = App::new(None, Config::load());
        app.viewport_height = 40;
        app.viewport_width = 80;
        app.buffer.rope = Rope::from_str(src);
        app.highlighter = crate::highlight::Highlighter::new(Some(std::path::Path::new(name)));
        app
    }

    fn press(app: &mut App, keys: &str) {
        for c in keys.chars() {
            crate::input::handle_key(
                app,
                crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(c)),
            );
        }
    }

    fn selected(app: &App) -> String {
        app.buffer
            .rope
            .slice(app.selection.start()..app.selection.end() + 1)
            .to_string()
    }

    /// Same contract as the `g` hints: a key in the which-key popup must be a
    /// key the handler answers, or the popup is advertising nothing.
    #[test]
    fn match_hints_only_advertise_real_keys() {
        let app = app_with_source("x = f(a)\n", "t.py");
        for h in match_object_hints(&app) {
            let c = h.key.chars().next().expect("hint key is a char");
            assert!(
                crate::input::match_object(c).is_some(),
                "m i{} is advertised as {:?} but dispatches nothing",
                h.key,
                h.description
            );
        }
        // The first key's popup is answered by `handle_match` itself rather than
        // by a table, so the three keys it handles are pinned here.
        let prefix: Vec<String> = match_prefix_hints().into_iter().map(|h| h.key).collect();
        assert_eq!(prefix, vec!["i", "o", "m"]);
    }

    /// A buffer with no grammar has no function object, so `mif` must not be
    /// offered there — the hint would promise a selection that cannot happen.
    #[test]
    fn syntax_objects_are_only_offered_where_there_is_a_grammar() {
        let py = app_with_source("def f():\n    pass\n", "t.py");
        let txt = app_with_source("plain prose\n", "notes.txt");
        for key in ["f", "c", "a"] {
            assert!(match_object_hints(&py).iter().any(|h| h.key == key), "py {key}");
            assert!(!match_object_hints(&txt).iter().any(|h| h.key == key), "txt {key}");
        }
        assert!(match_object_hints(&txt).iter().any(|h| h.key == "w"));
    }

    #[test]
    fn miw_selects_the_word_and_leaves_the_editor_in_select_mode() {
        let mut app = app_with_source("let total = 3;\n", "t.rs");
        app.selection = Selection::point(6); // inside `total`
        press(&mut app, "miw");
        assert_eq!(selected(&app), "total");
        assert_eq!(app.mode, Mode::Select);
        assert!(app.popup.is_none(), "the which-key strip closes with the gesture");
    }

    /// The point of landing in Select mode: the operators work on the object.
    #[test]
    fn an_object_selection_is_what_the_next_operator_acts_on() {
        let mut app = app_with_source("f(\"keep\", \"drop\")\n", "t.py");
        app.selection = Selection::point(11); // inside the second string
        press(&mut app, "mo\"d");
        assert_eq!(app.buffer.rope.to_string(), "f(\"keep\", )\n");
    }

    #[test]
    fn mif_and_mof_select_the_body_and_the_whole_function() {
        let src = "class C:\n    def f(self, a):\n        return a\n";
        let mut app = app_with_source(src, "t.py");
        app.selection = Selection::point(src.find("return").unwrap());

        press(&mut app, "mif");
        assert_eq!(selected(&app), "return a");
        press(&mut app, "mof");
        assert_eq!(selected(&app), "def f(self, a):\n        return a");
        // And the class around it is a different object.
        press(&mut app, "moc");
        assert_eq!(selected(&app), src.trim_end());
    }

    #[test]
    fn mm_jumps_between_the_halves_of_the_enclosing_pair() {
        let mut app = app_with_source("f(a, b)\n", "t.rs");
        app.selection = Selection::point(3); // inside the call
        press(&mut app, "mm");
        assert_eq!(app.selection.head, 6, "to the closing paren");
        press(&mut app, "mm");
        assert_eq!(app.selection.head, 1, "and back to the opening one");
    }

    /// An object that isn't there says so, rather than moving the cursor
    /// somewhere arbitrary or doing nothing at all.
    #[test]
    fn a_missing_object_is_reported() {
        let mut app = app_with_source("no brackets here\n", "t.rs");
        app.selection = Selection::point(3);
        press(&mut app, "mim");
        assert_eq!(app.messages.current(), Some("No bracket pair here"));
        assert_eq!(app.selection, Selection::point(3), "the cursor stays put");

        let mut app = app_with_source("prose, no syntax\n", "notes.txt");
        press(&mut app, "mif");
        assert!(
            app.messages.current().unwrap_or_default().contains("no syntax tree"),
            "a buffer with no grammar says why: {:?}",
            app.messages.current()
        );
    }

    /// Abandoning the gesture halfway must leave the selection alone — `m` is
    /// reachable from Select mode, where an Esc that collapsed it would be a
    /// data-losing surprise.
    #[test]
    fn escaping_a_half_typed_gesture_keeps_the_selection() {
        let mut app = app_with_source("let total = 3;\n", "t.rs");
        app.mode = Mode::Select;
        app.selection = Selection::new(4, 8); // `total`, selected by hand
        press(&mut app, "mi");
        crate::input::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Esc),
        );
        assert_eq!(app.mode, Mode::Select);
        assert_eq!(app.selection, Selection::new(4, 8));
        assert!(app.popup.is_none());
    }

    #[test]
    fn goto_hints_only_advertise_real_bindings() {
        let mut app = App::new(None, Config::load());
        // Both views: the hints are view-aware, and so is the dispatch, so each
        // list has to be checked against the map that will actually answer it.
        let text_hints = prefix_hints(&app, 'g');
        assert_hints_dispatch(&app, 'g', &text_hints);
        app.table = Some(crate::exec::table::Session::new(
            crate::source::SourceId::of(std::path::Path::new("t.csv")),
            Box::new(
                crate::table::csv::CsvSource::from_reader(
                    "a,b\n1,2\n".as_bytes(),
                    b',',
                    &crate::config::TableConfig::default(),
                )
                .unwrap(),
            ),
        ));
        let table_hints = prefix_hints(&app, 'g');
        assert_hints_dispatch(&app, 'g', &table_hints);
        assert!(!text_hints.is_empty() && !table_hints.is_empty());
    }

    /// `gk` peeks the cell in a table, so it must be listed there — the hint
    /// list used to gate `k` on an active LSP, which a table never has.
    #[test]
    fn the_table_views_goto_hints_include_the_cell_peek() {
        let mut app = App::new(None, Config::load());
        app.table = Some(crate::exec::table::Session::new(
            crate::source::SourceId::of(std::path::Path::new("t.csv")),
            Box::new(
                crate::table::csv::CsvSource::from_reader(
                    "a,b\n1,2\n".as_bytes(),
                    b',',
                    &crate::config::TableConfig::default(),
                )
                .unwrap(),
            ),
        ));
        let hints = prefix_hints(&app, 'g');
        assert!(hints.iter().any(|h| h.key == "k" && h.description.contains("peek")));
        // A key whose text meaning is meaningless in a grid either carries the
        // grid's own meaning (`gs` sorts here, it does not pick a symbol) or is
        // left out entirely (`gw` labels word starts in text there aren't any of).
        assert!(hints.iter().any(|h| h.key == "s" && h.description.contains("sort")));
        assert!(!hints.iter().any(|h| h.key == "w"));
    }

    #[test]
    fn test_exec_clamping_behavior() {
        let config = Config::load();
        let mut app = App::new(None, config);

        app.buffer.rope = Rope::from_str("hello\nworld\n");
        let len = app.buffer.rope.len_chars();
        assert_eq!(len, 12);

        app.selection = Selection::point(20);
        text::clamp_selection(&mut app);
        assert_eq!(app.selection.head, 12);
        assert_eq!(app.selection.anchor, 12);

        app.selection = Selection::point(12);
        update_scroll(&mut app);
        assert_eq!(app.buffer.rope.char_to_line(12), 2);
    }

    /// `gc` anchors the comment markers to the shallowest indent in the region,
    /// so commenting a function body keeps the block indented (and round-trips).
    #[test]
    fn comment_region_is_indent_aware() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.buffer.path = Some(std::path::PathBuf::from("indent_test.py"));
        app.lsp_language = Some("python".to_string());
        let src = "def f():\n    a = 1\n\n    if a:\n        b = 2\n";
        app.buffer.rope = Rope::from_str(src);

        // Select the body (lines 1..=4), leaving the `def` line alone.
        let start = app.buffer.rope.line_to_char(1);
        let end = app.buffer.rope.line_to_char(5) - 1;
        app.selection = Selection::new(start, end);
        execute(&mut app, &Command::CommentRegion);

        assert_eq!(
            app.buffer.rope.to_string(),
            "def f():\n    # a = 1\n\n    # if a:\n    #     b = 2\n",
            "markers sit at the region's shallowest indent, relative indent preserved"
        );

        // Uncommenting restores the original exactly.
        execute(&mut app, &Command::CommentRegion);
        assert_eq!(app.buffer.rope.to_string(), src, "comment/uncomment round-trips");
    }

    /// `xd`, move, `p` moves the whole line below the cursor's line, without
    /// splitting the target line or dragging the next one onto it.
    #[test]
    fn cut_line_pastes_as_a_whole_line() {
        let mut app = app_with_source("a = 1\nif x:\n    b = 2\nc = 3\n", "t.py");
        app.selection = Selection::point(app.buffer.rope.line_to_char(2) + 6);

        press(&mut app, "xdggllp");

        assert_eq!(app.buffer.rope.to_string(), "a = 1\n    b = 2\nif x:\nc = 3\n");
        assert_eq!(app.selection.head, app.buffer.rope.line_to_char(1) + 4, "cursor on the pasted text");

        press(&mut app, "Gp");
        assert_eq!(app.buffer.rope.to_string(), "a = 1\n    b = 2\nif x:\nc = 3\n    b = 2\n");
    }

    /// `p` on a last line with no trailing newline still pastes below it.
    #[test]
    fn cut_line_pastes_below_an_unterminated_last_line() {
        let mut app = app_with_source("one\ntwo", "t.txt");

        press(&mut app, "xdp");

        assert_eq!(app.buffer.rope.to_string(), "two\none");
        assert_eq!(app.selection.head, 4);
    }

    /// `I` on an indented line inserts before the code, not the indentation.
    #[test]
    fn insert_at_line_start_skips_indentation() {
        let mut app = app_with_source("def f():\n    return 1\n", "t.py");
        app.selection = Selection::point(app.buffer.rope.line_to_char(1) + 10);

        press(&mut app, "I");

        assert_eq!(app.mode, Mode::Insert);
        assert_eq!(app.selection.head, app.buffer.rope.line_to_char(1) + 4);
    }

    /// A bracketed paste is inserted verbatim — no auto-indent on the embedded
    /// newlines, which is what used to staircase a pasted block to the right.
    #[test]
    fn bracketed_paste_inserts_verbatim() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.buffer.path = Some(std::path::PathBuf::from("paste_test.py"));
        app.buffer.rope = Rope::from_str("def f():\n    ");
        app.selection = Selection::point(app.buffer.rope.len_chars());
        app.mode = Mode::Insert;

        crate::input::handle_paste(&mut app, "if a:\r\n    b = 2\r\n");
        assert_eq!(
            app.buffer.rope.to_string(),
            "def f():\n    if a:\n    b = 2\n",
            "pasted lines keep their own indentation and gain none"
        );
        assert_eq!(app.selection.head, app.buffer.rope.len_chars());

        // Outside Insert, a paste replaces the selection (like `P`).
        app.mode = Mode::Normal;
        app.buffer.rope = Rope::from_str("abcd");
        app.selection = Selection::new(1, 2);
        crate::input::handle_paste(&mut app, "XY");
        assert_eq!(app.buffer.rope.to_string(), "aXYd");
    }

    fn unique_tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sv-test-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_new_file_creates_and_opens() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("newfile");
        let target = dir.join("scratch_test.txt");
        let _ = std::fs::remove_file(&target);
        // Anchor the "current directory" by giving the buffer a path in `dir`.
        app.buffer.path = Some(dir.join("anchor.txt"));

        create_new_file(&mut app, "scratch_test.txt");

        assert!(target.exists(), "new-file should create the file on disk");
        assert_eq!(
            app.buffer.path.as_deref().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("scratch_test.txt")),
            "editor should switch to the new file's buffer"
        );
        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn test_new_notebook_creates_valid_ipynb() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("newnb");
        let target = dir.join("analysis.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));

        // Name given without extension — `.ipynb` should be appended.
        create_new_notebook(&mut app, "analysis");

        assert!(target.exists(), "new-notebook should create the .ipynb on disk");
        assert!(app.notebook.is_some(), "editor should open the notebook view");
        // The file must round-trip back through the notebook parser.
        let reparsed = crate::notebook::Notebook::from_path(&target);
        assert!(reparsed.is_ok(), "created notebook must be valid nbformat");
        let _ = std::fs::remove_file(&target);
    }

    /// A notebook cell's `app.buffer.path` is a virtual location
    /// (`{notebook}__cellN.py`) inside the notebook's own directory — it does
    /// not exist on disk. The shell-formatter path used to `Buffer::save` to
    /// that path unconditionally, littering the notebook's directory with a
    /// real leftover file on every `:fmt`. It must format through a scratch
    /// file instead and leave the notebook's directory untouched.
    #[test]
    fn shell_formatter_does_not_leave_stray_file_in_notebook_dir() {
        let mut config = Config::load();
        config.formatters.insert(
            "python".to_string(),
            crate::config::FormatterConfig {
                command: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "tr 'a-z' 'A-Z' < \"$0\" > \"$0.up\" && mv \"$0.up\" \"$0\"".to_string(),
                ],
            },
        );
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("fmt-notebook");
        let nb_path = dir.join("analysis.ipynb");
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "analysis");
        assert!(app.notebook.is_some(), "setup: notebook should be open");

        app.buffer.rope = Rope::from_str("hello world");

        let handled = run_shell_formatter(&mut app);
        assert!(handled, "a configured formatter must be attempted");
        assert_eq!(
            app.buffer.rope.to_string(),
            "HELLO WORLD",
            "formatted content should be reloaded into the buffer"
        );

        let stray_entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .filter(|n| n != nb_path.file_name().unwrap() && n != "anchor.txt")
            .collect();
        assert!(
            stray_entries.is_empty(),
            "formatting a notebook cell must not leave files behind in its directory, found: {stray_entries:?}"
        );

        let _ = std::fs::remove_file(&nb_path);
    }

    #[test]
    fn test_delete_selection_clamping() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.buffer.rope = Rope::from_str("abc");
        app.selection = Selection::new(0, 2);
        text::delete_selection(&mut app);
        assert_eq!(app.buffer.rope.len_chars(), 0);
        assert_eq!(app.selection.head, 0);
    }

    #[test]
    fn buffer_switch_preserves_unsaved_edits() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("stash");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "alpha\n").unwrap();
        std::fs::write(&b, "beta\n").unwrap();

        lsp::open_file_at(&mut app, &a, 0, 0);
        // Make an unsaved edit to a.txt.
        app.buffer.insert_raw(0, "EDIT ");
        assert!(app.buffer.modified);

        // Switch to b.txt and back — the edit must survive in memory.
        lsp::open_file_at(&mut app, &b, 0, 0);
        assert_eq!(app.buffer.rope.to_string(), "beta\n");
        lsp::open_file_at(&mut app, &a, 0, 0);
        assert_eq!(app.buffer.rope.to_string(), "EDIT alpha\n");
        assert!(app.buffer.modified, "modified flag must survive the round trip");

        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&b);
    }

    /// Going back to a buffer must land where you left it — otherwise moving
    /// between two files means scrolling back to your place every single time.
    #[test]
    fn buffer_switch_restores_the_cursor_position() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("cursorpos");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "l0\nl1\nl2\nl3\nl4\n").unwrap();
        std::fs::write(&b, "other\n").unwrap();

        open_path(&mut app, &a);
        // Park the cursor on line 4, column 1.
        let head = app.buffer.rope.line_to_char(3) + 1;
        app.selection = Selection::point(head);

        open_path(&mut app, &b);
        assert_eq!(app.selection.head, 0, "a fresh buffer opens at its start");

        open_path(&mut app, &a);
        assert_eq!(
            app.selection.head, head,
            "returning to a buffer must restore the cursor, not reset to line 1"
        );

        // And the same for a special buffer, which is not stashed at all.
        switch_to_special_buffer(&mut app, crate::app::SCRATCH_BUFFER);
        let scratch_head = app.buffer.rope.line_to_char(1);
        app.selection = Selection::point(scratch_head);
        open_path(&mut app, &b);
        switch_to_special_buffer(&mut app, crate::app::SCRATCH_BUFFER);
        assert_eq!(app.selection.head, scratch_head);

        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&b);
    }

    /// Bare `:attach` (which is all the command palette can ever invoke) must
    /// ask for the path it needs, the way `:new-file` does — not answer a
    /// question nobody asked and look like it did nothing.
    #[test]
    fn bare_attach_asks_for_a_path() {
        let config = Config::load();
        let mut app = App::new(None, config);

        execute(&mut app, &Command::parse("attach").expect("attach parses"));
        assert_eq!(
            app.mode,
            Mode::Prompt { kind: crate::mode::PromptKind::Attach },
            "the palette's bare `attach` must open the path prompt"
        );

        // An argument given on the `:` line still runs directly.
        app.mode = Mode::Normal;
        execute(&mut app, &Command::Attach("/nonexistent/nope.duckdb".into()));
        assert_eq!(app.mode, Mode::Normal);
        assert!(app.messages.current().unwrap_or("").contains("No such database file"));
    }

    #[test]
    fn quit_blocks_on_stashed_unsaved_buffer() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("quitsweep");
        let a = dir.join("dirty.txt");
        let b = dir.join("clean.txt");
        std::fs::write(&a, "x\n").unwrap();
        std::fs::write(&b, "y\n").unwrap();

        lsp::open_file_at(&mut app, &a, 0, 0);
        app.buffer.insert_raw(0, "unsaved ");
        // Stash the dirty buffer by switching away.
        lsp::open_file_at(&mut app, &b, 0, 0);
        assert!(!app.buffer.modified, "active buffer is clean");

        // :q must refuse — the *stashed* buffer has unsaved changes.
        execute(&mut app, &Command::Quit);
        assert!(!app.should_quit, "quit must be blocked by stashed dirty buffer");
        assert!(
            app.messages.current().unwrap_or("").contains("dirty.txt"),
            "message should name the dirty buffer: {:?}",
            app.messages.current()
        );

        // :q! still force-quits.
        execute(&mut app, &Command::ForceQuit);
        assert!(app.should_quit);

        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&b);
    }

    #[test]
    fn save_refuses_external_modification_unless_forced() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("mtime");
        let f = dir.join("conflict.txt");
        std::fs::write(&f, "original\n").unwrap();

        lsp::open_file_at(&mut app, &f, 0, 0);
        app.buffer.insert_raw(0, "mine ");

        // Simulate an external edit (ensure a different mtime).
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&f, "theirs\n").unwrap();
        let bumped = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        let _ = std::fs::File::open(&f).and_then(|h| h.set_modified(bumped));

        execute(&mut app, &Command::Write);
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "theirs\n",
            ":w must not clobber an externally-modified file"
        );
        assert!(app.messages.current().unwrap_or("").contains("changed on disk"));

        execute(&mut app, &Command::WriteForce);
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "mine original\n",
            ":w! must overwrite"
        );

        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn notebook_stash_round_trip_preserves_cell_edits() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("nbstash");
        let nb_path = dir.join("roundtrip.ipynb");
        let txt = dir.join("side.txt");
        let _ = std::fs::remove_file(&nb_path);
        std::fs::write(&txt, "side\n").unwrap();
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "roundtrip");
        assert!(app.notebook.is_some());

        // Type into the focused cell (buffer mirrors the cell).
        app.buffer.insert_raw(0, "x = 42");
        // Leave for a plain file (stashes the notebook), then come back.
        lsp::open_file_at(&mut app, &txt, 0, 0);
        assert!(app.notebook.is_none());
        open_as_notebook(&mut app, &nb_path);

        let (nb, _) = app.notebook.as_ref().unwrap();
        assert_eq!(nb.cells[0].source.to_string(), "x = 42");
        assert!(nb.modified, "unsaved notebook edit must survive the round trip");
        // …and the unsaved notebook must block :q from anywhere.
        lsp::open_file_at(&mut app, &txt, 0, 0);
        execute(&mut app, &Command::Quit);
        assert!(!app.should_quit);

        let _ = std::fs::remove_file(&nb_path);
        let _ = std::fs::remove_file(&txt);
    }

    #[test]
    fn force_closed_buffer_is_not_resurrected_into_stash() {
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("bdstash");
        let a = dir.join("doomed.txt");
        std::fs::write(&a, "x\n").unwrap();

        lsp::open_file_at(&mut app, &a, 0, 0);
        app.buffer.insert_raw(0, "unsaved ");
        execute(&mut app, &Command::BufferForceClose);

        // The closed buffer must be gone from every stash; quit is clean.
        assert!(
            app.stashes.files().next().is_none(),
            "closed buffer must not linger in stash"
        );
        execute(&mut app, &Command::Quit);
        assert!(app.should_quit, "no unsaved buffers should remain after :bd!");

        let _ = std::fs::remove_file(&a);
    }

    /// End-to-end async execution: `:run-all` queues both cells, the kernel
    /// boots in the background, and `process_kernel_events` (the run-loop
    /// pump) runs them in order with a shared namespace, logging progress.
    #[test]
    fn async_kernel_executes_queued_cells_in_order() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            eprintln!("python3 not available — skipping kernel integration test");
            return;
        }
        let config = Config::load();
        let mut app = App::new(None, config);

        let dir = unique_tmp_dir("kernelq");
        let target = dir.join("queue.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "queue");

        if let Some((ref mut nb, _)) = app.notebook {
            nb.cells[0].source = Rope::from_str("x = 1\nprint('first', x)");
            let mut second = nb.cells[0].clone();
            second.id = crate::notebook::new_cell_id();
            second.source = Rope::from_str("print('second', x + 1)");
            nb.cells.push(second);
        }
        notebook::load_focused_cell(&mut app);

        execute(&mut app, &Command::NotebookExecuteAllCells);
        // The kernel boots asynchronously — nothing has finished yet, but the
        // work must be queued (or already started) without blocking.
        {
            let (_, state) = app.notebook.as_ref().unwrap();
            assert!(
                state.executing_cell.is_some() || !state.exec_queue.is_empty(),
                "run-all must queue the code cells"
            );
        }

        // Drive the run-loop pump until both cells complete (or time out).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            notebook::process_kernel_events(&mut app);
            let (nb, state) = app.notebook.as_ref().unwrap();
            let kernel_dead = notebook::notebook_session(&app)
                .is_some_and(|c| *c.status() == crate::compute::KernelStatus::Dead);
            assert!(!kernel_dead, "kernel died during the test");
            let done = state.exec_queue.is_empty()
                && state.executing_cell.is_none()
                && nb.cells.iter().all(|c| c.execution_count.is_some());
            if done {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "kernel execution timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let stream_text = |cell: &crate::notebook::Cell| -> String {
            cell.outputs.iter().filter_map(|o| match o {
                crate::notebook::Output::Stream { text, .. } => Some(text.as_str()),
                _ => None,
            }).collect()
        };
        let (nb, _) = app.notebook.as_ref().unwrap();
        // Ran in order with a shared namespace: cell 1 saw cell 0's `x`.
        assert_eq!(nb.cells[0].execution_count, Some(1));
        assert_eq!(nb.cells[1].execution_count, Some(2));
        assert!(stream_text(&nb.cells[0]).contains("first 1"));
        assert!(stream_text(&nb.cells[1]).contains("second 2"));
        // The message log recorded the kernel lifecycle and cell completions.
        assert!(app.messages.log.iter().any(|m| m.starts_with("Kernel ready")));
        assert!(app.messages.log.iter().any(|m| m.contains("Cell [1] finished")));
        assert!(app.messages.log.iter().any(|m| m.contains("Cell [2] finished")));

        let _ = std::fs::remove_file(&target);
    }

    /// The kernel bridge, end to end against a real interpreter: `gv` lists
    /// what the user's own code built, and `:view` reaches into that namespace
    /// by name.
    ///
    /// This is the path that replaces database credentials in the editor — you
    /// connect in a cell and look at what comes back — so it is worth exercising
    /// against a live kernel rather than a mocked protocol.
    #[test]
    fn the_kernel_bridge_lists_the_namespace_and_fetches_by_name() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            eprintln!("python3 not available — skipping kernel bridge test");
            return;
        }
        let mut app = App::new(None, Config::load());
        let dir = unique_tmp_dir("kernelvars");
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "vars");
        if let Some((ref mut nb, _)) = app.notebook {
            nb.cells[0].source = Rope::from_str("rows = [1, 2, 3]\nname = 'oslo'");
        }
        notebook::load_focused_cell(&mut app);
        execute(&mut app, &Command::NotebookExecuteCell);

        let pump = |app: &mut App, until: &dyn Fn(&App) -> bool, what: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !until(app) {
                notebook::process_kernel_events(app);
                assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        pump(
            &mut app,
            &|app| app.notebook.as_ref().is_some_and(|(nb, _)| nb.cells[0].execution_count.is_some()),
            "the cell to run",
        );

        // `gv` — the namespace, as a picker.
        execute(&mut app, &Command::KernelVariables);
        pump(&mut app, &|app| app.popup.is_some(), "the variable list");
        let labels: Vec<String> = match app.popup.as_ref().map(|p| &p.content) {
            Some(crate::popup::PopupContent::List(state)) => {
                state.items.iter().map(|i| i.label.clone()).collect()
            }
            _ => panic!("expected a list popup"),
        };
        assert!(labels.contains(&"rows".to_string()), "{labels:?}");
        assert!(labels.contains(&"name".to_string()), "{labels:?}");
        // Imports and functions are not data, and would bury what is.
        assert!(!labels.iter().any(|l| l == "json"), "{labels:?}");

        // `:view` on something with no table says so — the request reached the
        // namespace and looked the name up, which is the part under test (a
        // real dataframe needs polars/pandas, which the test can't assume).
        app.popup = None;
        app.messages.log.clear();
        execute(&mut app, &Command::ViewVariable("rows".into()));
        pump(
            &mut app,
            &|app| app.messages.log.iter().any(|m| m.contains("no table to export")),
            "the export refusal",
        );

        // ...and a name that is not bound is reported rather than silently
        // producing an empty grid.
        app.messages.log.clear();
        execute(&mut app, &Command::ViewVariable("nope".into()));
        pump(
            &mut app,
            &|app| app.messages.log.iter().any(|m| m.contains("no variable called")),
            "the missing-name error",
        );
        assert!(app.table.is_none(), "nothing opened");
    }

    /// Two notebooks in one project get **two kernels**: a variable defined in
    /// one must not be visible to the other.  Sharing a namespace would be wrong
    /// in the quiet way — no error, just numbers from the wrong data.
    #[test]
    fn two_notebooks_do_not_share_a_namespace() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            eprintln!("python3 not available — skipping kernel isolation test");
            return;
        }
        let config = Config::load();
        let mut app = App::new(None, config);
        let dir = unique_tmp_dir("kernelsep");
        app.buffer.path = Some(dir.join("anchor.txt"));

        // Run a cell in one notebook, then the same variable in another — both
        // in the same directory, so they resolve the same interpreter.
        let run = |app: &mut App, name: &str, code: &str| -> String {
            let target = dir.join(format!("{name}.ipynb"));
            let _ = std::fs::remove_file(&target);
            create_new_notebook(app, name);
            if let Some((ref mut nb, _)) = app.notebook {
                nb.cells[0].source = Rope::from_str(code);
            }
            notebook::load_focused_cell(app);
            execute(app, &Command::NotebookExecuteCell);

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while app.notebook.as_ref().is_some_and(|(nb, s)| {
                !s.exec_queue.is_empty() || s.executing_cell.is_some() || nb.cells[0].execution_count.is_none()
            }) {
                notebook::process_kernel_events(app);
                assert!(std::time::Instant::now() < deadline, "kernel timed out on {name}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let (nb, _) = app.notebook.as_ref().unwrap();
            nb.cells[0].outputs.iter().map(|o| match o {
                crate::notebook::Output::Stream { text, .. } => text.clone(),
                crate::notebook::Output::Error { traceback, .. } => traceback.join("\n"),
                _ => String::new(),
            }).collect::<String>()
        };

        let first = run(&mut app, "sep_one", "shared_value = 41\nprint('set', shared_value)");
        assert!(first.contains("set 41"), "first notebook should run: {first}");

        let second = run(&mut app, "sep_two", "print(shared_value + 1)");
        assert!(
            second.contains("NameError"),
            "the second notebook must not see the first's variables, got: {second}",
        );

        // Both kernels are alive: opening the second must not have killed the
        // first, which would silently discard everything it had loaded.
        let key_one = crate::source::SourceId::of(&dir.join("sep_one.ipynb"));
        let key_two = crate::source::SourceId::of(&dir.join("sep_two.ipynb"));
        assert!(app.compute.get(&key_one).is_some(), "the first kernel must survive");
        assert!(app.compute.get(&key_two).is_some());
        // And the active session follows the notebook in focus, which is what a
        // view with no kernel of its own attaches to.
        assert_eq!(app.compute.active_key(), Some(&key_two));

        let _ = std::fs::remove_file(dir.join("sep_one.ipynb"));
        let _ = std::fs::remove_file(dir.join("sep_two.ipynb"));
    }

    /// End-to-end: a cell that raises produces an error whose traceback frame
    /// resolves to the exact cell + line, `:goto-error` jumps there, and the
    /// runner's linecache registration surfaces the offending source line.
    #[test]
    fn kernel_error_frame_resolves_and_goto_error_jumps() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            eprintln!("python3 not available — skipping kernel error-nav test");
            return;
        }
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 20;
        app.viewport_width = 80;

        let dir = unique_tmp_dir("errnav");
        let target = dir.join("err.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "err");

        // The IndexError is raised on line 3 (0-based line 2) of the cell.
        if let Some((ref mut nb, _)) = app.notebook {
            nb.cells[0].source =
                Rope::from_str("data = [1, 2, 3]\nmid = len(data) // 2\nprint(data[99])");
        }
        notebook::load_focused_cell(&mut app);

        execute(&mut app, &Command::NotebookExecuteCell);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            notebook::process_kernel_events(&mut app);
            let (nb, state) = app.notebook.as_ref().unwrap();
            assert!(
                notebook::notebook_session(&app).map(|c| *c.status() != crate::compute::KernelStatus::Dead).unwrap_or(true),
                "kernel died during the test",
            );
            if state.exec_queue.is_empty()
                && state.executing_cell.is_none()
                && nb.cells[0].execution_count.is_some()
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "kernel error test timed out");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // The error output carries a navigable frame → cell 0, line 2.
        {
            let (nb, _) = app.notebook.as_ref().unwrap();
            let frames = nb.cells[0].outputs.iter().find_map(|o| match o {
                crate::notebook::Output::Error { frames, traceback, .. } => {
                    // linecache made the offending source line show inline.
                    assert!(
                        traceback.iter().any(|l| l.contains("data[99]")),
                        "traceback should include the offending source line",
                    );
                    // The ugly compile id was relabelled to a friendly cell number.
                    assert!(traceback.iter().any(|l| l.contains("Cell [1]")));
                    Some(frames.clone())
                }
                _ => None,
            }).expect("cell must have an error output");
            let inner = frames.last().expect("a navigable frame");
            assert_eq!(notebook::resolve_error_frame(nb, inner), Some((0, 2)));
        }

        // Move the cursor off the culprit line, then `:goto-error` returns to it.
        app.selection = Selection::point(0);
        execute(&mut app, &Command::NotebookGotoError);
        let line = {
            let rope = &app.buffer.rope;
            rope.char_to_line(app.selection.head)
        };
        assert_eq!(line, 2, ":goto-error must land on the raising line");

        let _ = std::fs::remove_file(&target);
    }

    /// `j`/`k` traverse a cell's output block (so long errors scroll into
    /// view) and cross cleanly into neighbouring cells, and the row-granular
    /// scroll keeps the browsed row on screen.
    #[test]
    fn notebook_output_block_navigation() {
        use crate::notebook::Output;
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 12;
        app.viewport_width = 80;

        let dir = unique_tmp_dir("outnav");
        let target = dir.join("outnav.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "outnav");

        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a\nb");
            // Error output: 1 headline row + 3 traceback rows = 4 output rows.
            nb.cells[0].outputs = vec![Output::Error {
                frames: vec![],
                ename: "ValueError".into(),
                evalue: "boom".into(),
                traceback: vec!["tb1".into(), "tb2".into(), "tb3".into()],
            }];
            let mut second = nb.cells[0].clone();
            second.id = crate::notebook::new_cell_id();
            second.source = Rope::from_str("c\nd");
            second.outputs = vec![];
            nb.cells.push(second);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);

        // Cursor on the last source line, then `j` descends into the outputs.
        app.selection = Selection::point(2); // the 'b'
        for expected in 0..4 {
            execute(&mut app, &Command::MoveDown);
            assert_eq!(
                app.notebook.as_ref().unwrap().1.output_row,
                Some(expected),
                "j should step through output row {expected}"
            );
            assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        }
        // One more `j` crosses into cell 1's source (output browsing ends).
        execute(&mut app, &Command::MoveDown);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 1);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, None);

        // `k` climbs back into cell 0's output block at its last row…
        execute(&mut app, &Command::MoveUp);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(3));
        // …then up through the outputs and back onto the source.
        for expected in [2usize, 1, 0] {
            execute(&mut app, &Command::MoveUp);
            assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(expected));
        }
        execute(&mut app, &Command::MoveUp);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, None,
            "k off the top of the output block returns to the source");

        // A horizontal motion is swallowed while browsing output — the output
        // is read-only and doesn't scroll sideways, so h/l/w/0/$ keep the
        // cursor in the block instead of snapping back to the (hidden) source.
        app.selection = Selection::point(2);
        execute(&mut app, &Command::MoveDown); // into output_row 0
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(0));
        let sel_before = app.selection;
        execute(&mut app, &Command::MoveLineStart);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(0),
            "a horizontal motion stays in the output block");
        execute(&mut app, &Command::MoveRight);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(0));
        assert_eq!(app.selection, sel_before, "the source cursor must not move");
        // A genuinely different command still snaps back to the source.
        execute(&mut app, &Command::SelectLine);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, None,
            "a non-motion command resets output browsing");

        let _ = std::fs::remove_file(&target);
    }

    /// Character/word/line motions over output text move a real column
    /// within the row — `w`/`$`/`0`/`h`/`l` address the output row's own
    /// content exactly like the plain buffer addresses a source line,
    /// rather than being pure no-ops.
    #[test]
    fn output_text_supports_char_and_word_motion() {
        use crate::notebook::Output;
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 12;
        app.viewport_width = 80;

        let dir = unique_tmp_dir("outmotion");
        let target = dir.join("outmotion.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "outmotion");

        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a");
            nb.cells[0].outputs = vec![Output::Stream {
                name: "stdout".into(),
                text: "hello world\n".into(),
            }];
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);

        app.selection = Selection::point(0);
        execute(&mut app, &Command::MoveDown); // into output row 0
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(0));
        assert_eq!(app.notebook.as_ref().unwrap().1.output_col, 0);

        execute(&mut app, &Command::MoveWordForward);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_col, 6, "w lands on 'world'");

        execute(&mut app, &Command::MoveLineEnd);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_col, 10, "$ lands on the last char");

        execute(&mut app, &Command::MoveLineStart);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_col, 0);

        execute(&mut app, &Command::MoveRight);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_col, 1);
        execute(&mut app, &Command::MoveLeft);
        assert_eq!(app.notebook.as_ref().unwrap().1.output_col, 0);

        // Still anchored in the output block throughout — none of this
        // touched the (hidden) source cursor's cell.
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, Some(0));
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);

        let _ = std::fs::remove_file(&target);
    }

    /// Selecting inside output text (Select mode entered while browsing
    /// output) and yanking copies exactly the selected span to the
    /// clipboard, distinct from the buffer's own yank path, and leaves the
    /// cursor exactly where it was in the output block.
    #[test]
    fn output_text_selection_yanks_to_clipboard() {
        use crate::notebook::Output;
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 12;
        app.viewport_width = 80;

        let dir = unique_tmp_dir("outyank");
        let target = dir.join("outyank.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "outyank");

        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a");
            nb.cells[0].outputs = vec![Output::Stream {
                name: "stdout".into(),
                text: "hello world\n".into(),
            }];
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);

        app.selection = Selection::point(0);
        execute(&mut app, &Command::MoveDown); // into output row 0, col 0
        execute(&mut app, &Command::EnterSelect);
        assert_eq!(app.mode, Mode::Select);
        execute(&mut app, &Command::MoveWordEnd); // extend to the end of "hello"
        execute(&mut app, &Command::YankSelection);

        assert_eq!(app.clipboard, "hello");
        assert_eq!(app.mode, Mode::Normal, "yank returns to Normal mode");
        assert_eq!(
            app.notebook.as_ref().unwrap().1.output_row, Some(0),
            "yanking output text stays in the output block"
        );
        assert!(app.notebook.as_ref().unwrap().1.output_anchor.is_none(),
            "yank collapses the selection");

        let _ = std::fs::remove_file(&target);
    }

    /// `gw` labels must cover what is *on screen*.  In a cell taller than the
    /// viewport the top of the cell is scrolled off, and labelling from line 0
    /// put every label above the viewport — the user saw no labels at all.
    #[test]
    fn jump_labels_follow_the_visible_slice_of_a_scrolled_cell() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 10;
        app.viewport_width = 80;
        app.config.editor.scroll_off = 2;

        let dir = unique_tmp_dir("nbjump");
        let target = dir.join("nbjump.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "nbjump");

        // One cell far taller than the viewport, one labellable word per line.
        let src: String = (0..60).map(|i| format!("word{i}")).collect::<Vec<_>>().join("\n");
        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str(&src);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);

        // Scroll deep into the cell.
        app.selection = Selection::point(app.buffer.rope.line_to_char(50));
        update_scroll(&mut app);
        assert!(app.notebook.as_ref().unwrap().1.scroll_offset > 0, "cell must be scrolled");

        execute(&mut app, &Command::EnterJumpMode);
        assert!(!app.jump.labels.is_empty(), "a scrolled cell must still get labels");

        // Every label lies inside the on-screen slice, and never more labels
        // than the viewport has rows.
        let (first, count) = scroll::notebook_visible_source_lines(&app).unwrap();
        assert!(count > 0);
        for (pos, _) in &app.jump.labels {
            let line = app.buffer.rope.char_to_line(*pos);
            assert!(
                (first..first + count).contains(&line),
                "label on line {line} is outside the visible range {first}..{}",
                first + count
            );
        }
        // The cursor's own line is one of them (it is on screen by definition).
        assert!(app.jump.labels.iter().any(|(p, _)| app.buffer.rope.char_to_line(*p) == 50));

        let _ = std::fs::remove_file(&target);
    }

    /// Long output is capped by `max_output_lines`, but expanding a cell makes
    /// every line a real, navigable row so `j` can scroll through the lot.
    #[test]
    fn expanded_output_exposes_every_row_to_navigation() {
        use crate::notebook::Output;
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 12;
        app.viewport_width = 80;
        let cap = app.config.notebook.max_output_lines;

        let dir = unique_tmp_dir("nbexpand");
        let target = dir.join("nbexpand.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "nbexpand");

        let total = cap * 3;
        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a");
            nb.cells[0].outputs = vec![Output::Stream {
                name: "stdout".into(),
                text: (0..total).map(|i| format!("out{i}\n")).collect(),
            }];
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);

        // Collapsed: the cap plus one "… N more lines" indicator row.
        assert_eq!(notebook::nb_output_rows(&app, 0), cap + 1);

        execute(&mut app, &Command::NotebookToggleOutputExpand);
        assert!(app.notebook.as_ref().unwrap().1.is_output_expanded(0));
        assert_eq!(notebook::nb_output_rows(&app, 0), total, "expanding reveals every line");

        // `j` walks from the source through all of them.
        app.selection = Selection::point(0);
        for expected in 0..total {
            execute(&mut app, &Command::MoveDown);
            assert_eq!(
                app.notebook.as_ref().unwrap().1.output_row,
                Some(expected),
                "j should reach output row {expected} of an expanded block"
            );
        }

        // Collapsing again returns the cursor to the source (its row is gone).
        execute(&mut app, &Command::NotebookToggleOutputExpand);
        assert!(!app.notebook.as_ref().unwrap().1.is_output_expanded(0));
        assert_eq!(app.notebook.as_ref().unwrap().1.output_row, None);

        let _ = std::fs::remove_file(&target);
    }

    /// Paging in a notebook is a run of vertical steps, so it flows across
    /// cells and through output blocks instead of stalling at the cell edges.
    #[test]
    fn page_down_crosses_notebook_cells() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 12; // half page = 6 steps
        app.viewport_width = 80;

        let dir = unique_tmp_dir("nbpage");
        let target = dir.join("nbpage.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "nbpage");

        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a\nb\nc");
            let mut second = nb.cells[0].clone();
            second.id = crate::notebook::new_cell_id();
            second.source = Rope::from_str("d\ne\nf");
            nb.cells.push(second);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);

        app.selection = Selection::point(0);
        execute(&mut app, &Command::PageDown);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 1,
            "a page down must carry past the end of the first cell");

        execute(&mut app, &Command::PageUp);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0,
            "a page up must carry back into the previous cell");

        let _ = std::fs::remove_file(&target);
    }

    /// Paging in Select mode extends the selection to the landing line — it is
    /// `j`/`k` by the page, so it must not collapse the selection.
    #[test]
    fn page_scroll_extends_selection_in_select_mode() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 8; // half page = 4 steps
        app.viewport_width = 80;
        app.buffer.rope = Rope::from_str("l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\n");

        app.selection = Selection::point(0);
        app.mode = Mode::Select;
        execute(&mut app, &Command::PageDown);
        assert_eq!(app.selection.anchor, 0, "the anchor must stay put");
        assert_eq!(app.buffer.rope.char_to_line(app.selection.head), 4);

        execute(&mut app, &Command::PageUp);
        assert_eq!(app.selection.anchor, 0);
        assert_eq!(app.buffer.rope.char_to_line(app.selection.head), 0);

        // In Normal mode a page is still a plain cursor move (selection collapses).
        app.mode = Mode::Normal;
        app.selection = Selection::point(0);
        execute(&mut app, &Command::PageDown);
        assert_eq!(app.selection.anchor, app.selection.head,
            "a page in Normal mode leaves no selection behind");
    }

    /// Saving a notebook clears the focused cell's buffer-modified flag too —
    /// otherwise the next keystroke propagates it back onto the notebook and
    /// the status line shows `[+]` on a file that is clean on disk.
    #[test]
    fn notebook_save_clears_the_modified_indicator() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 24;
        app.viewport_width = 80;

        let dir = unique_tmp_dir("nbsave");
        let target = dir.join("nbsave.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "nbsave");

        app.buffer.insert_raw(0, "x = 1");
        assert!(app.buffer.modified);

        execute(&mut app, &Command::Write);
        assert!(!app.notebook.as_ref().unwrap().0.modified, "notebook is clean after :w");
        assert!(!app.buffer.modified, "the focused cell's buffer is clean after :w");

        // Every keystroke flushes the buffer back into the cell (input.rs does
        // this via `sync_buffer_to_notebook`); that must not resurrect the flag.
        execute(&mut app, &Command::MoveRight);
        notebook::save_focused_cell(&mut app);
        assert!(!app.notebook.as_ref().unwrap().0.modified,
            "moving the cursor must not mark a saved notebook modified");

        let _ = std::fs::remove_file(&target);
    }

    /// The notebook scroll anchor is row-granular: paging down a tall cell
    /// advances `scroll_offset` one row at a time rather than jumping cells.
    #[test]
    fn notebook_scroll_is_row_granular() {
        let config = Config::load();
        let mut app = App::new(None, config);
        app.viewport_height = 8;
        app.viewport_width = 80;
        app.config.editor.scroll_off = 2;

        let dir = unique_tmp_dir("rowscroll");
        let target = dir.join("rowscroll.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "rowscroll");

        // One tall cell: 30 source lines, taller than the 8-row viewport.
        let src: String = (0..30).map(|i| format!("line{i}")).collect::<Vec<_>>().join("\n");
        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str(&src);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);
        update_scroll(&mut app);
        assert_eq!(app.notebook.as_ref().unwrap().1.scroll_offset, 0);

        // Walk the cursor down; scroll_offset must climb gradually (never in a
        // single whole-cell jump) and stay bounded by the cursor position.
        let mut last = 0usize;
        for _ in 0..25 {
            execute(&mut app, &Command::MoveDown);
            let off = app.notebook.as_ref().unwrap().1.scroll_offset;
            assert!(off >= last, "scroll must not jump backwards while moving down");
            assert!(off <= last + 1, "scroll must advance one row at a time (was {last}, now {off})");
            last = off;
        }
        assert!(last > 0, "scrolling a tall cell must move the anchor");

        let _ = std::fs::remove_file(&target);
    }

    /// A notebook on disk with two cells, `a\nb` and `c\nd`, the first focused.
    fn two_cell_notebook(tag: &str) -> (App, std::path::PathBuf) {
        let mut app = App::new(None, Config::load());
        let dir = unique_tmp_dir(tag);
        let target = dir.join(format!("{tag}.ipynb"));
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, tag);
        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a\nb");
            let mut second = nb.cells[0].clone();
            second.id = crate::notebook::new_cell_id();
            second.source = Rope::from_str("c\nd");
            nb.cells.push(second);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);
        (app, target)
    }

    /// `gg` / `ge` used to stop at the edges of the focused cell.
    #[test]
    fn gg_and_ge_reach_the_ends_of_the_notebook_not_of_the_cell() {
        let (mut app, target) = two_cell_notebook("gotoends");

        press(&mut app, "ge");
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 1);
        assert_eq!(app.selection.head, 2, "the last line of the last cell");

        press(&mut app, "gg");
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        assert_eq!(app.selection.head, 0);

        // A selection lives in one cell, so extending stays inside it.
        press(&mut app, "vge");
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        assert_eq!(app.selection, Selection::new(0, 2));

        let _ = std::fs::remove_file(&target);
    }

    /// Every key that edits or moves in a text buffer does the same thing in
    /// a notebook cell; the notebook only claims keys Normal leaves free.
    #[test]
    fn the_editing_keys_mean_the_same_thing_inside_a_notebook_cell() {
        let (mut app, target) = two_cell_notebook("samekeys");
        app.selection = Selection::point(2);

        press(&mut app, "I");
        assert_eq!(app.mode, Mode::Insert);
        assert_eq!(app.selection.head, 2, "the start of the line");
        assert!(!app.notebook_focused_edit(), "no overlay opened");
        crate::input::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Esc),
        );

        press(&mut app, "]");
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 1);
        press(&mut app, "[");
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);

        // The full-screen cell is backed out of with `q`, like every other
        // temporary buffer.
        press(&mut app, "go");
        assert!(app.notebook_focused_edit());
        press(&mut app, "q");
        assert!(!app.notebook_focused_edit());

        let _ = std::fs::remove_file(&target);
    }

    /// Leaving a cell used to throw its undo history away.
    #[test]
    fn a_cells_undo_history_survives_leaving_the_cell() {
        let (mut app, target) = two_cell_notebook("cellundo");

        press(&mut app, "x");
        press(&mut app, "d");
        assert_eq!(app.buffer.rope.to_string(), "b");
        press(&mut app, "]");
        press(&mut app, "[");
        press(&mut app, "u");
        assert_eq!(app.buffer.rope.to_string(), "a\nb");
        assert!(app.notebook.as_ref().unwrap().0.modified);

        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn find_char_extends_the_selection_in_select_mode() {
        let mut app = app_with_source("let total = 3;\n", "t.rs");
        press(&mut app, "vf=");
        assert_eq!(app.mode, Mode::Select);
        assert_eq!(app.selection, Selection::new(0, 10));
    }

    /// `a` and `A` on an empty line used to step over its line break and
    /// insert at the start of the next line.
    #[test]
    fn appending_on_an_empty_line_stays_on_that_line() {
        for key in ["a", "A"] {
            let mut app = app_with_source("one\n\nthree\n", "t.txt");
            app.selection = Selection::point(4);
            press(&mut app, key);
            press(&mut app, "x");
            assert_eq!(app.buffer.rope.to_string(), "one\nx\nthree\n", "{key}");
        }
    }

    #[test]
    fn undo_and_redo_put_the_cursor_where_the_text_changed() {
        let mut app = app_with_source("one\n222\nthree\n", "t.txt");
        app.selection = Selection::point(4);
        press(&mut app, "x");
        press(&mut app, "d");
        press(&mut app, "gg");

        press(&mut app, "u");
        assert_eq!(app.buffer.rope.to_string(), "one\n222\nthree\n");
        assert_eq!(app.selection.head, 4);
        press(&mut app, "gg");
        press(&mut app, "U");
        assert_eq!(app.selection.head, 4);

        press(&mut app, "U");
        assert_eq!(app.messages.current(), Some("Nothing to redo"));
    }

    #[test]
    fn test_notebook_cross_cell_motion() {
        let config = Config::load();
        let mut app = App::new(None, config);

        // Start from a real on-disk notebook (one empty cell), then give the
        // first cell content and append a second cell.
        let dir = unique_tmp_dir("xcell");
        let target = dir.join("xcell.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "xcell");

        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].source = Rope::from_str("a\nb");
            let mut second = nb.cells[0].clone();
            second.id = crate::notebook::new_cell_id();
            second.source = Rope::from_str("c\nd");
            nb.cells.push(second);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);
        assert_eq!(app.buffer.rope.to_string(), "a\nb");

        // `j` on the last line of cell 0 crosses into cell 1, first line.
        app.selection = Selection::point(2); // the 'b'
        execute(&mut app, &Command::MoveDown);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 1);
        assert_eq!(app.buffer.rope.to_string(), "c\nd");
        assert_eq!(app.selection.head, 0); // first line, column preserved

        // `k` on the first line of cell 1 crosses back into cell 0, last line.
        execute(&mut app, &Command::MoveUp);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        assert_eq!(app.buffer.rope.to_string(), "a\nb");
        assert_eq!(app.buffer.rope.char_to_line(app.selection.head), 1); // last line

        // `k` at the top cell stays put (no previous cell to cross into).
        app.selection = Selection::point(0);
        execute(&mut app, &Command::MoveUp);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);

        let _ = std::fs::remove_file(&target);
    }

    /// A wrapped cell line occupies several rows, and `j` must walk them before
    /// leaving the cell — otherwise one keypress skips a whole paragraph and
    /// lands in the next cell, which is what "the last line" used to mean.
    #[test]
    fn j_walks_the_wrapped_rows_of_a_cell_before_crossing_into_the_next() {
        let mut app = App::new(None, Config::load());
        app.viewport_width = 40;
        app.viewport_height = 30;

        let dir = unique_tmp_dir("wrapcell");
        let target = dir.join("wrapcell.ipynb");
        let _ = std::fs::remove_file(&target);
        app.buffer.path = Some(dir.join("anchor.txt"));
        create_new_notebook(&mut app, "wrapcell");

        // A markdown cell (always wrapped) holding one long line, then a
        // second cell to cross into.
        let long = "word ".repeat(30);
        if let Some((ref mut nb, ref mut state)) = app.notebook {
            nb.cells[0].cell_type = crate::notebook::CellType::Markdown;
            nb.cells[0].source = Rope::from_str(long.trim_end());
            let mut second = nb.cells[0].clone();
            second.id = crate::notebook::new_cell_id();
            second.source = Rope::from_str("after");
            nb.cells.push(second);
            state.focused_cell = 0;
        }
        notebook::load_focused_cell(&mut app);
        app.selection = Selection::point(0);

        let width = scroll::focused_cell_wrap_width(&app).expect("markdown cells wrap");
        assert!(width < long.len(), "the line must wrap");

        // The first `j` stays in this cell, on the next row of the same line.
        execute(&mut app, &Command::MoveDown);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        assert!(app.selection.head > 0 && app.selection.head <= width);

        // Walking down eventually crosses into cell 1 — but only after the
        // rows are used up, and it takes more than one keypress to do it.
        let mut presses = 1;
        while app.notebook.as_ref().unwrap().1.focused_cell == 0 && presses < 100 {
            execute(&mut app, &Command::MoveDown);
            presses += 1;
        }
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 1);
        assert!(presses > 2, "a wrapped paragraph is more than one row tall");

        // Crossing keeps the column within the *row*: from the start of the
        // paragraph's last row `j` landed at the start of the next cell, and
        // `k` comes back to that last row rather than the paragraph's top.
        assert_eq!(app.selection.head, 0);
        execute(&mut app, &Command::MoveUp);
        assert_eq!(app.notebook.as_ref().unwrap().1.focused_cell, 0);
        assert!(at_last_visual_row(&app) && !at_first_visual_row(&app));

        let _ = std::fs::remove_file(&target);
    }

    /// Soft-wrapped text scrolls by screen rows.  Anchoring the viewport on
    /// whole lines moved a wrapped paragraph's worth of rows in one keypress.
    #[test]
    fn wrapped_text_scrolls_one_row_per_keypress() {
        let mut app = App::new(None, Config::load());
        app.config.editor.word_wrap = true;
        app.viewport_width = 60;
        app.viewport_height = 12;
        let text: String = (0..30)
            .map(|i| if i % 3 == 1 { "word ".repeat(45) + "\n" } else { "short\n".to_string() })
            .collect();
        app.buffer.rope = Rope::from_str(&text);
        app.selection = Selection::point(0);

        let width = crate::ui::text_width(&app);
        let tab = app.config.editor.tab_width;
        // Visual rows above the viewport / above the cursor's row.
        let rows_above = |app: &App, line: usize| -> usize {
            (0..line).map(|l| crate::ui::visual_line_height(&app.buffer.rope, l, width, tab)).sum()
        };
        let top = |app: &App| rows_above(app, app.scroll_row) + app.scroll_sub;
        let cursor = |app: &App| {
            let line = app.buffer.rope.char_to_line(app.selection.head);
            rows_above(app, line) + cursor_visual_row(app).0
        };

        let mut scrolled = false;
        for cmd in std::iter::repeat(Command::MoveDown).take(40).chain(std::iter::repeat(Command::MoveUp).take(40)) {
            let before = top(&app);
            execute(&mut app, &cmd);
            let after = top(&app);
            assert!(after.abs_diff(before) <= 1, "{} scrolled {before} -> {after}", cmd.name());
            assert!((after..after + app.viewport_height).contains(&cursor(&app)), "cursor off screen");
            scrolled |= after != before;
        }
        assert!(scrolled);
        assert_eq!(top(&app), 0, "back at the top");
    }
}
