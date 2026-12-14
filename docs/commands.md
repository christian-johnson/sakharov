# Sakharov Commands

All commands are accessible in Normal mode via `:command-name`. Arguments follow the name separated by a space.

## Motions

Motions move the cursor in Normal mode (point selection) or extend the selection in Select mode.

| Command | Default Key | Description |
|---------|-------------|-------------|
| `move-left` | `h`, `←` | Move cursor left one character (stays on current line) |
| `move-right` | `l`, `→` | Move cursor right one character (stays on current line) |
| `move-up` | `k`, `↑` | Move cursor up one line, preserving column |
| `move-down` | `j`, `↓` | Move cursor down one line, preserving column |
| `move-word-forward` | `w` | Move to the start of the next word |
| `move-word-backward` | `b` | Move to the start of the previous/current word |
| `move-word-end` | `e` | Move to the end of the current word |
| `move-big-word-forward` | `W` | Move to the start of the next WORD (non-whitespace sequence) |
| `move-big-word-backward` | `B` | Move to the start of the previous/current WORD |
| `move-big-word-end` | `E` | Move to the end of the current WORD |
| `move-line-start` | `0` | Move to the first character of the current line |
| `move-line-first-non-ws` | `^` | Move to the first non-whitespace character on the current line |
| `move-line-end` | `$` | Move to the last character of the current line |
| `goto-file-start` | `gg` (via Goto mode) | Go to the first character of the file |
| `goto-file-end` | `G` | Go to the first character of the last line |
| `goto-line <n>` | `:n` | Go to line number `n` (1-based) |

## Selection

| Command | Default Key | Description |
|---------|-------------|-------------|
| `select-line` | `x` | Select the current line (including newline) |
| `select-all` | `%` | Select the entire file |

## Two-character Pending Modes

These commands enter a sub-mode that awaits a second key.

