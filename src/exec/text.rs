use crate::{app::App, indent, mode::Mode, selection::Selection};

pub(super) fn delete_selection(app: &mut App) {
    let start = app.selection.start();
    let end = app.selection.end();
    let del_end = (end + 1).min(app.buffer.rope.len_chars());
    let text = app.buffer.rope.slice(start..del_end).to_string();
    app.clipboard = text.clone();
    crate::clipboard::write(&text);
    app.buffer.begin_edit_session();
    super::edit::remove(app, start, del_end);
    let new_pos = start.min(app.buffer.rope.len_chars());
    app.selection = Selection::point(new_pos);
    super::update_scroll(app);
}

pub(super) fn yank_selection(app: &mut App) {
    let start = app.selection.start();
    let end = (app.selection.end() + 1).min(app.buffer.rope.len_chars());
    let text = app.buffer.rope.slice(start..end).to_string();
    app.clipboard = text.clone();
    crate::clipboard::write(&text);
    app.messages.show(format!("Yanked {} chars", end - start));
}

/// Paste after the cursor. Text ending in a newline (a cut line, or a cut
/// that ran to the end of its line) goes on the line below instead.
pub(super) fn paste_after(app: &mut App) {
    let Some(text) = take_paste_text(app) else { return };
    let rope = &app.buffer.rope;
    let len = rope.len_chars();
    let linewise = text.ends_with('\n') && len > 0;
    let (pos, text, cursor) = if linewise {
        let next_line = rope.char_to_line(app.selection.head.min(len)) + 1;
        if next_line < rope.len_lines() {
            let pos = rope.line_to_char(next_line);
            (pos, text, pos)
        } else {
            // Last line has no newline of its own: lend it ours.
            (len, format!("\n{}", &text[..text.len() - 1]), len + 1)
        }
    } else {
        let pos = if len > 0 { (app.selection.head + 1).min(len) } else { 0 };
        (pos, text, pos)
    };
    paste_at(app, pos, &text, cursor, linewise);
}

/// Paste before the cursor. Text ending in a newline goes on its own line
/// above the cursor's line.
pub(super) fn paste_before(app: &mut App) {
    let Some(text) = take_paste_text(app) else { return };
    let rope = &app.buffer.rope;
    let linewise = text.ends_with('\n') && rope.len_chars() > 0;
    let pos = if linewise {
        rope.line_to_char(rope.char_to_line(app.selection.head.min(rope.len_chars())))
    } else {
        app.selection.head
    };
    paste_at(app, pos, &text, pos, linewise);
}

/// The text to paste (system clipboard first), or `None` when there is none.
fn take_paste_text(app: &mut App) -> Option<String> {
    let text = crate::clipboard::read().unwrap_or_else(|| app.clipboard.clone());
    if text.is_empty() {
        return None;
    }
    app.clipboard = text.clone();
    Some(text)
}

/// Insert `text` at `pos` and put the cursor at `cursor`, moved on to the
/// first non-blank when a whole line was pasted.
fn paste_at(app: &mut App, pos: usize, text: &str, cursor: usize, linewise: bool) {
    app.buffer.begin_edit_session();
    super::edit::insert(app, pos, text);
    app.selection = if linewise {
        crate::motion::move_line_first_non_ws(&app.buffer.rope, Selection::point(cursor), false)
    } else {
        Selection::point(cursor)
    };
    super::update_scroll(app);
}

pub(super) fn open_line_below(app: &mut App) {
    let pos = app.selection.head;
    let le = {
        let rope = &app.buffer.rope;
        if rope.len_chars() == 0 {
            0
        } else {
            let line_idx = rope.char_to_line(pos.min(rope.len_chars()));
            let line_str = rope.line(line_idx);
            let line_len = line_str.len_chars();
            if line_len > 0
                && (line_str.char(line_len - 1) == '\n' || line_str.char(line_len - 1) == '\r')
            {
                rope.line_to_char(line_idx) + line_len - 1
            } else {
                rope.line_to_char(line_idx) + line_len
            }
        }
    };

    // Indent decisions look at the whole line (`le`), not the cursor column —
    // `o` anywhere on `def f():` opens an indented line. In Markdown, a list
    // item continues with its marker instead.
    let unit = app.indent_unit();
    let ind = if app.buffer_is_markdown() {
        indent::markdown_list_continuation(&app.buffer.rope, le)
    } else {
        None
    }
    .unwrap_or_else(|| indent::for_new_line(&app.buffer.rope, le, &unit));

    let ind_len = ind.chars().count();
    let to_insert = format!("\n{ind}");
    app.buffer.begin_edit_session();
    super::edit::insert(app, le, &to_insert);
    app.selection = Selection::point(le + 1 + ind_len);
    app.mode = Mode::Insert;
    super::update_scroll(app);
}

