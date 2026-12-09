use ratatui::{
    buffer::Buffer as RatBuffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::Widget,
    Frame,
};
use unicode_width::UnicodeWidthChar;

use crate::{
    app::App,
    git::GutterMark,
    highlight,
    lang::lang_to_ext,
    lsp_manager::DiagnosticSeverity,
    mode::{Mode, PromptKind},
    render_util::{
        apply_diag_underline, char_display_width, diagnostic_at, for_each_jump_label_char,
        SingleLineWidget,
    },
    theme,
};

/// Render the full UI into the frame.
pub fn render(frame: &mut Frame, app: &App) {
    let size = frame.area();
    if size.height < 3 {
        return;
    }

    // The same split every view uses — see `view::Chrome`.  `render` is only
    // reached with `size.height >= 3`, which is exactly when the split succeeds.
    let Some(chrome) = crate::view::Chrome::split(size) else { return };

    render_lines(frame, app, chrome.content);
    render_chrome(frame, app, &chrome);

    // Position the hardware cursor so the terminal blinks at the right spot.
    if let Some((cx, cy)) = cursor_screen_pos(app, chrome.content) {
        frame.set_cursor_position((cx, cy));
    }
}

/// Draw the two rows of chrome every view shares: the status line, laid out
/// with the module list this view asks for, and the command line beneath it.
///
/// Every view calls this rather than rendering the status line itself.  The
/// three call sites in `draw_frame` used to build their own `Rect`s and pass
/// their own pair of module lists, which is three chances to put the status
/// line on the wrong row and three places to update when a module is added.
pub fn render_chrome(frame: &mut Frame, app: &App, chrome: &crate::view::Chrome) {
    let layout = app.config.statusline.layout_for(app.view());
    let ctx = status_ctx(app);
    crate::statusline::render(
        frame,
        chrome.status,
        &ctx,
        &layout.left,
        &layout.right,
        &app.config.statusline.separator,
        &app.config.statusline.styles,
    );
    render_command(frame, app, chrome.command);
}

// ---------------------------------------------------------------------------
// Lines area
// ---------------------------------------------------------------------------

/// Number of visual rows a logical line occupies when soft-wrapped to `text_width` columns.
/// Returns 1 when `text_width == 0` (degenerate) or wrapping is not active.
pub(crate) fn visual_line_height(
    rope: &ropey::Rope,
    line_idx: usize,
    text_width: usize,
    tab_width: usize,
) -> usize {
    if text_width == 0 || line_idx >= rope.len_lines() {
        return 1;
    }
    // Counted through the shared wrap rule, so the height the scroll math uses,
    // the rows this renderer draws and the rows `j`/`k` step through are all the
    // same segmentation (see `render_util::scan_wrap_rows`).
    let mut rows = 0usize;
    crate::render_util::scan_wrap_rows(rope.line(line_idx), text_width, tab_width, |_| rows += 1);
    rows
}

/// A single visible screen row: either a normal line sub-row or a fold indicator.
struct VisRow {
    line_idx: usize,
    /// `Some(end)` → this row is a fold indicator hiding lines `line_idx+1..=end`.
    fold_end: Option<usize>,
    /// Which wrapped sub-row of `line_idx` this is (0 = first, always 0 without wrapping).
    sub_row: usize,
}

/// Build the list of visible screen rows, honouring folds and optional word-wrap.
fn build_vis_rows(
    fold: &crate::fold::FoldState,
    rope: &ropey::Rope,
    (scroll_row, scroll_sub): (usize, usize),
    visible_rows: usize,
    word_wrap: bool,
    text_width: usize,
    tab_width: usize,
) -> Vec<VisRow> {
    let total_lines = rope.len_lines();
    let mut rows: Vec<VisRow> = Vec::with_capacity(visible_rows);
    let mut line = scroll_row;
    // Wrapped rows of the first line that are scrolled off the top.
    let mut skip = scroll_sub;

    while rows.len() < visible_rows && line < total_lines {
        if fold.is_hidden(line) {
            line += 1;
            continue;
        }
        if let Some(fold_end) = fold.fold_end_at(line) {
            rows.push(VisRow { line_idx: line, fold_end: Some(fold_end), sub_row: 0 });
            line = fold_end + 1;
            skip = 0;
        } else {
            let height = if word_wrap && text_width > 0 {
                visual_line_height(rope, line, text_width, tab_width)
            } else {
                1
            };
            for sub in std::mem::take(&mut skip).min(height - 1)..height {
                if rows.len() >= visible_rows {
                    break;
                }
                rows.push(VisRow { line_idx: line, fold_end: None, sub_row: sub });
            }
            line += 1;
        }
    }
    rows
}

/// Gutter/text-column geometry for the plain-editor line area, computed from
/// `area_width` — shared by `render_lines` and `cursor_screen_pos` so a
/// gutter change can never desync cursor placement from what's drawn.
struct LineLayout {
    /// 1 when the git-diff mark column is shown, else 0.
    git_col: u16,
    /// 5 when line numbers are shown, else 0.
    line_num_width: u16,
    /// `git_col + line_num_width`.
    gutter_width: u16,
    /// 1 when the right diagnostic gutter is shown (there are diagnostics), else 0.
    right_gutter: u16,
    /// Display columns left for text after the gutter and the right diagnostic gutter.
    text_width: usize,
}

