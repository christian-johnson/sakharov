# sakharov — personal TUI text editor

A from-scratch TUI editor in Rust, for personal use. Invoked as `sv [+N] [file]`
(`target/debug/sv` / `target/release/sv`). Helix-style selection-first modal
editing, plus views for Jupyter notebooks, tabular data (CSV/parquet/SQL via
DuckDB), and version control (changes tree + side-by-side diff + conflict
resolver, every action planned and applied at once with `:vc-apply`).

Reference docs: `docs/commands.md` (every command + key — keep in sync with
`command.rs`), `docs/themes.md`, `docs/data-layer-plan.md`,
`docs/version-control-plan.md`, `docs/merge-conflict-plan.md`.
Config defaults: `config/default.toml` (user file at
`~/.config/sakharov/config.toml`, deep-merged; loading is infallible).

## Checks (local == CI)

`./scripts/check.sh` is the one definition of "passes": clippy `-D warnings`
over all targets, then tests. CI runs `./scripts/check.sh --full` (adds the
release build); the pre-commit hook runs it bare
(`git config core.hooksPath .githooks`). Toolchain pinned in
`rust-toolchain.toml`. **No `cargo fmt`** — parts of the source are
hand-aligned; don't add it.

The `dataframe` cargo feature (default on) bundles DuckDB; building with
`--no-default-features` must keep working.

## Architecture

```
src/
  main.rs, app.rs     entry point; App struct, terminal setup, run loop (dirty-flag
                      rendering), draw_frame, flush_images
  view.rs             View enum, Chrome (status + command rows), Refusal
  source.rs           SourceId { File(canonical) | Virtual("*name*") } — buffer identity
  stash.rs            per-view state left behind on buffer switch, keyed by SourceId
  command.rs          Command enum; parse/name/palette generated from one `commands!` table
  keymap.rs, input.rs key bindings + dispatch (per-view override layers)
  exec/               execute(app, cmd) — the ONLY place App is mutated by commands
                      (buffers, scroll, text, search, lsp, doctor, pickers, notebook,
                      table, plot, sql, attach, bridge, export, format, vcs)
  buffer.rs           rope buffer, undo/redo, atomic file I/O
  motion.rs, indent.rs, fold.rs, jump.rs, selection.rs, mode.rs
  textobject.rs       `mi`/`mo` text objects (pure: rope + cursor -> char range)
  highlight.rs        tree-sitter highlighting; markdown.rs + sql_highlight.rs are
                      hand-written highlighters producing the same spans
                      (as are tex_highlight.rs and git_highlight.rs)
  theme.rs            all renderer colours (theme::active()); config/themes/*.toml
  statusline.rs       config-driven status line modules
  ui.rs, popup*.rs, render_util.rs, table_ui.rs, notebook_ui.rs, vcs_ui.rs,
  conflict_ui.rs      renderers
  lsp.rs, lsp_manager.rs   JSON-RPC client; multi-server feature routing
  notebook.rs, notebook_state.rs, compute/ (Python kernel + runner.py), kitty.rs
  table/              TableSource trait, layout (geometry), transform, summary,
                      search (cell matching), csv, duck/ (DuckDB source, connect,
                      statement gate)
  plot/               Plot data from a TableSource (mod), layout (bins, scales,
                      ticks, cursor slots, readouts — the one geometry), time
                      (date parsing/ticks); plot_ui.rs renders it
  vcs/                load → plan (projection) → derive → apply (only apply writes);
                      store (git reads, unreferenced objects), diff, tree, layout, state
  conflict/           build (from a vcs::Repo) → hunk → choice fold; never writes
  config.rs, recovery.rs, history.rs, git.rs, git_highlight.rs, clipboard.rs, spinner.rs
```

## Key invariants

**State and dispatch**
- `exec/` is the only place that mutates `App` in response to commands.
- Per-view decisions are an **exhaustive `match` on `View`** — never
  `if view == X` with an implicit else. There is no `dyn View` trait.
- Opening a file by path goes through `exec::open_path` (picks the view by
  extension). Don't call `lsp::open_file_at` from a "user picked a file" site.
- Identity is `source::SourceId`, never a bare `PathBuf`. Canonicalisation
  happens only in `source.rs`. Anything that writes goes through `as_path()`
  and handles `None`. `*…*` names are virtual (no save/LSP/recovery).
- Minibuffer messages go through `app.messages.show(...)`.

**Adding things**
- New command: row in the `commands!` table → arm in `exec::execute()` → row
  in `docs/commands.md`.
- New view: add the `view::View` variant and follow the compiler errors
  (`App::view`, `current_source_id`, `draw_frame`, `update_scroll`,
  `input::keymap_layer`, `exec::execute`, the layer's rows in `keymap::defaults`,
  `ui::status_ctx`, `StatuslineConfig::layout_for`, `stash::Stash`,
  `teardown_current_buffer`, `open_path`). Use `view::Chrome::split` for the
  bottom rows and `view::refusal(cmd)` for commands the view can't do.
- Every key (including the `g`/`z` sub-modes) is a row in `keymap::defaults`.
  Which-key popups, the vcs `key_sheet` and the palette's key labels
  are generated from the keymap — never hand-write a key into a description.
- A layer over a text buffer (notebook, cell, sql, commit, …) only binds keys
  Normal leaves free, so no editing key changes meaning there (pinned by a
  test in `keymap.rs`). Bufferless views reinterpret keys instead.