| Command | Default Key | Description |
|---------|-------------|-------------|
| `enter-goto-mode` | `g` | Enter Goto mode; press `g` again to go to file start |
| `enter-match-mode` | `m` | Enter Match mode; `i`/`o` then an object key selects it (see [Text objects](#text-objects-m)) |
| `match-bracket` | `mm` | Jump to the bracket matching the one at (or enclosing) the cursor |
| `enter-jump-mode` | `gw` (via Goto mode) | Overlay 2-char labels on visible words (long words get extra labels; labels at least 4 chars apart); type label to jump |
| `find-char-forward` | `f` | Enter Find mode; next char moves cursor to that char forward |
| `till-char-forward` | `t` | Enter Till mode; next char moves cursor before that char forward |
| `find-char-backward` | `F` | Enter Find mode backward; next char moves cursor to that char backward |
| `till-char-backward` | `T` | Enter Till mode backward; next char moves cursor after that char backward |

## Editing

| Command | Default Key | Description |
|---------|-------------|-------------|
| `comment-region` | `gc` (via Goto mode) | Toggle comment/uncomment for the current selection or line (markers are placed at the region's shallowest indent, so an indented block stays indented) |
| `indent-region` | `>`, `Ctrl+>` | Indent the selected lines by one indentation unit (alias `:indent`). The unit is language-aware: `[languages.<lang>] indent_width` overrides `editor.tab_width` |
| `dedent-region` | `<`, `Ctrl+<` | Dedent the selected lines by one indentation unit (alias `:dedent`) |
| `delete-selection` | `d` | Delete the current selection |
| `change-selection` | `c` | Delete the current selection and enter Insert mode |
| `yank-selection` | `y` | Copy the current selection to the clipboard |
| `paste-after` | `p` | Paste clipboard contents after the cursor; text ending in a newline goes on the line below |
| `paste-before` | `P` | Paste clipboard contents before the cursor; text ending in a newline goes on the line above |
| `undo` | `u` | Undo the last edit; the cursor moves to where the text changed |
| `redo` | `U` | Redo the last undone edit; the cursor moves to where the text changed |
| `open-line-below` | `o` | Insert a new line below the current line and enter Insert mode |
| `open-line-above` | `O` | Insert a new line above the current line and enter Insert mode |

## Mode Transitions

| Command | Default Key | Description |
|---------|-------------|-------------|
| `enter-insert` | `i` | Enter Insert mode at the cursor position |
| `enter-insert-after` | `a` | Enter Insert mode after the cursor (on an empty line, on that line) |
| `enter-insert-at-line-start` | `I` | Move to the line's first non-blank char and enter Insert mode |
| `enter-insert-at-line-end` | `A` | Move to line end and enter Insert mode |
| `enter-normal` | `Esc` | Return to Normal mode; collapses selection to point |
| `enter-select` | `v` | Enter Select (visual) mode |
| `enter-command-mode` | `:` | Open the command line at the bottom of the screen |

## File Operations

| Command | Default Key | Vim Alias | Description |
|---------|-------------|-----------|-------------|
| `write` | `ctrl+s` | `:w` | Write (save) current file; refuses if the file changed on disk since it was loaded (`save` is a backward-compat alias) |
| `write-force` | — | `:w!` | Write current file, overwriting any external changes |
| `write-as <path>` | — | `:w <path>` | Write to a new path |
| `new-file` | — | `:new`, `:newfile` | Prompt in the minibuffer for a filename, then create a new empty file in the current buffer's directory (cwd for special buffers) and switch to it |
| `new-notebook` | — | `:new-nb`, `:newnotebook` | Prompt in the minibuffer for a filename, then create a new empty `.ipynb` notebook in the current buffer's directory (cwd for special buffers) and open it (`.ipynb` appended if omitted) |
| `open-file-picker` | `ctrl+o` | `:e` | Open a file (built-in fuzzy picker, or external via `editor.file_picker` config) |
| `quit` | — | `:q` | Quit (fails if *any* buffer in the session — active or stashed — has unsaved changes) |
| `force-quit` | — | `:q!` | Quit without saving |
| `reload` | — | `:e!` | Replace the buffer with the file's contents on disk, discarding unsaved changes (one undo step). A file that changes on disk reloads by itself when the buffer has no unsaved edits; otherwise the minibuffer says so and leaves the choice (`:reload` or `:w!`) to you |
| `write-quit` | — | `:wq`, `:x` | Write the active buffer, then quit if no other buffer has unsaved changes |
| `buffer-close` | — | `:bd` | Close the current buffer; warns if modified |
| `buffer-force-close` | — | `:bd!` | Close the current buffer, discarding unsaved changes |
| `buffer-next` | `L` | `:bn` | Switch to the next open buffer |
| `buffer-prev` | `H` | `:bp` | Switch to the previous open buffer |
| `switch-to-scratch` | — | `:scratch` | Switch to the persistent `*scratch*` buffer |
| `switch-to-messages` | — | `:messages` | Switch to the `*Messages*` buffer (minibuffer message log) |

### External file picker

Set `editor.file_picker` in `~/.config/sakharov/config.toml` to any shell command.
The command receives `SV_PICKER_FILE` (write the chosen path there) and `SV_CURRENT_DIR`
(directory of the current buffer). Stdout is used as a fallback if the temp file is empty.

```toml
# yazi (recommended — writes its choice to SV_PICKER_FILE automatically)
[editor]
file_picker = "yazi --chooser-file=$SV_PICKER_FILE"

# fzf (writes to stdout, which sakharov reads after it exits)
[editor]
file_picker = "find . -type f | fzf"
```

## Scripting

| Command | Description |
|---------|-------------|
| `shell <cmd>` | Run a shell command via `sh -c`; first 200 chars of stdout (or stderr) shown in the status bar |

## Search

| Command | Default Key | Description |
|---------|-------------|-------------|
| `search-forward` | `/` | Enter forward search — type a pattern; the cursor follows the first match at or below where you started, Enter keeps it |
| `search-backward` | `?` | Enter backward search — same, but the first match at or above where you started |
| `search-next` | `n`, `ctrl+n` | Jump to the next match (wraps around) |
| `search-prev` | `N`, `ctrl+p` | Jump to the previous match (wraps around) |
| `grep-buffer` | `ctrl+f` | Telescope-style fuzzy line picker over the current buffer (`:grep-buffer`) |
| `grep-project` | `ctrl+g` | Live project grep: the query is a ripgrep regex (smart case), re-run as you type, first 10,000 matches; falls back to `grep -rE` (`:grep`, `:rg`) |

Search is live: the cursor moves to the nearest match as you type, and every
match is highlighted (theme key `ui.search`). `Esc` cancels: the cursor returns
to where it was and the previous query is restored. Matches stay highlighted
until the text is edited or `Esc` is pressed in Normal mode; `n` / `N` search
again after an edit. In a notebook the search covers the focused cell.

The search query, the `:` command line, the minibuffer prompts and a picker's
filter row are all edited the same way: `Backspace`, `ctrl+w` (delete the last
word) and `ctrl+u` (clear).

## Scrolling

| Command | Default Key | Description |
|---------|-------------|-------------|
| `page-down` | `J`, `ctrl+d`, `PgDn` | Scroll half a page down (cursor moves with viewport, extending the selection in Select mode; in a notebook it flows across cells and output blocks) |
| `page-up` | `K`, `ctrl+u`, `PgUp` | Scroll half a page up (cursor moves with viewport, extending the selection in Select mode; in a notebook it flows across cells and output blocks) |
| `scroll-cursor-center` | `gz` (via Goto mode) | Scroll viewport so the cursor line is vertically centred |

## LSP

| Command | Default Key | Description |
|---------|-------------|-------------|
| `lsp-show-documentation` | `gk` | Show hover documentation for the symbol under the cursor |
| `lsp-code-actions` | `ga` (via Goto mode) | Show code actions for the current selection |
| `lsp-goto-definition` | `gd` (via Goto mode) | Jump to the definition of the symbol under the cursor |
| `lsp-goto-references` | `gr` (via Goto mode) | List all references to the symbol under the cursor |
| `lsp-goto-type-definition` | `gy` (via Goto mode) | Jump to the type definition of the symbol |
| `lsp-goto-implementation` | `gi` (via Goto mode) | Jump to the implementation of the symbol |
| `lsp-request-completion` | `ctrl+space` | Manually trigger completion suggestions |
| `format-document` | `gf` (via Goto mode) | Format the buffer (shell formatter if configured, else LSP `:fmt`/`:format`) |
| `lsp-doctor` | — | Diagnose the language server setup for this buffer (`:doctor`, `:lsp-status`) |

### `:lsp-doctor`

Opens a `*lsp-doctor*` report on why LSP features are or aren't working for the
current buffer. Every LSP failure looks the same from outside — an empty result,
or none — so the report walks the whole chain in order: the detected language,
the Python virtualenv (without one the Python server is never started), each
configured server and whether its binary is on `$PATH`, each running server's
process/handshake state, the capabilities it actually advertised, whether it has
*this* document open, which server each feature routes to, how many diagnostics
have arrived, and a `Problems` section collecting everything that looks wrong.
It sends no requests — it only reports state the editor already holds. Re-run it
to refresh; `:bd` closes it.

Diagnostics are shown inline (underline) and as an error/warning count in the status
bar, for both plain files and per-cell in notebooks. They are keyed by the
document's resolved absolute path, so they work regardless of whether the file was
opened by a relative or absolute path.

## Editing

| Command | Default Key | Description |
|---------|-------------|-------------|
| `kill-to-end-of-line` | `ctrl+k` | Delete from cursor to end of line; killed text goes to clipboard |

## Popup / UI

| Command | Default Key | Description |
|---------|-------------|-------------|
| `open-command-palette` | `Space` | Open fuzzy-searchable command palette (`:palette`, `:commands`). Recently-used commands float toward the top — see *Command history* below |
| `open-buffer-picker` | — | Fuzzy picker over open buffers (`:buffers`) |
| `open-symbol-picker` | — | Fuzzy picker over tree-sitter symbols in the buffer (`:symbols`) |
| `open-diagnostic-picker` | — | Fuzzy picker over all LSP diagnostics (`:diagnostics`) |
| `open-config` | — | Open the user config file for editing (`:config`) |
| `reload-config` | — | Reload the config from disk without restarting (`:config-reload`). Every setting takes effect, including ones read once at startup (`ui.command_history`, `editor.crash_recovery`, `editor.max_undo`, `[keys]`); problems with the file are reported in `*Messages*` |
| `set <setting> <value>` | — | Change any config value for the session (`:set editor.tab_width 2`, `:set tab_width 2`, `:set theme.name nord`). The name is a dotted path or a name unique across sections; the value is TOML (a bare word is a string). Unknown names and wrong types are refused |
| `toggle <setting>` | — | Flip an on/off config value for the session (`:toggle word_wrap`, `:toggle conflict.show_base`) |
| `open-theme-picker` | — | Fuzzy picker over all color themes, built-in + user, with live preview as you scroll — ESC restores the current theme (`:theme`, `:themes`); see [themes.md](themes.md) |
| `theme <name>` | — | Switch directly to a named color theme for the session (`:theme tokyonight`) |
| `toggle-git-gutter` | — | Toggle visibility of the git gutter indicator column |
| `toggle-line-numbers` | — | Toggle line number display |
| `toggle-relative-line-numbers` | — | Toggle relative line numbers (shows distance from current line) |
| `toggle-word-wrap` | — | Toggle soft word-wrap (`:wrap` / `:word-wrap`) |
| `show-dashboard` | — | Show the welcome screen again (`:dashboard`, `:home`, `:splash`). Its rows show each action's key, or its shortest `:` name when it has no key — the same labels the palette shows |

The dedicated toggles are shorthands for `:toggle <setting>`: they change the
session's config, so `:set`, the toggles and `:config-reload` always agree.

### Custom key bindings

`[keys.<layer>]` tables in the config bind key sequences to commands, in any
layer: `normal`, `select`, `notebook`, `notebook-cell`, `table`, `plot`, `cell`, `sql`,
`commit`, `vcs`, `conflict`, `conflict-edit`. A view layer falls back to `normal` for keys it
doesn't bind (`conflict` falls back to `vcs` first). Keys are a single character, a name (`Enter`, `Space`, `Esc`,
`Tab`, `PgUp`, …) or modifiers plus a key (`ctrl+s`, `C-s`, `alt+x`); a
sequence is keys separated by spaces, so the `g` and `z` sub-modes are
rebindable too:

```toml
[keys.normal]
"g n" = "goto-file-end"
"ctrl+e" = "toggle word_wrap"

[keys.table]
"g y" = "table-peek-cell"
```

A Ctrl chord or modified Enter bound in a *view* layer (`notebook`, `sql`, …)
also fires from Insert mode — that is how `Ctrl+E` runs a cell while you are
still typing it. Chords in `normal` don't.

The which-key popups, the `?` key sheets, the command palette's key labels,
the dashboard and the hints in minibuffer messages ("`q` goes back") are all
generated from the keymap, so they show your bindings. Entries that can't
be understood are reported in `*Messages*`.

Every command is in the palette. Each row ends in `[keys, :aliases]`, and on a
narrow screen the description is shortened before that bracket is. Typing a
command's alias shows the row under that alias — `scratch` lists
`scratch … [:switch-to-scratch]` — so the name you typed (and the one the
dashboard and messages use) is the name you see; Enter runs the same command.
### Moving through wrapped text

When soft-wrap is on, `j` / `k` (and the arrow keys, and `Ctrl+d` / `Ctrl+u`,
which are runs of them) move by **visual row** — the row you can see — not by
logical line. A paragraph wrapped over four rows takes four `j`s to cross, and
the display column is preserved as you go. With wrap off they move by logical
line as before. The same applies inside notebook cells, which wrap at word
boundaries; `j` walks a wrapped cell's rows before stepping into the next cell.

`0` / `^` / `$` are deliberately **not** visual: they stay logical-line motions,
so the start and end of the actual line are always reachable.

### Command history (palette recency)

The command palette remembers commands you invoke (via the palette or the `:`
command line — never plain keystroke motions) and floats recent ones toward the
top. Recency is a **tiebreaker only**: a better fuzzy match always still wins, so
recency only reorders matches of equal match quality, and orders the list when the
filter is empty. Configure with `ui.command_history` in `config.toml`:

| Value | Behaviour |
|-------|-----------|
| `"session"` (default) | Recency kept in memory only, reset each launch. Nothing written to disk. |
| `"global"` | Persisted to `$XDG_STATE_HOME/sakharov/command_history.json` and restored across restarts. |
| `"off"` | No recency weighting (alphabetical-within-tier, as before). |

## Persistence & crash recovery

While a buffer has unsaved edits, its contents are periodically flushed to a
private recovery file under `$XDG_STATE_HOME/sakharov/recovery/` (owner-only
`0600`, written atomically). The file is removed on a clean save and on a clean
quit, so it only lingers after a crash or kill. Covered buffers: plain-text
files, the scratch buffer, and notebooks (`.ipynb`).

When you reopen a file (or the editor itself) and a recovery file exists whose
contents differ from what's on disk, sakharov prompts you to **Restore** the
unsaved contents or **Discard** them. Disable the whole feature by setting
`editor.crash_recovery = false` in `config.toml`.

## Text objects (`m`)

Press `m` in Normal or Select mode, then `i` (inside) or `o` (outside, i.e.
delimiters included), then an object key. Both steps show a which-key popup, and
the selection lands the editor in Select mode, so the operator you press next
(`d`, `c`, `y`, `>`) acts on the object: `miw` then `d` deletes the word,
`mo"d` deletes a string with its quotes.

| Command | Default Key | Description |
|---------|-------------|-------------|
| `enter-match-mode` | `m` | Enter Match mode (shows the key hint popup) |
| `match-bracket` | `mm` | Jump to the matching bracket — or, in Select mode, extend to it |
| `select-text-object` | `mi<obj>` / `mo<obj>` | Select the object at the cursor |

Object keys, for both `mi` and `mo`:

| Key | Object |
|-----|--------|
| `w` | Word (a run of letters, digits and `_` — or of punctuation, when the cursor is on some) |
| `W` | WORD — everything up to the surrounding whitespace |
| `m` | The nearest enclosing bracket pair, whichever kind it is |
| `(` `)` `b` | Parentheses |
| `[` `]` `r` | Square brackets |
| `{` `}` `B` | Braces |
| `<` `>` | Angle brackets |
| `"` `'` `` ` `` | Quotes of that kind |
| `p` | Paragraph — the block of lines between blank ones |
| `f` | Function or method (tree-sitter) |
| `c` | Class, struct, trait, `impl` or type (tree-sitter) |
| `a` | One parameter or argument of the enclosing list (tree-sitter) |

Details worth knowing:

- **`i` vs `o`.** For a delimited object `o` adds the delimiters. For a word or
  paragraph there are none, so `o` takes the whitespace after it instead — the
  one before it when there is nothing after, so `mod` on the last argument does
  not leave `f(a,)`.
- **Words and quotes are line-local.** A quoted string never pairs with a quote
  on the next line, and an escaped `\"` is a character, not a delimiter.
- **Brackets nest.** `mo(` from inside `f(a, g(b), c)` takes the pair you are
  actually in; on a delimiter it takes *that* pair.
- **`mif` is the body, `mof` the whole definition.** A braced body's braces
  belong to `mof` (or to `mo{`).
- **`f`, `c` and `a` need a grammar**, and only appear in the popup for a buffer
  that has one — the languages listed under [Code Folding](#code-folding-plain-text-editor),
  minus the data formats. `mia` works in a call as well as a definition.
- Nothing there says so: `mif` outside any function reports "No function here"
  and leaves the cursor alone.

## Code Folding (plain-text editor)

Press `z` in Normal mode to enter Fold sub-mode; the available keys are shown in a popup.

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `enter-fold-mode` | `z` | `:fold` | Enter fold sub-mode (shows key hint popup) |
| `fold-toggle` | `za` | `:fold-toggle` | Toggle fold on the innermost foldable region at the cursor |
| `fold-close` | `zc` | `:fold-close` | Close the innermost *open* fold at the cursor — repeat to collapse outward one level at a time |
| `fold-open` | `zo` | `:fold-open` | Open the outermost folded region at the cursor — repeat to reveal one level at a time |
| `fold-toggle-all` | `zA` | `:fold-toggle-all` | Toggle all folds: close all if any are open, else open all |
| `fold-close-all` | `zM` | `:fold-close-all` | Close every fold |
| `fold-open-all` | `zR` | `:fold-open-all` | Open every fold |
| `fold-close-type` | `zt` | `:fold-close-type`, `:fold-type` | Fold **every block like the one at the cursor** — same kind, same nesting depth, same owning key |
| `fold-open-type` | `zT` | `:fold-open-type`, `:unfold-type` | Unfold every block like the one at the cursor |

Foldable constructs are detected via tree-sitter:
- **Python**: `def`, `class`, `for`, `while`, `if`, `with`, `try`, decorated definitions
- **Rust**: `fn`, `impl`, `struct`, `enum`, `trait`, `mod`, `match`, closures
- **JavaScript/TypeScript**: `function`, arrow functions, `class`, `if`, `for`, `while`, `switch`, `try`
- **JSON / YAML / TOML**: objects, arrays, mappings, tables
- **Markdown**: header sections and fenced code blocks

A fold indicator line shows the first line of the folded region with a `▶ N lines` badge.
The cursor is automatically snapped past folds when moving down, and to the fold-start when moving up.

### Folding repeated structure (`zt` / `zT`)

`zt` is for files that are the same shape over and over — a JSON log, a big
config, an array of records. Each foldable region is identified by three things:
its syntactic **kind** (`object`, `function_item`, `section`, …), its **nesting
depth**, and the **key it is the value of** where the language has keys (JSON
pairs, YAML mappings). `zt` folds every region sharing all three with the one at
the cursor, and reports the count.

Given a log of records like this:

```json
{ "entries": [
    { "ts": 1, "payload": { … }, "metadata": { … } },
    { "ts": 2, "payload": { … }, "metadata": { … } } ] }
```

- cursor anywhere inside the **first record** → `zt` collapses **every record**
  to one line each, giving you the shape of the whole file
- cursor inside a **`payload`** block → `zt` collapses **every `payload`** and
  leaves the `metadata` blocks beside them open, because the owning key is part
  of the identity
- cursor on an `##` heading in Markdown → `zt` folds every sibling `##` section
  and leaves the `###`s nested inside them alone

`zT` reverses it. The which-key popup names the block you are on (`fold every
"payload" block`), so you can see what `zt` will do before pressing it.

**What `zt` cannot do:** it folds *regions*, and a scalar field like
`"timestamp": "2024-01-01"` is a single line, so there is no region to collapse.
Hiding individual scalar fields across every record is a different mechanism
(dropping rows from the display rather than collapsing a range) and is not
implemented.

## Notebook Cell Folding

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `notebook-toggle-fold-cell` | — | `:fold-cell` | Toggle collapse of the focused cell |
| `notebook-toggle-all-folds` | — | `:fold-all-cells` | Toggle all cells: fold all if any are expanded, else unfold all |
| `notebook-toggle-output-expand` | `zO` | `:expand-output`, `:output-expand` | Show the focused cell's output in full, ignoring the `max_output_lines` / `max_traceback_lines` caps |

A folded cell shows: first line of source + `▶ N lines · M outputs` indicator.
Entering Insert (`i`) on a folded cell auto-unfolds it.

## Tabular data (CSV/TSV)

| Command | Default Key | Description |
|---------|-------------|-------------|
| `open-as-table` | — | View the current file as a data table (`:csv`, `:table`) |
| `table-close` | — | Leave the table view and edit the same file as text (`:table-close`, `:close-table`) |
| `table-open-cell` | `Enter` | Read the cursor cell's full text in its own buffer (`:read-cell`, `:cell-buffer`) |
| `table-peek-cell` | `gk` | Peek the cursor cell's full text in a float (`:peek-cell`, `:peek`) |
| `table-yank-cell` | `y` | Copy the cursor cell's full value to the clipboard (`:yank-cell`) |
| `table-yank-row` | `x` | Copy the cursor row to the clipboard as a tab-separated line (`:yank-row`) |
| `table-close-cell` | `q` (in a cell buffer) | Return from a cell buffer to its table — also what `:bd` does there (`:cell-back`, `:back-to-table`) |
| `column-summary` | `S`, `gd` | Statistics for the cursor's column in a float: values/missing/distinct, min–max, quartiles, mean, distribution (`:summary`, `:describe`) |
| `column-frequency` | `F`, `gc` | Count the cursor column's values into a new grid of its own (`:frequency`, `:value-counts`) |
| `toggle-column-sparkline` | `s` | Show/hide the distribution row under the column names (`:sparkline`, `:column-sparkline`) |
| `sort-column` | `gs` | Sort by the cursor column; again reverses it, again removes it (`:sort`) |
| `filter-column` | `gf` | Filter rows on the cursor column — prompts for `> 100`, `= oslo`, `~ osl`, `null`, `not null` (`:filter`) |
| `group-by-column` | `gr` | Group rows by the cursor column and count them; prompts for extra aggregates like `sum qty, mean price` (`:group`) |
| `undo-transform` | `u` | Drop the last sort/filter/group |
| `clear-transforms` | `gx` | Drop every sort/filter/group (`:reset-table`) |
| `close-derived-table` | `q` | Leave a computed table (e.g. a frequency table or a query result) and go back to where it came from — also what `:bd` does there (`:table-back`) |
| `search-forward` / `search-backward` | `/`, `?` | Find cells containing the text (case-insensitive) — see [Searching the grid](#searching-the-grid) |
| `search-next` / `search-prev` | `n`, `N` | Next / previous matching cell, row by row, wrapping |
| `plot` | `p` | Plot the cursor column: a histogram of numbers or dates, value counts of text. `:plot col` plots another column; `:plot x y` plots `y` against `x`, as a line or a scatter by the data — see [Plots](#plots) |
| `scatter` | — | Scatter plot: `:scatter x [y]` (`y` defaults to the cursor column); bare, it asks for the x column |
| `line` | — | Line plot, points joined in x order: `:line x [y]`; bare, it asks for the x column |
| `histogram` | — | Histogram of the cursor column, or `:histogram col` (`:hist`); value counts for text |
| `plot-against` | `gp` | Plot the cursor column against another — prompts for the x column, optionally after `scatter` or `line` (`:against`) |
| `plot-close` | `q` (in a plot) | Leave a plot and go back to the table it was drawn from — also what `:bd` does there (`:plot-back`) |
| `plot-log-y` | `s` (in a plot) | Put the y axis on a log scale; again for linear (`:log-y`). A histogram's counts, a scatter/line plot's y column |
| `plot-log-x` | `S` (in a plot) | Put the x axis on a log scale; again for linear (`:log-x`). A histogram's values (log-width bins), value-count bars' counts, a scatter/line plot's x column |
| `sql` | `q` closes it | Open the SQL scratch buffer (`:query`, `:sql-buffer`) |
| `run-query` | `Ctrl+E`, `Shift+Enter`, `Ctrl+Enter` (in the SQL buffer, also from Insert) | Run the statement at the cursor (or the selection) and show the result as a grid (`:sql-run`) |
| `kernel-variables` | `gv` | List the kernel's variables; `Enter` opens a dataframe as a grid (`:vars`, `:variables`) |
| `view` | — | `:view df` opens a kernel dataframe as a grid; bare `:view` lists them |
| `attach` | — | Attach a local database file read-only: `:attach <path> [as <alias>]`; bare `:attach` prompts for the path (and names what is already attached) |
| `detach` | — | `:detach <alias>` drops one attachment; bare `:detach` drops them all |
| `schema` | `gt` | Browse every table in every attached database; `Enter` opens one (`:tables`, `:schema-browser`) |

`.csv` / `.tsv` / `.tab` files open in the table view automatically (turn this off
with `auto_open = false` under `[table]`); `:table-close` always gives you the raw
text of the same file, so the grid and the text are two views on one file.

`s` toggles a **distribution sparkline** row under the column names — block glyphs
showing each numeric column's histogram, so a skew or an outlier is visible without
asking. It costs one row of grid height, so it is off unless you turn it on
(`column_sparkline = true` under `[table]` makes it the default). A text column's
slot is blank: the order of category counts is arbitrary, so a "distribution" of
them would be a shape the data doesn't have.

`S` opens the full statistics for the cursor's column, and `F` turns that column's
value counts into a grid of their own — a *computed* table, with no file behind it.
`q` backs out of it to the table it came from, the same way `q` backs out of a cell
buffer; `:bd` does the same, and `H`/`L` step past it without losing it.

### Sort, filter, group

`gs` sorts by the cursor column, `gf` filters it, `gr` groups by it. They **stack**:
each one derives a new view from the one before, so `gf` then `gs` sorts the filtered
rows. `u` — undo, the same key as everywhere else — pops the last one, and `gx` drops
them all. The status line shows the stack (`sort:price↓ · filter:qty>0`), because
otherwise a filtered grid is indistinguishable from a small dataset.

None of it touches the file. A transform describes a *new* table computed from the
one you are looking at; the file on disk is never opened for writing at any point.

Where the source can do the work itself it does — a filter on a parquet file is
executed by DuckDB over the whole file, not over the rows on screen. Otherwise the
transform runs by scanning, which is why a windowed source refuses a transform it
cannot push down rather than quietly filtering only the loaded window.

Filter syntax is deliberately small (it is compiled to SQL, and a shape that can be
generated is not a shape that can be injected): `> 100`, `>= 3`, `< 0`, `= oslo`,
`!= oslo`, `~ osl` (contains, case-insensitive), `null`, `not null`. A bare word
means "contains". Aggregates for `gr` read `sum qty, mean price` — `count`, `sum`,
`mean`, `min`, `max` — and the group count is always included.

Summaries scan at most `summary_max_rows` rows (a summary is a full column scan,
and the sparkline needs one per visible column); the panel names the number of
rows it actually covered whenever that is fewer than the table holds.

### Searching the grid

`/` (and `?` backward) finds **cells** whose text contains what you type,
ignoring case. A match is the whole cell, highlighted, with the cursor on it —
the grid draws values truncated to their column, so the match may sit in the
part you can't see (`gk` peeks the full text). `Enter` keeps the match, `Esc`
puts the cursor back where it was, `n`/`N` step through the matches row by row
and wrap around, and `Esc` afterwards turns the highlight off. The query is
the same one text search uses, so `n` repeats it after a buffer switch.

It searches the table *as you see it*: after a filter, only the rows that
passed; a sort or filter clears the highlight, and `n` searches the new order.
A table held in memory (a CSV read by the built-in parser) is searched as you
type. A DuckDB-backed one — parquet, `engine = "duckdb"`, a query result — is
searched by DuckDB over every row when you press `Enter`, never just the rows
on screen. A search records at most a million matching cells and says so
(`Match 1/1000000+`); `n`/`N` past those search again from the cursor, so
every match stays reachable (numbered `?/…` once the search no longer starts
at the top). `Esc` only hides the highlight — `n` reuses the matches already
found rather than searching again.

### Plots

`p` plots the cursor column. A numeric column (or a column of dates) becomes a
**histogram**; a text column becomes **value counts**, one horizontal bar per
value, most frequent first. `gp` plots the cursor column against another — you
type the x column — as a **line** when x is dates or rises row by row (a step
counter, a timestamp) and a **scatter** otherwise; start the answer with
`scatter` or `line` to choose. On the command line, `:plot price`,
`:plot date revenue`, `:scatter weight height`, `:line step loss`; a column
name with a space is written in double quotes.

The plot is drawn from the table *as you see it*, so filter first to plot a
subset. It is a snapshot taken when you press `p`. Dates are read from ISO
8601 text (`2024-03-05`, `2024-03-05 14:00:00`, with or without `T`, a zone
offset, or `/` separators) and DuckDB's date and timestamp columns.

Inside the plot, `h`/`l` (or `j`/`k`) move a cursor over the histogram bins,
the bars, or the screen columns of a scatter/line plot, and the bottom line
reads out what is under it — a bin's range and count, a bar's value and share,
or the points in that column. `w`/`b` move a tenth of the way, `0`/`$` (or
`gg`/`ge`) to either end. `y` copies the readout. `q` (or `:bd`) goes back to
the table, cursor and transforms as you left them.

`s` puts the y axis on a log scale and `S` the x axis; again for linear, and
the title says which are on. On a histogram, `s` is how a bin of 3 stays
visible next to one of 30,000, and `S` bins in log steps — the shape of a
price or a latency that spans decades. Value-count bars run across, so their
counts are `S`. On a scatter or line plot, either column. A log axis has no
place for zero or negatives: they are left out and the caption counts them.
Dates and categories have no log scale, and a column with no positive values
none either — the key says so instead.

Histograms are binned by the Freedman–Diaconis rule, capped by the screen's
width; integers spanning fewer values than there are columns get one bin per
value. Scatter and line plots are braille, two dots across and four down per
character cell. A plot reads at most 500,000 rows: past that a DuckDB source is
sampled uniformly and an in-memory table is read at an even stride, and the
caption says so — as it does for empty or unreadable values it skipped. Colours
are `plot`, `plot_axis` and `plot_cursor` under `[table]` in a theme.

A plot never writes anything; to keep a figure, plot it in a notebook cell.

## SQL and other data formats

`.parquet`, `.jsonl`, `.ndjson` and `.arrow` files open in the grid — they are not
text, so the grid is the only way to look at them. They are read through DuckDB a
window of rows at a time, so a file larger than memory opens fine. `.csv` uses the
built-in parser by default; `engine = "duckdb"` under `[table]` routes delimited
text through DuckDB too, which is what you want for a CSV bigger than RAM.
(`.json` deliberately stays a text document — the editor already highlights and
folds it, and `:table` opens one in the grid on request.)

`:sql` opens a scratch buffer you run as a query with `Ctrl+E` — the same key that
runs a notebook cell. It is ordinary buffer text, so the editor's motions, undo and
search all work on it. **`Ctrl+E` runs the statement the cursor is in** (or the
selection, if there is one), not the whole buffer — so the buffer holds as many
queries as you like, separated by `;`, and writing a new one under the last one
just works. The buffer is syntax-highlighted (as is any `.sql` file). A failing
query opens the engine's full error in a scrollable float — `j`/`k` to read it,
`Esc` to close — rather than clipping it to the minibuffer, and it keeps your query
text either way. The result opens as a grid and `q` goes back to the query, so
editing and re-running is a loop; `q` (or `:bd`) *in* the query buffer leaves it for
whatever you were looking at when you opened it, keeping the query text for next
time. A bare filename resolves against the directory of whatever you were looking
at when you opened the buffer:

```sql
SELECT * FROM 'sales.csv' WHERE amount > 100 ORDER BY amount DESC
SELECT * FROM read_parquet('events.parquet') LIMIT 100
```

### Databases

`:attach ./analytics.duckdb` makes a **local database file** readable — `READ_ONLY`,
always — and `gt` (`:schema`) browses what is in it: one grid row per table, `Enter`
to open that table, `q` to come back. The alias defaults to the filename, so its
tables are `analytics.main.sales` in any `:sql` query from then on. `:detach` drops
it again.  A bare `:attach` — which is all the command palette can invoke — prompts
for the path in the minibuffer, the way `:new-file` does, and names what is already
attached while it asks.

**The editor never handles a credential.** A local file is a path, not a secret, so
attaching one needs none. A remote or authenticated database is a different thing
and is deliberately out of scope: connect to it in a notebook cell with your own
driver and your own auth, and view the result with `:view` (see the kernel bridge).
That keeps connection strings in the channel that gets reviewed and versioned, and
keeps DSN parsing, environment precedence and TLS options out of the editor.

A `.sqlite`/`.db` file attaches too, read-only, through DuckDB's sqlite reader — which
the default build carries, so it needs nothing installed. If a build ever lacks it the
attach fails and says so, rather than the editor fetching native code at runtime: the
editor never runs `INSTALL`/`LOAD`, which is the same hole the statement gate keeps shut.

### The kernel bridge — and remote databases

`gv` lists what is in the notebook kernel's namespace; `Enter` on a dataframe (or
`:view df`) opens it in the grid, with every motion, summary and transform the
editor has. It works from any view, so the grid you open is often the one a
notebook two buffers over built. `q` backs out to where you were.

This is where a **remote or authenticated database** is browsed:

```python
import polars as pl
df = pl.read_database("select * from orders limit 1000", conn)
```

then `gv`. The connection, and the credential it needs, live in the cell — reviewed
and versioned like the rest of the analysis — and the editor never learns either.

The frame is fetched by writing it to a file in the state directory and opening
that: parquet when the kernel can write one (polars natively, pandas or a DuckDB
relation with `pyarrow` installed), and **CSV otherwise** — a pandas frame read
from a CSV in an environment with no arrow library still opens, at the cost of
DuckDB re-inferring the column types from the text. What you get is a **snapshot** taken
when you asked; re-run `:view` to refresh it. Requests queue behind a running cell
(the kernel serves one at a time, which is what keeps anything from reading a
namespace mid-execution), so a busy kernel says so rather than appearing to hang.

Only a **bound name** is ever sent — `:view` refuses anything that isn't an
identifier, and the kernel looks it up rather than evaluating it.

**Queries read; they never write.** The editor never opens a database read-write,
and a statement that would modify data or write a file is refused before it reaches
the engine, with a pointer to where writes belong — a notebook cell, which can be
reviewed and committed. This is deliberate: a viewer that can `DROP TABLE` by typo
is a bad trade for the convenience.

All of this needs the `dataframe` feature, which is on by default. Building with
`--no-default-features` drops DuckDB (and roughly two thirds of the build time);
CSV/TSV still open with the built-in parser.

The view is **read-only** — edit commands and `:w` are refused rather than applied
to the buffer behind the grid. Commands that read the *text* of the current
document (`ga` code actions, `gd`/`gr`, `gw` jump, `gs` symbols, `f`/`t`, `v`,
folds) are refused too, and say which they are: the buffer behind the grid is
empty, so they would otherwise answer about nothing at all. `/` search says it
isn't built for the grid yet. Everything not specific to the text — `:q`, the
command palette, `:theme`, buffer switching, the toggles — works as it does
everywhere else.

`:42` goes to row 42, the grid's equivalent of a line number.

Navigation uses the ordinary motions, reinterpreted against the grid:

| Key | Moves |
|-----|-------|
| `h` / `j` / `k` / `l` | one cell left / down / up / right |
| `w` / `b` | next / previous column |
| `0` / `$` | first / last column |
| `gg` / `G` | first / last row (keeping the column) |
| `J` / `K` | half a screen of rows down / up (also `Ctrl+d` / `Ctrl+u`) |

`J` / `K` page in every view — text, notebook, grid, version control and a
focused float — so the grid does not bind them itself; `gk` peeks the cell.

Long values are **truncated to their column** with a `…` and never wrap, so a
column of paragraph-length text can't swallow the grid; multi-line values show a
`↵` where the line breaks were. Numeric columns (detected by sampling
`table.sample_rows` rows) are right-aligned so their digits line up.

### Reading a cell in full

The grid deliberately shows a clipped one-line rendering of every value, so
there are two ways to see one whole:

- **`Enter`** opens the cell's untruncated text in its own buffer, named
  `*cell <row>:<column>*` — an ordinary buffer, so `/` search, motions and
  word-wrap all work on it. Word-wrap is forced on while it is open and put back
  as it was when you leave. **`q`** (or `:bd`) returns to the grid, on the same
  cell you left — the table is stashed, not re-parsed.
- **`gk`** peeks the same text in a float
  beside the grid. The float works exactly like the LSP completion popup: it is
  a passive overlay you read at a glance and any key dismisses, **`Tab`** engages
  with it, and once focused `j`/`k` scroll a line, `J`/`K` (or `Ctrl+d`/`Ctrl+u`)
  half a float, `g`/`G` jump to the ends, `Tab` disengages and `Esc` closes.
  Hover docs (`gk` in a text buffer) behave the same way.

The cell buffer is read-only in the sense that the table view is: it is a virtual
buffer with no path, so `:w` has nothing to save to and edits never reach the
data file.

Columns are sized to their content, clamped to `min_col_width`/`max_col_width`.
When they all fit on screen with room left over, `fill_width` (on by default)
hands that room to the columns `max_col_width` cut short — so a table of two
boolean columns and one of free text draws the booleans boolean-sized and lets
the text column run to the right edge, instead of truncating it beside a blank
half-screen. No column grows past the width its own content needs, and a table
too wide to fit is untouched: it scrolls, so there is no blank space to reclaim.

Configuration lives under `[table]` in `config.toml`: `auto_open`,
`max_col_width`, `min_col_width`, `fill_width`, `row_numbers`, `max_rows`,
`sample_rows`, `null_display`. Colours come from `[table]` in the theme
(`header`, `header_background`, `grid`, `row_highlight`, `cursor`, `truncation`,
`numeric`, `null`), and the status line uses the `[statusline.table]` layout with
the `table_position`, `table_column`, and `table_shape` modules.

Large files load on a background thread — the status spinner runs while the parse
is in flight — and stop at `table.max_rows`, reporting that they did.

## Notebooks

Opening a `.ipynb` file shows its cells as a vertical stack. **There is no separate
notebook mode** — the focused cell is edited in place with the ordinary Normal /
Insert / Select modes, exactly like a plain buffer. Every key means what it means
in a text buffer; the notebook only adds keys Normal mode leaves free (a test
keeps it that way):

- `]` / `[` move to the next / previous cell.
- `gg` / `ge` / `G` go to the first / last cell — the notebook is the document.
  (While selecting they stay inside the cell, which a selection cannot leave.)
- `J` / `K` scroll half a page down / up — flowing across cells and through output
  blocks, so they page through the whole notebook rather than one cell.
- `go` opens the focused cell full-screen; `q` there (or `Ctrl+Enter`) returns.
- `u` / `U` undo within the focused cell, and a cell keeps its history when the
  cursor leaves it and comes back.
- A plain `j` past a cell's last source line steps into that cell's **output block**
  — so long errors and streams scroll into view — and then into the next cell
  (column preserved). `k` is the exact inverse, so vertical motion flows
  continuously through the whole notebook.
- Long output is capped at `notebook.max_output_lines` (tracebacks at
  `max_traceback_lines`) and ends in a `... (N more lines — zO to expand)` row.
  `zO` (or `:expand-output`) lifts the cap for that cell so `j`/`k` scroll through
  all of it; `zO` again re-collapses it. (Capitalised because `zo` is fold-open
  in every view, including inside a notebook cell.)
- `Ctrl+E` executes the focused cell (works on any terminal), from Normal or
  Insert. `Shift+Enter` / `Ctrl+Enter` also execute it, but only on terminals that
  support keyboard-enhancement reporting (kitty protocol) — otherwise a modified Enter
  is indistinguishable from a plain Enter and never arrives. All three are ordinary
  `[keys.notebook]` bindings, so they can be rebound.

Cell management (new/delete cell, clear outputs, cell-type conversion, structural
undo) has no default key — use the command palette (`Space`) or the `:` command line.

### Navigation & editing

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `enter-notebook` | — | `:nb`, `:notebook` | Open the current buffer's `.ipynb` as a notebook (no-op if already open) |
| `notebook-next-cell` | `]` | — | Focus the next cell |
| `notebook-prev-cell` | `[` | — | Focus the previous cell |
| `notebook-open-cell-edit` | `go` | `:open-cell`, `:edit-cell` | Open the focused cell in a full-screen edit overlay |
| `notebook-close-cell-edit` | `q`, `ctrl+Enter` (in the overlay) | `:close-cell`, `:discard-cell` | Save the cell and close the overlay |

### Cell management

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `notebook-new-cell-below` | — | `:new-cell` | Insert a new code cell below the focused cell |
| `notebook-new-cell-above` | — | — | Insert a new code cell above the focused cell |
| `notebook-delete-cell` | — | — | Delete the focused cell |
| `notebook-clear-outputs` | — | — | Clear the focused cell's outputs |
| `notebook-cell-to-markdown` | — | `:cell-md`, `:to-markdown` | Convert the focused cell to a Markdown cell |
| `notebook-cell-to-code` | — | `:cell-code`, `:to-code` | Convert the focused cell to a code cell |
| `notebook-undo-structural` | — | `:undo-cell` | Undo the last cell add / delete / convert (`u` undoes text inside a cell) |
| `notebook-redo-structural` | — | `:redo-cell` | Redo the last undone cell add / delete / convert |
| `notebook-goto-error` | — | `:goto-error`, `:error` | Jump the cursor to the source line of the focused cell's error (the innermost traceback frame) |
| `notebook-follow-error` | `Enter` (on a traceback `File …` line) | — | Jump to the exact cell + line named by the traceback frame the output cursor is on |

### Execution & kernel

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `notebook-execute-cell` | `Ctrl+E`, `Shift+Enter`, `Ctrl+Enter` | `:run` | Execute the focused cell. Code cells run in the kernel (queued if one is already running); Markdown cells render to their formatted view |
| `notebook-execute-and-advance` | — | `:run-next` | Execute the focused cell, then focus the next |
| `notebook-execute-all-cells` | — | `:run-all`, `:execute-all-cells` | Queue every cell for execution in order (markdown cells render) |
| `notebook-execute-cells-below` | — | `:run-all-below`, `:execute-all-cells-below` | Queue the focused cell and every cell below it, in order |
| `notebook-restart-kernel` | — | `:restart-kernel`, `:kernel-restart` | Kill and restart the kernel (clears all state and the execution queue) |
| `notebook-interrupt-kernel` | — | `:interrupt-kernel`, `:kernel-interrupt` | Send SIGINT to the running kernel and drop any queued cells |
| `export` | — | `:export <fmt>`, `:quarto` | Render the notebook (or a markdown buffer) via Quarto, in the background. Format defaults to `pdf`; any `quarto render --to` value works (`html`, `docx`, `revealjs`, …) |

The kernel boots **asynchronously**: the first `:run` starts it in the background
(`[starting]` in the status line) and queues the cell; queued cells start as soon
as the kernel reports ready. Cell completion, kernel lifecycle events (ready /
restarted / died), and queue progress are all logged to the `*Messages*` buffer
with timings.

`Ctrl+E` is the portable execute key. `Shift+Enter` / `Ctrl+Enter` additionally
require a terminal that supports keyboard-enhancement reporting (the kitty protocol);
on terminals that don't, a modified Enter collapses to a bare Enter and won't trigger
execution. (Set `SV_DEBUG_KEYS=1` to log received key events to `keys.log` in the state dir
and see what your terminal actually reports.) All notebook commands also work from the
command palette and `:` line. Normal editing keys, `g`-prefixed LSP bindings (`gd`,
`gr`, `gk`, `ga`, …), `:`, and `ctrl+s` (save notebook to disk) behave exactly as in a
plain buffer.

---

## Version control (`:vc`)

`g V` (`:vc`, `:git`) opens the repository containing the current file:

- **Left: the changes tree.** Every path whose HEAD, index and work-tree
  versions differ — untracked files included — as a collapsible directory tree.
  The mark beside each says `●` staged, `○` not staged, `◐` partly staged, `?`
  untracked, `!` conflicted; a directory's mark sums up its files.
- **Left, below: the plan.** Every step you have planned, in order.
- **Right: the selected file.** HEAD on the left and the work tree on the
  right, aligned row for row, each change marked staged or not. A conflicted
  file shows the conflict resolver here instead (below). Too narrow for two
  columns, the diff becomes one.

**Nothing you do in the view changes the repository** until `g a`
(`:vc-apply`). Every key adds a step to the plan, and the view always shows the
repository *as the plan will leave it*: stage a change and its mark turns
green; plan a merge that will conflict and the conflicts appear, ready to be
resolved, before anything has run. `u` takes back the last step; `Tab` to the
plan and `x` removes any step (refused, with the reason, if a later step
depended on it).

`g a` checks that the repository has not changed since the view loaded it
(`r` re-reads it and keeps every step that still applies), lists every git
command it will run, and asks. Before the first command it saves a backup —
every branch and HEAD, the index, every changed file, and any stash the plan
drops — which `g U` (`:vc-undo`) restores. If a command fails part way (a
`pre-commit` hook rejecting a commit, say), the run stops, says why, and the
view re-reads the repository as it now is.

Changes are the unit of staging: each contiguous run of changed lines, with no
context lines, so two edits a line apart are still two changes.

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `version-control` | `gV` | `:vc`, `:git` | Open the view |
| `version-control-close` | `q` | `:vc-close` | Leave it; an unapplied plan is kept until you come back |
| `version-control-enter` | `Enter`, `l` | `:vc-enter` | Unfold a directory, or move into the file's diff |
| — | `h` | — | Fold a directory, go to its parent, or leave the diff |
| — | `j` / `k` | — | Next / previous row in the tree, change in the diff, or step in the plan |
| `version-control-focus-next` | `Tab` | `:vc-focus` | Cycle the tree, the diff and the plan |
| `version-control-next-file` | `]` | `:vc-next-file` | Next changed file |
| `version-control-prev-file` | `[` | `:vc-prev-file` | Previous changed file |
| — | `J` / `K`, `Ctrl+d` / `Ctrl+u` | — | Scroll the diff half a screen |
| `version-control-toggle-stage` | `Space` | `:vc-stage` | Stage the file, directory or change under the cursor; unstage it if it is already staged |
| `version-control-discard` | `d` | `:vc-discard` | Throw it away: index and work tree go back to HEAD. An untracked file is deleted |
| `version-control-stage-all` | `a` | `:vc-stage-all` | Stage every change |
| `version-control-unstage-all` | `A` | `:vc-unstage-all` | Unstage everything |
| `version-control-commit` | `c` | `:vc-commit <message>`, `:commit` | Commit what is staged. Bare, it opens a `*commit message*` buffer; `q` there adds the commit to the plan |
| `version-control-amend` | `C` | `:vc-amend <message>`, `:amend` | Amend the last commit (the buffer starts with its message) |
| `version-control-branch-keys` | `b` | — | The branch keys, in a which-key strip |
| `version-control-switch` | `b b` | `:vc-switch` | Switch to a branch (picker). Refused, as git would refuse it, if your changes would be overwritten |
| `version-control-branch` | `b n` | `:vc-branch <name>`, `:branch` | A new branch at HEAD, and switch to it |
| `version-control-rename-branch` | `b r` | `:vc-rename <name>` | Rename the current branch |
| `version-control-delete-branch` | `b d` | `:vc-delete-branch` | Delete a branch (picker) |
| `version-control-merge` | `b m` | `:vc-merge` | Merge a branch into this one (picker). Fast-forwards when it can |
| `version-control-rebase` | `b R` | `:vc-rebase` | Rebase this branch onto another (picker) |
| `version-control-stash-keys` | `s` | — | The stash keys |
| `version-control-stash` | `s s` | `:vc-stash [message]`, `:stash` | Stash the changes (untracked files stay) |
| `version-control-stash-pop` | `s p` | `:vc-stash-pop` | Pop a stash (picker) |
| `version-control-stash-apply` | `s a` | `:vc-stash-apply` | Apply a stash, keeping it |
| `version-control-stash-drop` | `s d` | `:vc-stash-drop` | Drop a stash |
| `version-control-log-keys` | `L` | — | The history keys; each opens a picker over HEAD's history |
| `version-control-cherry-pick` | `L p` | `:vc-cherry-pick` | Cherry-pick a commit |
| `version-control-revert` | `L v` | `:vc-revert` | Revert a commit |
| `version-control-reset-soft` | `L r` | `:vc-reset-soft` | Move HEAD to a commit, keeping the index and the files |
| `version-control-reset-mixed` | `L R` | `:vc-reset-mixed` | Move HEAD to a commit and unstage, keeping the files |
| `version-control-tag` | `L t` | `:vc-tag <name>`, `:tag` | Tag a commit (picker, then the name); with a name, tags HEAD |
| `version-control-continue` | `g C` | `:vc-continue` | Continue the merge, rebase, cherry-pick or revert in progress, once its conflicts are resolved |
| `version-control-abort` | `g A` | `:vc-abort` | Abort it |
| `version-control-undo-step` | `u` | `:vc-undo-step` | Take back the last planned step |
| `version-control-remove-step` | `x` | `:vc-remove-step` | Remove the step under the cursor (in the plan) |
| `version-control-clear-plan` | `g x` | `:vc-clear-plan` | Discard the whole plan |
| `version-control-apply` | `g a` | `:vc-apply`, `:apply` | Show the git commands the plan becomes, then run them |
| `version-control-undo` | `g U` | `:vc-undo` | Put the repository back the way it was before the last apply |
| `version-control-refresh` | `r`, `g r` | `:vc-refresh` | Re-read the repository, keeping the steps that still apply |
| `version-control-git-status` | `g s` | `:vc-git-status`, `:git-status` | `git status` verbatim, in a float |
| `version-control-help` | `?` | `:vc-help`, `:vc-keys` | Every key the view binds, grouped |

**What the projection cannot know.** Hooks run when the plan is applied, not
before: a `pre-commit` hook can reject a commit or rewrite files, and the view
shows what actually happened once it re-reads the repository. A planned merge,
rebase, cherry-pick or revert is predicted with `git merge-tree`, the same
merge `git merge` runs; if git's real conflicts turn out different from the
predicted ones, the apply stops there and the view shows the real ones. A stash
that would conflict with the work tree is refused rather than predicted.

Push, pull and fetch are not part of the view.

Status-line modules: `vcs_head` (the branch HEAD will be on), `vcs_plan`
(hidden until something is planned), `vcs_worktree`, `vcs_selection`. Theme
keys live under `[vcs]`.

### Conflicts

A conflicted file — one git left behind, or one a planned merge will produce —
shows in the diff panel as **its two versions side by side, each labelled with
whose work it is** (a branch name, the commit, its author and its age) instead
of git's `<<<<<<< HEAD` / `>>>>>>> 9f2c1ab` markers. `:conflicts` (aliases
`:resolve`, `:merge-conflicts`) opens the view on the first one.

- **Which way round they are.** In a merge the left pane is your branch. In a
  **rebase or cherry-pick** git checks out the base and replays your commits
  onto it, so the left pane is *the branch you are landing on* and the right is
  *your own commit*. The panes say so in words.
- **The common ancestor** (`3`) tells a real disagreement (`30 → 60` against
  `30 → 45`) from a one-sided change. Off by default (`[conflict] show_base`).

Each side of a conflict is a **switch** — `Space` toggles the focused one, and
the merged text is whichever sides are on, in file order: take-left,
take-right, **keep both**, or **delete the section**. When every section is
answered, `Enter` adds the file's resolution to the plan and moves to the next
conflicted file; `g C` then plans continuing the operation.

While the diff panel shows a conflict these keys change meaning (everything
else is the view's):

| Command | Default Key | Alias | Description |
|---------|-------------|-------|-------------|
| `conflicts` | — | `:resolve`, `:merge-conflicts` | Open the version-control view on the first conflicted file |
| `conflict-take-side` | `Space` | `:resolve-take` | Take, or drop, the focused version (`h`/`l` choose it) |
| `conflict-take-left` | `a` | `:resolve-left` | Take only the left version |
| `conflict-take-right` | `b` | `:resolve-right` | Take only the right version |
| `conflict-take-left-all` | `A` | `:resolve-left-all` | Take the left for every **unanswered** conflict in this file |
| `conflict-take-right-all` | `B` | `:resolve-right-all` | The same, taking the right |
| `conflict-next` | `n` | `:resolve-next` | Next **unanswered** conflict (`j`/`k` walk every conflict) |
| `conflict-prev` | `N` | `:resolve-prev` | Previous unanswered conflict |
| `conflict-toggle-base` | `3` | `:resolve-base` | Show the common ancestor as a third pane |
| `conflict-edit` | `e` | `:resolve-edit` | Edit this section by hand in a `*conflict …*` buffer; `q` takes the text back as that section's answer |
| `conflict-resolve-file` | `Enter` | `:resolve-file` | Plan this file's resolution (refused while a section is unanswered) |
| `conflict-help` | — | `:resolve-help` | The key sheet |

`u` takes back the last choice (or, with none left, the last planned step).