fn line_layout(app: &App, area_width: u16) -> LineLayout {
    // Git gutter is 1 char wide (only for regular files, not notebooks).
    let git_col: u16 = if app.config.editor.git_gutter && app.notebook.is_none() { 1 } else { 0 };
    let line_num_width: u16 = if app.config.editor.line_numbers { 5 } else { 0 };
    let gutter_width: u16 = git_col + line_num_width;
    // 1-column right diagnostic gutter (only when there are diagnostics).
    let has_diags = !app.diag_by_line.is_empty();
    let right_gutter: u16 = if has_diags { 1 } else { 0 };
    let text_width = area_width.saturating_sub(gutter_width + right_gutter) as usize;
    LineLayout { git_col, line_num_width, gutter_width, right_gutter, text_width }
}

/// Display columns available to text in the plain editor at the current
/// terminal width — the width lines are soft-wrapped to.
///
/// The scroll math and visual (`j`/`k`) motion both ask for it here rather than
/// recomputing the gutters, so a gutter change can't leave them wrapping at a
/// different width than the renderer draws.
pub(crate) fn text_width(app: &App) -> usize {
    line_layout(app, app.viewport_width as u16).text_width
}

/// Row starts of wrapped line `line_idx`, kept in `cache` across that line's
/// rows so a long line is scanned once per frame, not once per row.
fn cached_wrap_starts<'c>(
    cache: &'c mut Option<(usize, Vec<usize>)>,
    line_idx: usize,
    line: ropey::RopeSlice<'_>,
    text_width: usize,
    tab_width: usize,
) -> &'c [usize] {
    if cache.as_ref().map(|(l, _)| *l) != Some(line_idx) {
        *cache = Some((line_idx, crate::render_util::wrap_row_starts(line, text_width, tab_width)));
    }
    &cache.as_ref().expect("just filled").1
}

/// Buffer char ranges the text view shows, one per screen row (a fold's
/// summary row counts as its first line's row), from the renderer's geometry.
pub(crate) fn visible_char_ranges(app: &App) -> Vec<std::ops::Range<usize>> {
    let text_width = text_width(app);
    let tab_width = app.config.editor.tab_width;
    let word_wrap = app.config.editor.word_wrap;
    let rope = &app.buffer.rope;
    let rows = build_vis_rows(
        &app.fold, rope, (app.scroll_row, app.scroll_sub), app.viewport_height,
        word_wrap, text_width, tab_width,
    );
    let mut wrap_starts: Option<(usize, Vec<usize>)> = None;
    rows.iter()
        .map(|row| {
            let line = rope.line(row.line_idx);
            let base = rope.line_to_char(row.line_idx);
            let len = line.len_chars();
            let (start, end) = if word_wrap && row.fold_end.is_none() {
                let starts =
                    cached_wrap_starts(&mut wrap_starts, row.line_idx, line, text_width, tab_width);
                let start = starts.get(row.sub_row).copied().unwrap_or(len);
                (start, starts.get(row.sub_row + 1).copied().unwrap_or(len))
            } else {
                let at = |col| crate::render_util::char_at_col(line, col, tab_width).0;
                let scroll = if word_wrap { 0 } else { app.scroll_col };
                (at(scroll), (at(scroll + text_width) + 1).min(len))
            };
            base + start..base + end
        })
        .collect()
}

/// Gutter mark (right-edge glyph and colour) for a line's worst diagnostic:
/// errors, then warnings; info and hints don't mark the gutter.
fn line_diag_mark(line_diags: &[(usize, usize, DiagnosticSeverity)], th: &theme::Theme) -> Option<(char, Color)> {
    if line_diags.iter().any(|(_, _, s)| *s == DiagnosticSeverity::Error) {
        Some(('●', th.error))
    } else if line_diags.iter().any(|(_, _, s)| *s == DiagnosticSeverity::Warning) {
        Some(('◆', th.warning))
    } else {
        None
    }
}