- Config values changed at runtime go through `exec::settings::replace_config`
  (`:set`, `:toggle`, the dedicated toggles, `:config-reload`); state derived
  from config at startup lives in `App::apply_config`.

**Rendering**
- Every colour comes from `theme::active()`; no colour literals in renderers.
  New coloured elements get a `Theme` field with a fallback in `theme::resolve`.
  The `"default"` theme must reproduce the classic terminal look.
- Renderer and scroll math share one geometry model per view and must agree
  row-for-row: `render_util::scan_wrap_rows`/`wrap_segments` (text),
  `nb_cell_height`/`cell_output_rows`/`OutputLimits` (notebook),
  `table::layout` (grid), `plot::layout` (plot; the cursor is clamped to its
  slots), `vcs::layout`, `conflict::layout`.
- Text the editor didn't write must be sanitised before it becomes a cell
  symbol (`render_util::sanitize_output` / `sanitize_source`,
  `table::layout::sanitize`) — raw control chars are emitted verbatim by the
  backend and corrupt the screen.
- Widths are display columns (`unicode_width`), never `str::len`. Column math
  on a buffer line goes through `render_util::display_col` / `char_at_col` /
  `scan_wrap_rows` (fast on a megabyte-long line), never a `line.char(i)` loop.
- Past `editor.large_file_mb` a buffer loses highlighting and its language
  server (`exec::edit::limit_large_buffer`).
- Renderers emit `kitty::ImageRequest`s into `app.graphics.pending`; only
  `app.rs` turns them into terminal output. Kitty and Ghostty get Unicode
  placeholder cells written during the draw (`paint_image_placeholders`: one
  upload per image, then scrolling is text); WezTerm gets per-frame placements
  from `flush_images`. Anything that clears images must also clear
  `last_placed`.
- Nothing blocking between entering the alternate screen and the first frame.

**Editing / LSP**
- Every change to `app.buffer`'s text goes through `exec::edit`
  (`insert` / `remove`, or `replaced` after swapping the whole rope): it keeps
  the highlighter's parse tree, the highlights and the LSP in step. Undo
  grouping is the caller's (`buffer.begin_edit_session()`; one per Insert
  session).
- Highlighting keeps a tree-sitter tree per buffer and re-parses
  incrementally; highlights are computed only for the lines around the screen
  (`app::refresh_highlight_window`). Folds come from the same tree.
- Diagnostics lookups key with `lsp::diagnostic_key(path)`. Notebook cells are
  addressed by `notebook::cell_virtual_path` (index-based — resync with
  `notebook_lsp_reopen` after structural edits). Markup cells are never sent
  to the LSP.
- Python LSP requires a venv (`compute::venv_python_up`); no venv → no server.

**Kernel**
- Compute sessions are owned by `App` (`ComputePool`, one per notebook) and
  only borrowed by views; never cache a handle across frames. Replies route by
  (session, request id); unknown ids are dropped.
- The runner serves requests strictly in order; don't work around a busy
  kernel.

**Data / tables**
- Tables are read-only: `app.buffer` is detached and path-less while a table
  is open; write commands are `Refusal::ReadOnly`.
- Read table data only via `Session::source()` (top of the transform stack).
  A new `Transform` variant must extend `to_sql`, `apply_local`, **and**
  `pushdown_and_local_execution_agree`.
- A windowed `TableSource` must say so (`is_windowed`); local computation over
  it is refused. Search (`find_cells`) and plotting (`scan_columns`) are pushed
  down for it; DuckDB addresses columns positionally (`positional()`), and the
  pushed-down search must agree with reading the rows (pinned by a test).
- The editor never handles credentials. `:attach` is local files, always
  `READ_ONLY`; remote data goes through the kernel bridge (`gv` / `:view`).
- All DuckDB connections go through `duck::connect` / `open_readonly`; user
  SQL passes `duck::gate::check`. The editor never runs `INSTALL`/`LOAD`.

**Version control**
- Every key in the view pushes a `plan::Step`; only `vcs/apply.rs` writes refs,
  the index or the work tree. `vcs/store.rs` may write *unreferenced objects*
  (to ask `merge-tree` about planned trees) and nothing else. Every git process
  is built by `vcs::load::git_command` (clears inherited git env).
- The projection is a `Repo`, the same type `load` returns; renderers draw
  `VcsState::repo()` and never know whether it is real or planned.
- A new `Step` variant must extend `plan::apply_step`, `derive::porcelain` (or
  be a working-tree step), **and** the projection-agrees-with-apply tests in
  `vcs/apply.rs`.
- Apply refuses if the repository changed since loading (`Fingerprint`), and
  backs up branches/HEAD/stashes as refs under `refs/sakharov/undo/<stamp>/`
  plus the index and changed files under `<git dir>/sakharov/undo/<stamp>/`.
- Shell out to `git`, not libgit2.
- Conflict regions come from our own `git merge-file --diff3` over the stage
  blobs — never parse the working file's markers. The ours/theirs inversion
  is stated only in `Operation::left_is_yours`.
- Tests for `vcs/` and `conflict/` drive real temp repositories.

## Known gaps
No split panes; no user-defined `[commands]`; table view has no pivot, no column hide/resize;
plots are snapshots (no live refresh, no export, no colour-by-group);
notebook cells assume width-1 chars and have no horizontal scroll; the
version-control view and kernel-backed tables are snapshots (refresh manually);
no push/pull/fetch, no line-level staging.