pub(super) fn open_line_above(app: &mut App) {
    let pos = app.selection.head;
    let ind = indent::for_line_above(&app.buffer.rope, pos);

    let ls = {
        let rope = &app.buffer.rope;
        if rope.len_chars() == 0 {
            0
        } else {
            let line_idx = rope.char_to_line(pos.min(rope.len_chars()));
            rope.line_to_char(line_idx)
        }
    };

    let ind_len = ind.chars().count();
    let to_insert = format!("{ind}\n");
    app.buffer.begin_edit_session();
    super::edit::insert(app, ls, &to_insert);
    // Cursor after the indentation, on the newline (end of new blank line).
    app.selection = Selection::point(ls + ind_len);
    app.mode = Mode::Insert;
    super::update_scroll(app);
}

pub(super) fn comment_region(app: &mut App) {
    let lang = app.current_language().unwrap_or("").to_owned();
    let prefix: &str = match lang.as_str() {
        "python" | "toml" | "yaml" | "bash" => "# ",
        "rust" | "javascript" | "go" | "c" => "// ",
        "sql" => "-- ",
        "latex" | "bibtex" => "% ",
        _ => {
            app.messages.show("No comment syntax known for this file type");
            return;
        }
    };
    let prefix_token = prefix.trim_end(); // "# " → "#", "// " → "//"

    if app.buffer.rope.len_chars() == 0 {
        return;
    }

    let rope = &app.buffer.rope;
    let start_char = app.selection.start().min(rope.len_chars());
    let end_char = app.selection.end().min(rope.len_chars());
    let start_line = rope.char_to_line(start_char);
    // end_char could sit on the newline of the previous line when the selection
    // ends right at a line boundary — clamp to the line that actually contains content.
    let end_line = {
        let l = rope.char_to_line(end_char);
        // If end_char is exactly at the start of a line (newline boundary) and
        // that line is beyond start_line, prefer the previous line.
        if l > start_line && rope.line_to_char(l) == end_char {
            l - 1
        } else {
            l
        }
    };

    // Determine whether all non-empty lines already carry the comment token.
    let all_commented = (start_line..=end_line).all(|li| {
        let line = rope.line(li);
        let content: String = line
            .chars()
            .take_while(|&c| c != '\n' && c != '\r')
            .collect();
        let trimmed = content.trim_start();
        trimmed.is_empty() || trimmed.starts_with(prefix_token)
    });

    app.buffer.begin_edit_session();

    if all_commented {
        // Uncomment: strip the prefix (with its trailing space if present).
        for li in (start_line..=end_line).rev() {
            let line_start = app.buffer.rope.line_to_char(li);
            let content: String = app.buffer.rope
                .line(li)
                .chars()
                .take_while(|&c| c != '\n' && c != '\r')
                .collect();
            if content.trim_start().is_empty() {
                continue;
            }
            let trimmed = content.trim_start();
            let indent = content.chars().count() - trimmed.chars().count();
            let after_indent = line_start + indent;
            if trimmed.starts_with(prefix) {
                super::edit::remove(app, after_indent, after_indent + prefix.chars().count());
            } else if trimmed.starts_with(prefix_token) {
                super::edit::remove(app, after_indent, after_indent + prefix_token.chars().count());
            }
        }
    } else {
        // Comment: insert the prefix at the *shallowest* indent in the region,
        // not at column 0. Anchoring every marker to one column keeps the block's
        // relative indentation intact (so it still reads as a block, and the
        // uncomment path restores it exactly), while sitting inside the enclosing
        // block's indentation — commenting a body inside a Python function no
        // longer flushes `#` to the left margin.
        let min_indent = (start_line..=end_line)
            .filter_map(|li| {
                let content: String = app.buffer.rope
                    .line(li)
                    .chars()
                    .take_while(|&c| c != '\n' && c != '\r')
                    .collect();
                if content.trim_start().is_empty() {
                    return None; // blank lines don't constrain the column
                }
                Some(content.chars().take_while(|c| c.is_whitespace()).count())
            })
            .min()
            .unwrap_or(0);

        for li in (start_line..=end_line).rev() {
            let line_start = app.buffer.rope.line_to_char(li);
            let content: String = app.buffer.rope
                .line(li)
                .chars()
                .take_while(|&c| c != '\n' && c != '\r')
                .collect();
            if content.trim_start().is_empty() {
                continue;
            }
            super::edit::insert(app, line_start + min_indent, prefix);
        }
    }

    app.buffer.modified = true;
}