fn render_lines(frame: &mut Frame, app: &App, area: Rect) {
    let th = theme::active();
    let LineLayout { git_col, line_num_width, gutter_width, right_gutter, text_width } =
        line_layout(app, area.width);
    let visible_rows = area.height as usize;
    let word_wrap = app.config.editor.word_wrap;

    let diag_by_line = &app.diag_by_line;

    let rope = &app.buffer.rope;
    let total_lines = rope.len_lines();
    let scroll_row = app.scroll_row;
    let tab_width = app.config.editor.tab_width;

    let spans = &app.highlight_spans;
    let search_on = !app.search.matches.is_empty();
    let jumping = matches!(app.mode, crate::mode::Mode::Jump { .. });

    let sel_start = app.selection.start();
    let sel_end = app.selection.end();
    let cursor_pos = app.selection.head;
    let cursor_line = rope.char_to_line(cursor_pos.min(rope.len_chars()));

    // Build the fold+wrap-aware list of visible rows.
    let vis_rows = build_vis_rows(
        &app.fold, rope, (scroll_row, app.scroll_sub), visible_rows,
        word_wrap, text_width, tab_width,
    );

    let mut cells: Vec<(char, Style)> = Vec::with_capacity(text_width + 8);
    let mut first_cell: Vec<usize> = Vec::with_capacity(text_width + 8);
    // Row starts of the wrapped line being drawn, kept across its rows.
    let mut wrap_starts: Option<(usize, Vec<usize>)> = None;

    for (row, vis) in vis_rows.iter().enumerate() {
        let line_idx = vis.line_idx;
        let fold_end_opt = vis.fold_end;
        let sub_row = vis.sub_row;
        let is_continuation = sub_row > 0;

        let y = area.top() + row as u16;

        // --- Gutter ---
        if gutter_width > 0 {
            let mut gx = area.left();
            let buf = frame.buffer_mut();

            // Git mark column (1 char).
            if git_col > 0 {
                let arrow_style = Style::default().fg(th.accent);
                if fold_end_opt.is_some() {
                    buf[(gx, y)].set_char('▶').set_style(arrow_style);
                } else if is_continuation {
                    // Wrap continuation: blank git column.
                    buf[(gx, y)].set_char(' ').set_style(Style::default().fg(th.line_numbers));
                } else {
                    let (mark_ch, mark_color) = match app.git_diff.get(&line_idx) {
                        Some(GutterMark::Added)    => ('+', th.git_added),
                        Some(GutterMark::Modified) => ('~', th.git_modified),
                        None                       => (' ', th.line_numbers),
                    };
                    buf[(gx, y)]
                        .set_char(mark_ch)
                        .set_style(Style::default().fg(mark_color));
                }
                gx += 1;
            }

            // Line number column (5 chars), tinted by the line's worst diagnostic.
            if line_num_width > 0 && line_idx < total_lines {
                let num_style = match diag_by_line.get(&line_idx).and_then(|d| line_diag_mark(d, &th)) {
                    Some((_, color)) if !is_continuation => Style::default().fg(color).add_modifier(Modifier::BOLD),
                    _ => Style::default().fg(th.line_numbers),
                };
                if is_continuation {
                    // Wrap continuation: blank line number area.
                    for _ in 0..line_num_width {
                        if gx >= area.left() + gutter_width { break; }
                        buf[(gx, y)].set_char(' ').set_style(num_style);
                        gx += 1;
                    }
                } else {
                    let line_num_str = if app.config.editor.relative_line_numbers {
                        if line_idx == cursor_line {
                            format!("{:4} ", line_idx + 1)
                        } else {
                            let dist = (line_idx as isize - cursor_line as isize).unsigned_abs();
                            format!("{:4} ", dist)
                        }
                    } else {
                        format!("{:4} ", line_idx + 1)
                    };

                    if fold_end_opt.is_some() && git_col == 0 && line_num_width >= 2 {
                        let arrow_style = Style::default().fg(th.accent);
                        buf[(gx, y)].set_char('▶').set_style(arrow_style);
                        gx += 1;
                        for c in line_num_str.chars().skip(1) {
                            if gx >= area.left() + gutter_width { break; }
                            buf[(gx, y)].set_char(c).set_style(num_style);
                            gx += 1;
                        }
                    } else {
                        for c in line_num_str.chars() {
                            if gx >= area.left() + gutter_width { break; }
                            buf[(gx, y)].set_char(c).set_style(num_style);
                            gx += 1;
                        }
                    }
                }
            } else if line_num_width > 0 {
                let num_style = Style::default().fg(th.line_numbers);
                for _ in 0..line_num_width {
                    if gx >= area.left() + gutter_width { break; }
                    buf[(gx, y)].set_char(' ').set_style(num_style);
                    gx += 1;
                }
            }
        }

        // --- Text content ---
        let text_area = Rect {
            x: area.left() + gutter_width,
            y,
            width: area.width.saturating_sub(gutter_width),
            height: 1,
        };

        if line_idx >= total_lines {
            frame.render_widget(EmptyLineWidget, text_area);
            continue;
        }

        let line_start_char = rope.line_to_char(line_idx);
        let line_str = rope.line(line_idx);
        let line_len = line_str.len_chars();

        // When this row is a fold indicator, reserve space for the fold badge.
        let fold_badge: Option<String> = fold_end_opt.map(|end| {
            let hidden = end - line_idx;
            format!("  ▶ {} lines", hidden)
        });
        let badge_len = fold_badge.as_ref().map(|b| b.chars().count()).unwrap_or(0);
        let content_width = text_width.saturating_sub(badge_len);

        // Where this row starts drawing: the wrap rule's row start (columns
        // counted from the row), or the first char the horizontal scroll
        // reaches (columns counted from the line). The visible window is
        // [effective_skip, effective_skip + content_width).
        let (row_start, mut col_offset, effective_skip, row_end) = if word_wrap {
            let starts =
                cached_wrap_starts(&mut wrap_starts, line_idx, line_str, text_width, tab_width);
            let start = starts.get(sub_row).copied().unwrap_or(line_len);
            (start, 0, 0, starts.get(sub_row + 1).copied().unwrap_or(line_len))
        } else {
            let (start, col) = crate::render_util::char_at_col(line_str, app.scroll_col, tab_width);
            (start, col, app.scroll_col, line_len)
        };

        cells.clear();
        // `cells` index of each drawn char's first cell, by char offset from `row_start`.
        first_cell.clear();

        for (char_off, c) in (row_start..row_end).zip(line_str.chars_at(row_start)) {
            let char_idx = line_start_char + char_off;

            if c == '\n' || c == '\r' {
                if char_idx == cursor_pos && col_offset >= effective_skip && col_offset < effective_skip + content_width {
                    cells.push((' ', theme::cursor_style(&app.mode)));
                }
                break;
            }

            let w = char_display_width(c, col_offset, tab_width);

            // Stop characters that start at or past the visible window's right edge.
            if col_offset >= effective_skip + content_width {
                break;
            }

            // Jump mode drops syntax colour so the labels stand out.
            let base_style = if jumping { Style::default() } else { highlight::style_at(spans, char_idx) };

            let style = if char_idx == cursor_pos {
                theme::cursor_style(&app.mode)
            } else if char_idx >= sel_start && char_idx <= sel_end && sel_start != sel_end {
                theme::selection_style()
            } else if search_on && app.search.is_match(rope, char_idx) {
                theme::search_match_style()
            } else {
                base_style
            };

            // Diagnostic underline.
            let char_off_diag = char_idx - line_start_char;
            let style = if let Some(line_diags) = diag_by_line.get(&line_idx) {
                apply_diag_underline(
                    style,
                    line_diags
                        .iter()
                        .filter(|(cs, ce, _)| char_off_diag >= *cs && char_off_diag < *ce)
                        .map(|(_, _, sev)| sev),
                )
            } else {
                style
            };

            first_cell.push(cells.len());
            if c == '\t' {
                // Render only the portion of the tab that falls in the visible window.
                let tab_end = col_offset + w;
                let render_start = col_offset.max(effective_skip);
                let render_end = tab_end.min(effective_skip + content_width);
                for _ in render_start..render_end {
                    cells.push((' ', style));
                }
                col_offset = tab_end;
            } else {
                cells.push((crate::render_util::cell_char(c), style));
                col_offset += w;
            }
        }

        // Append fold badge when this row is a fold indicator.
        if let Some(ref badge) = fold_badge {
            let arrow_style = Style::default().fg(th.accent);
            let count_style = Style::default().fg(th.dim);
            for (i, c) in badge.chars().enumerate() {
                let style = if i < 4 { arrow_style } else { count_style };
                cells.push((c, style));
            }
        } else if jumping {
            // Jump label overlay, on every wrapped row of a (non-fold) line:
            // each row paints the labels whose char it drew.
            for_each_jump_label_char(
                &app.jump.labels,
                &app.jump.typed,
                line_start_char,
                line_len,
                |char_off, lc, style| {
                    let drawn = char_off.checked_sub(row_start).and_then(|i| first_cell.get(i));
                    if let Some(&idx) = drawn.filter(|&&idx| idx < cells.len()) {
                        cells[idx] = (lc, style);
                    }
                },
            );
        }

        let line_widget = LineWidget { cells: &cells };
        frame.render_widget(line_widget, text_area);

        // Right diagnostic gutter marker (only on non-fold, non-continuation rows).
        if right_gutter > 0 && line_idx < total_lines && fold_end_opt.is_none() && !is_continuation {
            let rx = area.right() - 1;
            let buf = frame.buffer_mut();
            match diag_by_line.get(&line_idx).and_then(|d| line_diag_mark(d, &th)) {
                Some((ch, color)) => {
                    buf[(rx, y)].set_char(ch).set_style(Style::default().fg(color));
                }
                None => {
                    buf[(rx, y)].set_char(' ').set_style(Style::default());
                }
            }
        }
    }
}

/// Compute the terminal (col, row) of the cursor for `frame.set_cursor_position`.
/// Returns None if the cursor is scrolled off screen or inside a hidden fold.
pub fn cursor_screen_pos(app: &App, lines_area: Rect) -> Option<(u16, u16)> {
    let LineLayout { gutter_width, text_width, .. } = line_layout(app, lines_area.width);

    let rope = &app.buffer.rope;
    if rope.len_chars() == 0 {
        return Some((lines_area.left() + gutter_width, lines_area.top()));
    }

    let head = app.selection.head.min(rope.len_chars());
    let line_idx = rope.char_to_line(head);

    // Cursor must not be inside a hidden fold region.
    if app.fold.is_hidden(line_idx) {
        return None;
    }

    let total_lines = rope.len_lines();
    let word_wrap = app.config.editor.word_wrap;
    let tab_width = app.config.editor.tab_width;

    let line_start = rope.line_to_char(line_idx);
    let line_str = rope.line(line_idx);
    let cursor_off = head - line_start;

    if word_wrap && text_width > 0 {
        // With wrapping: find the screen row by walking the visible entry list.
        let vis_rows = build_vis_rows(
            &app.fold, rope, (app.scroll_row, app.scroll_sub), lines_area.height as usize,
            true, text_width, tab_width,
        );
        // Which wrapped row the cursor is on comes from the shared wrap rule,
        // not from dividing the display column: `j`/`k` step through the rows
        // that rule produces, so anything else could draw the cursor on a row
        // it cannot be moved to.
        let starts =
            crate::render_util::wrap_row_starts(line_str, text_width, tab_width);
        let cursor_sub_row = starts.iter().rposition(|&s| cursor_off >= s).unwrap_or(0);
        let row_start = starts[cursor_sub_row];
        let col_in_sub_row = crate::render_util::display_col(
            line_str.slice(row_start..),
            cursor_off - row_start,
            tab_width,
        );

        let screen_row = vis_rows.iter().position(|v| {
            v.line_idx == line_idx && v.fold_end.is_none() && v.sub_row == cursor_sub_row
        })?;

        let screen_x = lines_area.left() + gutter_width + col_in_sub_row as u16;
        let screen_y = lines_area.top() + screen_row as u16;
        Some((screen_x, screen_y))
    } else {
        // Without wrapping: use fold-aware entry list.
        let entries = app.fold.visible_entries(app.scroll_row, lines_area.height as usize, total_lines);
        let screen_row = entries.iter().position(|&(l, _)| l == line_idx)?;

        let total_col = crate::render_util::display_col(line_str, cursor_off, tab_width);
        let text_col = total_col.saturating_sub(app.scroll_col);
        if text_col >= text_width {
            return None;
        }

        let screen_x = lines_area.left() + gutter_width + text_col as u16;
        let screen_y = lines_area.top() + screen_row as u16;
        Some((screen_x, screen_y))
    }
}