/// Resolve the inclusive line range spanned by the current selection,
/// handling a selection that ends exactly on a line boundary.
fn selected_line_range(app: &App) -> Option<(usize, usize)> {
    let rope = &app.buffer.rope;
    if rope.len_chars() == 0 {
        return None;
    }
    let start_char = app.selection.start().min(rope.len_chars());
    let end_char = app.selection.end().min(rope.len_chars());
    let start_line = rope.char_to_line(start_char);
    let end_line = {
        let l = rope.char_to_line(end_char);
        if l > start_line && rope.line_to_char(l) == end_char {
            l - 1
        } else {
            l
        }
    };
    Some((start_line, end_line))
}

/// Re-select the whole span of `[start_line, end_line]` so repeated
/// indent/dedent keeps operating on the same lines.
fn select_lines(app: &mut App, start_line: usize, end_line: usize) {
    let rope = &app.buffer.rope;
    let anchor = rope.line_to_char(start_line);
    let last = rope.line(end_line);
    let last_len = last.chars().take_while(|&c| c != '\n' && c != '\r').count();
    let head = (rope.line_to_char(end_line) + last_len).saturating_sub(1).max(anchor);
    app.selection = Selection::new(anchor, head.min(rope.len_chars().saturating_sub(1)));
}

/// Indent every line touched by the selection by one indentation unit.
pub(super) fn indent_region(app: &mut App) {
    let Some((start_line, end_line)) = selected_line_range(app) else { return };
    let unit = app.indent_unit();

    app.buffer.begin_edit_session();
    for li in (start_line..=end_line).rev() {
        let line_start = app.buffer.rope.line_to_char(li);
        // Skip genuinely empty lines (no content, just a newline).
        let line = app.buffer.rope.line(li);
        let is_blank = line.chars().take_while(|&c| c != '\n' && c != '\r').count() == 0;
        if is_blank {
            continue;
        }
        super::edit::insert(app, line_start, &unit);
    }
    app.buffer.modified = true;
    select_lines(app, start_line, end_line);
    super::update_scroll(app);
}

/// Remove up to one indentation unit of leading whitespace from each selected line.
pub(super) fn dedent_region(app: &mut App) {
    let Some((start_line, end_line)) = selected_line_range(app) else { return };
    let width = app.indent_width().max(1);

    app.buffer.begin_edit_session();
    for li in (start_line..=end_line).rev() {
        let line_start = app.buffer.rope.line_to_char(li);
        let content: String = app
            .buffer
            .rope
            .line(li)
            .chars()
            .take_while(|&c| c != '\n' && c != '\r')
            .collect();
        // Count how many leading chars to drop: one tab, or up to `width` spaces.
        let mut remove = 0;
        for c in content.chars() {
            match c {
                '\t' if remove == 0 => {
                    remove = 1;
                    break;
                }
                ' ' if remove < width => remove += 1,
                _ => break,
            }
        }
        if remove > 0 {
            super::edit::remove(app, line_start, line_start + remove);
        }
    }
    app.buffer.modified = true;
    select_lines(app, start_line, end_line);
    super::update_scroll(app);
}

/// `u` / `U`: step the buffer's history and put the cursor where the text
/// changed, so the step is visible rather than somewhere off screen.
pub(super) fn undo_redo(app: &mut App, redo: bool) {
    let before = app.buffer.rope.clone();
    let stepped = if redo { app.buffer.redo() } else { app.buffer.undo() };
    if !stepped {
        app.messages.show(if redo { "Nothing to redo" } else { "Nothing to undo" });
        return;
    }
    match crate::buffer::first_difference(&before, &app.buffer.rope) {
        Some(at) => app.selection = Selection::point(at.min(app.buffer.rope.len_chars())),
        None => clamp_selection(app),
    }
    super::edit::replaced(app);
}

/// The insert position just after the char at `pos` — or `pos` itself when
/// that char is the line break, so `a` / `A` on an empty line stay on it.
pub(super) fn after_cursor(app: &App, pos: usize) -> usize {
    let rope = &app.buffer.rope;
    match rope.get_char(pos) {
        Some('\n' | '\r') | None => pos.min(rope.len_chars()),
        Some(_) => pos + 1,
    }
}

pub(super) fn clamp_selection(app: &mut App) {
    let len = app.buffer.rope.len_chars();
    let head = app.selection.head.min(len);
    let anchor = app.selection.anchor.min(len);
    app.selection = Selection::new(anchor, head);
}