// ---------------------------------------------------------------------------
// Status bar
// ---------------------------------------------------------------------------

/// 0-based (line, char-column) of the cursor in `app.buffer.rope` — in the
/// notebook view this is the focused cell's text, same as everywhere else in
/// this module that reads cursor position off `app.buffer`.
fn cursor_line_col(app: &App) -> (usize, usize) {
    let rope = &app.buffer.rope;
    let cursor_pos = app.selection.head.min(rope.len_chars());
    let line_idx = if rope.len_chars() == 0 { 0 } else { rope.char_to_line(cursor_pos) };
    let line_start = if rope.len_chars() == 0 { 0 } else { rope.line_to_char(line_idx) };
    (line_idx, cursor_pos.saturating_sub(line_start))
}

/// The diagnostic (if any) covering the cursor position in the document
/// currently being edited — the plain buffer, or the focused notebook cell's
/// source. `None` while browsing notebook output (the cursor there isn't over
/// source text) or when nothing at the cursor has a diagnostic.
fn diagnostic_at_cursor(app: &App) -> Option<&crate::lsp_manager::Diagnostic> {
    let key = if let Some((nb, state)) = app.notebook.as_ref() {
        if state.output_row.is_some() {
            return None;
        }
        let vpath = crate::notebook::cell_virtual_path(
            &nb.path,
            &nb.metadata.kernel_language,
            state.focused_cell,
        );
        crate::lsp::diagnostic_key(&vpath)
    } else {
        crate::lsp::diagnostic_key(app.buffer.path.as_ref()?)
    };
    let diags = app.lsp.diagnostics.get(&key)?;
    let (line, col) = cursor_line_col(app);
    diagnostic_at(diags, line, col)
}

/// The status line's view of an open notebook: the filename with cell context,
/// the modified flag, the cell counter and the kernel chip — plus the
/// diagnostics summed across every cell, which is why the counters are `&mut`.
fn notebook_status(
    app: &App,
    diag_errors: &mut usize,
    diag_warnings: &mut usize,
) -> (String, bool, Option<(usize, usize)>, Option<crate::statusline::KernelView>) {
    let Some((nb, state)) = app.notebook.as_ref() else {
        return (app.buffer.display_name(), app.buffer.modified, None, None);
    };
    let nb_name = nb.path.file_stem().and_then(|s| s.to_str()).unwrap_or("notebook");
    let ext = lang_to_ext(&nb.metadata.kernel_language);
    let filename = format!("{nb_name}  ·  cell [{}].{ext}", state.focused_cell + 1);

    // Diagnostics are reported per virtual cell path; sum across them all.
    // Resolving a key touches the filesystem, so one is resolved and the rest
    // recognised by its shape rather than one resolved per cell, every frame.
    let first = crate::notebook::cell_virtual_path(&nb.path, &nb.metadata.kernel_language, 0);
    let first = crate::lsp::diagnostic_key(&first);
    let suffix = format!(".{ext}");
    if let Some(prefix) = first.strip_suffix(&format!("0{suffix}")) {
        for key in app.lsp.diagnostics.keys() {
            let cell = key
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(&suffix))
                .and_then(|idx| idx.parse::<usize>().ok());
            if cell.is_some_and(|idx| idx < nb.cells.len()) {
                count_diagnostics(app, key, diag_errors, diag_warnings);
            }
        }
    }

    // The chip shows *this notebook's* kernel — one per notebook, so another
    // notebook's busy kernel must not read as this one's.
    let kernel = Some(match crate::exec::notebook::notebook_session(app).map(|c| c.status()) {
        Some(crate::compute::KernelStatus::Starting) => crate::statusline::KernelView::Starting,
        Some(crate::compute::KernelStatus::Idle) => crate::statusline::KernelView::Idle,
        Some(crate::compute::KernelStatus::Busy) => crate::statusline::KernelView::Busy,
        Some(crate::compute::KernelStatus::Dead) => crate::statusline::KernelView::Dead,
        None => crate::statusline::KernelView::None,
    });
    (
        filename,
        nb.modified,
        Some((state.focused_cell + 1, nb.cells.len().max(1))),
        kernel,
    )
}

/// Add the error/warning counts published for `key` to the running totals.
fn count_diagnostics(app: &App, key: &str, errors: &mut usize, warnings: &mut usize) {
    if let Some(diags) = app.lsp.diagnostics.get(key) {
        *errors += diags.iter().filter(|d| d.severity == DiagnosticSeverity::Error).count();
        *warnings += diags.iter().filter(|d| d.severity == DiagnosticSeverity::Warning).count();
    }
}

/// Build the status-line [`Ctx`](crate::statusline::Ctx) from the current app
/// state. Shared by the plain editor / focused-cell overlay (this module) and
/// the multi-cell notebook view (`app::run_loop`); only the chosen module
/// *layout* differs between those call sites, not the data.
///
/// Position fields are always read from `app.buffer.rope` — in the notebook view
/// the focused cell's text lives there too. When a notebook is open, the
/// filename gains cell context and diagnostics are summed across every cell.
pub fn status_ctx(app: &App) -> crate::statusline::Ctx {
    let rope = &app.buffer.rope;
    let (line_idx, col0) = cursor_line_col(app);
    let col = col0 + 1;
    let total_lines = rope.len_lines().max(1);
    let scroll_pct = (line_idx * 100) / total_lines;

    let (mut diag_errors, mut diag_warnings) = (0usize, 0usize);

    // How the status line names what is open.  Exhaustive on the view (see
    // `crate::view`): a view whose buffer is detached has no filename to fall
    // back on, so one that skipped this would read "[No Name]" over a full
    // screen of its own content.
    let (filename, modified, cell, kernel) = match app.view() {
        // The view's buffer is detached: the name comes from the repository
        // it is showing, and it is never "modified" — a plan is not an edit to
        // a file, and nothing here is saved with `:w`.
        crate::view::View::Vcs => {
            let name = app
                .vcs
                .as_ref()
                .and_then(|s| s.root.file_name())
                .map_or_else(|| "git".to_string(), |n| n.to_string_lossy().into_owned());
            (name, false, None, None)
        }

        // Named like any computed view: `*plot sales by day*`.
        crate::view::View::Plot => match app.plot.as_ref() {
            Some(session) => (session.id.label().to_string(), false, None, None),
            None => (app.buffer.display_name(), false, None, None),
        },

        crate::view::View::Table => match app.table.as_ref() {
            // The grid's buffer is detached and has no path, so the name comes
            // from the session.  Read-only, hence never modified.
            Some(session) => (session.display_name(), false, None, None),
            None => (app.buffer.display_name(), false, None, None),
        },

        crate::view::View::Notebook => {
            notebook_status(app, &mut diag_errors, &mut diag_warnings)
        }

        // A table still parsing on the background thread has already detached
        // the buffer, so name the file being loaded rather than showing
        // "[No Name]" over an empty screen (the `spinner` module animates
        // alongside it).
        crate::view::View::Text => match app.table_load_name() {
            Some(name) => (format!("{name}  ·  loading"), false, None, None),
            None => {
                if let Some(ref path) = app.buffer.path {
                    count_diagnostics(
                        app,
                        &crate::lsp::diagnostic_key(path),
                        &mut diag_errors,
                        &mut diag_warnings,
                    );
                }
                (app.buffer.display_name(), app.buffer.modified, None, None)
            }
        },
    };

    crate::statusline::Ctx {
        mode_label: app.mode.label().to_string(),
        mode_color: theme::mode_color(&app.mode),
        filename,
        modified,
        branch: app.git_branch.clone(),
        diag_errors,
        diag_warnings,
        line: line_idx + 1,
        col,
        scroll_pct,
        spinner: app.spinner.glyph(),
        cell,
        kernel,
        vcs: app.vcs.as_ref().map(|s| crate::statusline::VcsView {
            head: s.repo().head_label(),
            detached: s.repo().head.branch.is_none() && s.repo().head.commit.is_some(),
            planned: s.plan.len(),
            work: s.counts(),
            selection: crate::vcs_ui::describe_selection(s),
        }),
        table: app.table.as_ref().map(|s| {
            let st = &s.state;
            let cols = s.source().columns();
            crate::statusline::TableView {
                row: (st.cursor_row + 1, s.source().loaded_rows()),
                col: (st.cursor_col + 1, cols.len()),
                col_name: cols
                    .get(st.cursor_col)
                    .map(|c| c.name.clone())
                    .unwrap_or_default(),
                transforms: s.transforms().iter().map(|t| t.label(cols)).collect(),
            }
        }),
    }
}

// ---------------------------------------------------------------------------
// Command/message line
// ---------------------------------------------------------------------------

/// Render the command/message/prompt line (bottom row).  Shared by the plain
/// editor, the notebook view, and the splash screen.
pub fn render_command(frame: &mut Frame, app: &App, area: Rect) {
    let (text, style) = match &app.mode {
        Mode::Jump { .. } => (
            if app.jump.typed.is_empty() {
                "Jump: type label chars...".to_string()
            } else {
                format!("Jump: {}_", app.jump.typed)
            },
            Style::default(),
        ),
        Mode::Command => (format!(":{}", app.command_buf), Style::default()),
        Mode::Prompt { kind } => {
            let label = match kind {
                PromptKind::NewFile => "New file".to_string(),
                PromptKind::NewNotebook => "New notebook".to_string(),
                PromptKind::TableFilter => "Filter (> 100 · = oslo · ~ osl · null)".to_string(),
                PromptKind::TableGroupBy => "Aggregate (sum qty, mean price)".to_string(),
                PromptKind::PlotAgainst(kind) => {
                    let (verb, hint) = match kind {
                        Some(crate::plot::PairKind::Scatter) => ("Scatter", "x column"),
                        Some(crate::plot::PairKind::Line) => ("Line plot of", "x column"),
                        None => ("Plot", "[scatter|line] x column"),
                    };
                    match app.table.as_ref().and_then(|s| s.cursor_column_name()) {
                        Some(y) => format!("{verb} {y} against ({hint})"),
                        None => format!("{verb} against ({hint})"),
                    }
                }
                // The prompt is also where bare `:attach` used to answer "what
                // is attached?", so it still answers it.
                PromptKind::Attach if !app.attachments.is_empty() => format!(
                    "Attach read-only, path [as alias] (attached: {})",
                    app.attachments.iter().map(|a| a.alias.as_str())
                        .collect::<Vec<_>>().join(", ")
                ),
                PromptKind::Attach => "Attach database, read-only (path [as alias])".to_string(),
                PromptKind::VcsBranch => "New branch here, named".to_string(),
                PromptKind::VcsRenameBranch => match app.vcs.as_ref().and_then(|s| s.repo().head.branch.clone()) {
                    Some(branch) => format!("Rename {branch} to"),
                    None => "Rename the branch to".to_string(),
                },
                PromptKind::VcsStash => "Stash message (optional)".to_string(),
                PromptKind::VcsTag => match app.vcs.as_ref().and_then(|s| s.tag_target.as_ref()) {
                    Some(target) => format!("Tag {} as", target.name()),
                    None => "Tag name".to_string(),
                },
            };
            (format!("{label}: {}_", app.command_buf), Style::default())
        }
        Mode::Search { forward } => {
            let prefix = if *forward { '/' } else { '?' };
            let count = app.search.matches.len();
            let grid = match app.view() {
                crate::view::View::Table => app.table.as_ref(),
                crate::view::View::Text
                | crate::view::View::Notebook
                | crate::view::View::Plot
                | crate::view::View::Vcs => None,
            };
            let text = if app.search.query.is_empty() {
                format!("{prefix}")
            } else if let Some(session) = grid {
                // The grid counts cells; a windowed source hasn't searched yet.
                let at = (session.state.cursor_row, session.state.cursor_col);
                let status = match &session.search {
                    _ if session.source().is_windowed() => "Enter searches every row".to_string(),
                    Some(s) => match s.hits.cells.binary_search(&at) {
                        Ok(i) => format!("{}/{}", i + 1, s.hits.count_label()),
                        Err(_) => "no matches".to_string(),
                    },
                    None => "no matches".to_string(),
                };
                format!("{prefix}{} [{status}]", app.search.query)
            } else if count == 0 {
                format!("{prefix}{} [no matches]", app.search.query)
            } else {
                format!(
                    "{prefix}{} [{}/{}]",
                    app.search.query,
                    app.search.current + 1,
                    count,
                )
            };
            (text, Style::default())
        }
        // A transient message wins; then the diagnostic under the cursor (colored
        // by severity), skipped in Insert mode since signature help owns that
        // slot there; otherwise the active call signature.
        _ => {
            if let Some(msg) = app.messages.current() {
                (msg.to_owned(), Style::default())
            } else if !matches!(app.mode, Mode::Insert) {
                match diagnostic_at_cursor(app) {
                    Some(diag) => {
                        let th = theme::active();
                        let color = match diag.severity {
                            DiagnosticSeverity::Error => th.error,
                            DiagnosticSeverity::Warning => th.warning,
                            _ => th.info,
                        };
                        (diag.message.clone(), Style::default().fg(color))
                    }
                    None => (
                        app.signature.text.clone().unwrap_or_default(),
                        Style::default(),
                    ),
                }
            } else {
                (
                    app.signature.text.clone().unwrap_or_default(),
                    Style::default(),
                )
            }
        }
    };
    let cmd_widget = SingleLineWidget { text, style };
    frame.render_widget(cmd_widget, area);
}

// ---------------------------------------------------------------------------
// Custom widgets
// ---------------------------------------------------------------------------


struct EmptyLineWidget;

impl Widget for EmptyLineWidget {
    fn render(self, _area: Rect, _buf: &mut RatBuffer) {}
}

struct LineWidget<'a> {
    cells: &'a [(char, Style)],
}

impl Widget for LineWidget<'_> {
    fn render(self, area: Rect, buf: &mut RatBuffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let mut x = area.left();
        for (c, style) in self.cells {
            if x >= area.right() {
                break;
            }
            let w = c.width().unwrap_or(1) as u16;
            buf[(x, area.top())].set_char(*c).set_style(*style);
            x += w;
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    /// A minified file is one enormous line. Drawing it with the cursor at its
    /// end must cost what the screen shows, not what the line holds.
    #[test]
    fn a_huge_single_line_draws_quickly_and_shows_its_tail() {
        for wrap in [false, true] {
            let mut app = App::new(None, crate::config::Config::load());
            app.config.editor.word_wrap = wrap;
            app.config.editor.line_numbers = false;
            app.config.editor.git_gutter = false;
            app.viewport_width = 40;
            app.viewport_height = 10;
            let line = "0123456789".repeat(200_000) + "END";
            app.buffer.rope = ropey::Rope::from_str(&line);
            app.selection = crate::selection::Selection::point(line.len() - 1);
            let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();

            let started = std::time::Instant::now();
            crate::exec::update_scroll(&mut app);
            terminal.draw(|f| render(f, &app)).unwrap();
            let cursor = cursor_screen_pos(&app, Rect::new(0, 0, 40, 10));
            let elapsed = started.elapsed();

            let buf = terminal.backend().buffer();
            let rows: Vec<String> =
                (0..10).map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect()).collect();
            assert!(rows.iter().any(|r| r.contains("END")), "wrap={wrap}: tail not drawn: {rows:?}");
            assert!(cursor.is_some(), "wrap={wrap}: cursor off screen");
            assert!(elapsed < std::time::Duration::from_millis(250), "wrap={wrap}: took {elapsed:?}");
        }
    }

    fn draw(app: &App, width: u16, height: u16) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        terminal
    }

    /// A control char stored as a cell symbol is written to the terminal raw.
    #[test]
    fn control_characters_in_a_file_never_reach_the_terminal() {
        let mut app = App::new(None, crate::config::Config::load());
        app.buffer.rope = ropey::Rope::from_str("a\u{1b}[31mb\u{7}c\n");
        let terminal = draw(&app, 30, 5);
        let buf = terminal.backend().buffer();
        for x in 0..30 {
            assert!(!buf[(x, 0)].symbol().contains(char::is_control));
        }
    }

    #[test]
    fn search_matches_are_highlighted_until_the_text_changes() {
        let mut app = App::new(None, crate::config::Config::load());
        app.config.editor.line_numbers = false;
        app.config.editor.git_gutter = false;
        app.buffer.rope = ropey::Rope::from_str("x foo y foo\n");
        app.search.query = "foo".into();
        crate::exec::execute(&mut app, &crate::command::Command::SearchNext);
        let matched = theme::search_match_style().bg;

        let terminal = draw(&app, 30, 5);
        let buf = terminal.backend().buffer();
        assert_eq!(buf[(9, 0)].style().bg, matched, "the second match");
        assert_ne!(buf[(1, 0)].style().bg, matched);

        // Match positions describe the old text; an edit stops drawing them.
        crate::exec::edit::insert(&mut app, 0, "zz");
        let terminal = draw(&app, 30, 5);
        assert_ne!(terminal.backend().buffer()[(11, 0)].style().bg, matched);
    }

    /// `gw` labels every word on screen — including the ones on the wrapped
    /// rows of a long line, which used to get none.
    #[test]
    fn jump_labels_reach_the_wrapped_rows_of_a_line() {
        let mut app = App::new(None, crate::config::Config::load());
        app.config.editor.word_wrap = true;
        app.config.editor.line_numbers = false;
        app.config.editor.git_gutter = false;
        app.viewport_width = 12;
        app.viewport_height = 6;
        // Rows: "aaaa bbbb cc" / "cc dddd eeee" / " ffff".
        app.buffer.rope = ropey::Rope::from_str("aaaa bbbb cccc dddd eeee ffff");
        crate::exec::execute(&mut app, &crate::command::Command::EnterJumpMode);
        let label_of = |pos: usize| {
            let (_, label) = app.jump.labels.iter().find(|(p, _)| *p == pos).expect("labelled");
            label.clone()
        };

        let mut terminal = Terminal::new(TestBackend::new(12, 8)).unwrap();
        terminal.draw(|f| render(f, &app)).unwrap();
        let buf = terminal.backend().buffer();
        let at = |x: u16, y: u16| format!("{}{}", buf[(x, y)].symbol(), buf[(x + 1, y)].symbol());

        assert_eq!(at(5, 0), label_of(5), "bbbb, first row");
        assert_eq!(at(3, 1), label_of(15), "dddd, second row");
        assert_eq!(at(1, 2), label_of(25), "ffff, third row");
    }

    /// Line numbers take the colour of their line's worst diagnostic, so the
    /// severity shows even where the terminal drops underline colours.
    #[test]
    fn line_numbers_are_coloured_by_their_lines_worst_diagnostic() {
        let mut app = App::new(None, crate::config::Config::load());
        app.config.editor.git_gutter = false;
        app.buffer.rope = ropey::Rope::from_str("bad
meh
fine
");
        app.diag_by_line.insert(0, vec![(0, 1, DiagnosticSeverity::Warning), (1, 2, DiagnosticSeverity::Error)]);
        app.diag_by_line.insert(1, vec![(0, 3, DiagnosticSeverity::Warning)]);
        let th = theme::active();

        let terminal = draw(&app, 30, 6);
        let buf = terminal.backend().buffer();

        assert_eq!(buf[(3, 0)].style().fg, Some(th.error));
        assert_eq!(buf[(3, 1)].style().fg, Some(th.warning));
        assert_eq!(buf[(3, 2)].style().fg, Some(th.line_numbers));
    }
}
