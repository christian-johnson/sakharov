use crate::{app::App, mode::Mode, selection::Selection, view::View};

/// Whether the search keys act on the grid rather than on `app.buffer`.
///
/// Exhaustive on purpose (see `crate::view`).  The query itself is shared —
/// `app.search.query` is what Search mode edits in every view, so `n` after
/// switching buffers repeats the same search — but what it is matched against
/// is the view's.
fn on_grid(app: &App) -> bool {
    match app.view() {
        View::Table => true,
        View::Text | View::Notebook | View::Vcs | View::Plot => false,
    }
}

/// `/` or `?`: start typing a query, remembering where to come back to.
pub(super) fn begin(app: &mut App, forward: bool) {
    app.search.origin = Some((app.selection, std::mem::take(&mut app.search.query)));
    app.mode = Mode::Search { forward };
    if on_grid(app) {
        return grid::begin(app);
    }
    search_compute_matches(app);
}

/// The query changed: land on the first match from where the search began,
/// or back there when nothing matches.
pub fn search_update(app: &mut App, forward: bool) {
    if on_grid(app) {
        return grid::update(app, forward);
    }
    search_compute_matches(app);
    let Some((origin, _)) = app.search.origin else { return };
    let from = origin.head;
    let matches = &app.search.matches;
    let found = if forward {
        matches.iter().position(|&m| m >= from).or((!matches.is_empty()).then_some(0))
    } else {
        matches.iter().rposition(|&m| m <= from).or(matches.len().checked_sub(1))
    };
    match found {
        Some(idx) => {
            app.search.current = idx;
            app.selection = Selection::point(app.search.matches[idx]);
        }
        None => app.selection = origin,
    }
    super::update_scroll(app);
}

/// Enter: keep the match the cursor is on.
pub fn search_confirm(app: &mut App) {
    let forward = matches!(app.mode, Mode::Search { forward: true });
    app.search.origin = None;
    app.mode = Mode::Normal;
    if on_grid(app) {
        return grid::confirm(app, forward);
    }
    if app.search.query.is_empty() {
        return;
    }
    let count = app.search.matches.len();
    app.messages.show(if count == 0 {
        format!("No matches for \"{}\"", app.search.query)
    } else {
        format!("Match {}/{count} for \"{}\"", app.search.current + 1, app.search.query)
    });
}

/// Esc: back to where the search began, with the previous query.
pub fn search_cancel(app: &mut App) {
    if on_grid(app) {
        grid::cancel(app);
    } else if let Some((origin, query)) = app.search.origin.take() {
        app.selection = origin;
        app.search.query = query;
        search_compute_matches(app);
        super::update_scroll(app);
    }
    app.search.origin = None;
    app.mode = Mode::Normal;
}

/// Stop highlighting matches; `n` / `N` still repeat the search.
pub(super) fn clear_highlight(app: &mut App) {
    app.search.matches.clear();
    app.search.searched = None;
    // Kept, not dropped: for a DuckDB source the hits are a full scan, and the
    // next `n` wants the same ones.
    if let Some(search) = app.table.as_mut().and_then(|s| s.search.as_mut()) {
        search.hidden = true;
    }
}

/// Recompute `app.search.matches` for the current query across the whole buffer.
pub fn search_compute_matches(app: &mut App) {
    app.search.matches.clear();
    app.search.current = 0;
    app.search.searched = Some(app.buffer.rope.clone());
    if app.search.query.is_empty() {
        return;
    }
    // Case-insensitive by default: ASCII folding keeps every byte offset and
    // char boundary where it was (unlike full Unicode lowercasing), so the
    // folded copy alone serves for both finding and counting chars.
    let mut haystack = app.buffer.rope.to_string();
    haystack.make_ascii_lowercase();
    let text = haystack.as_str();
    let query = app.search.query.to_ascii_lowercase();
    let mut byte_pos = 0usize;
    let mut char_pos = 0usize; // chars counted up to byte_pos — updated incrementally
    while byte_pos < haystack.len() {
        if let Some(rel) = haystack[byte_pos..].find(query.as_str()) {
            // Advance char_pos from the previous byte_pos to the match start.
            let match_byte = byte_pos + rel;
            char_pos += text[byte_pos..match_byte].chars().count();
            app.search.matches.push(char_pos);
            // Advance past this match for the next iteration.
            let next_byte = match_byte + query.len().max(1);
            char_pos += text[match_byte..next_byte.min(text.len())].chars().count();
            byte_pos = next_byte;
        } else {
            break;
        }
    }
}

/// Jump to the next (or previous if `reverse`) search match relative to cursor.
pub fn search_jump(app: &mut App, reverse: bool) {
    if on_grid(app) {
        return grid::jump(app, reverse);
    }
    // The text was edited (or another buffer opened) since the last search.
    if !app.search.is_current(&app.buffer.rope) {
        search_compute_matches(app);
    }
    if app.search.matches.is_empty() {
        if !app.search.query.is_empty() {
            app.messages.show(format!("No matches for \"{}\"", app.search.query));
        }
        return;
    }
    let cursor = app.selection.head;
    let count = app.search.matches.len();
    if reverse {
        let idx = app.search.matches.iter().rposition(|&m| m < cursor)
            .unwrap_or(count - 1);
        app.search.current = idx;
    } else {
        let idx = app.search.matches.iter().position(|&m| m > cursor)
            .unwrap_or(0);
        app.search.current = idx;
    }
    app.selection = Selection::point(app.search.matches[app.search.current]);
    super::update_scroll(app);
    app.messages.show(format!(
        "Match {}/{} for \"{}\"",
        app.search.current + 1,
        count,
        app.search.query,
    ));
}

// ---------------------------------------------------------------------------
// The grid
// ---------------------------------------------------------------------------

/// `/`, `?`, `n` and `N` in the table view: a match is a cell (see
/// [`crate::table::search`]), and the cursor cell is what moves.
///
/// A source that holds its rows is searched as the query is typed, like text.
/// A windowed one is searched by its engine, over the whole table — a query
/// per keystroke there would be a full scan per keystroke — so it runs on
/// `Enter` instead.
mod grid {
    use super::App;
    use crate::exec::table::{update_scroll, GridSearch};
    use crate::table::search::{self as ts, Scan, Step, END};

    pub(super) fn begin(app: &mut App) {
        let Some(session) = app.table.as_mut() else { return };
        session.search_origin = Some((session.state.cursor_row, session.state.cursor_col));
        // The highlight follows what is being typed, starting from nothing.
        // Hidden rather than dropped: typing the same query again reuses it.
        if let Some(search) = session.search.as_mut() {
            search.hidden = true;
        }
        if session.source().is_windowed() {
            app.messages.show("Enter searches every row");
        }
    }

    /// Make the session's hits describe `app.search.query`, searching only
    /// when they don't already.
    fn refresh(app: &mut App) -> Result<(), String> {
        let needle = ts::needle(&app.search.query);
        let Some(session) = app.table.as_mut() else { return Ok(()) };
        if needle.is_empty() {
            session.search = None;
            return Ok(());
        }
        if let Some(search) = session.search.as_mut().filter(|s| s.needle == needle) {
            search.hidden = false;
            return Ok(());
        }
        let hits = ts::find(session.source(), &needle, Scan::From(0), session.search_limit)?;
        session.search = Some(GridSearch { needle, hits, hidden: false });
        Ok(())
    }

    /// The hit to land on from `at`.  When it lies outside what the current
    /// hits cover — a search cut short at its limit — this searches again
    /// from `at` and keeps that search instead.
    fn seek(app: &mut App, at: (usize, usize), forward: bool, inclusive: bool) -> Result<Option<usize>, String> {
        let Some(session) = app.table.as_mut() else { return Ok(None) };
        let (mut at, mut inclusive, mut wrapped) = (at, inclusive, false);
        // A new search always covers the cell it starts from, so this settles
        // in a few rounds; the bound only matters for a single row holding
        // more than `MAX_HITS` matches.
        for _ in 0..6 {
            let Some(search) = session.search.as_ref() else { return Ok(None) };
            match search.hits.step(at, forward, inclusive) {
                Step::Hit(idx) => return Ok(Some(idx)),
                Step::Wrap if wrapped => return Ok(None),
                Step::Wrap => {
                    wrapped = true;
                    at = if forward { (0, 0) } else { END };
                    inclusive = true;
                }
                Step::Unknown => {
                    let scan = if forward {
                        Scan::From(at.0)
                    } else {
                        Scan::Through((at != END).then_some(at.0))
                    };
                    let needle = search.needle.clone();
                    let hits = ts::find(session.source(), &needle, scan, session.search_limit)?;
                    if let Some(search) = session.search.as_mut() {
                        search.hits = hits;
                    }
                }
            }
        }
        Ok(None)
    }

    /// Put the cursor on the hit nearest `from`, or on `from` itself when there
    /// is none.  Returns the hit's index.
    fn land(app: &mut App, from: (usize, usize), forward: bool, inclusive: bool) -> Option<usize> {
        let found = match seek(app, from, forward, inclusive) {
            Ok(found) => found,
            Err(why) => {
                app.messages.show(why);
                None
            }
        };
        let session = app.table.as_mut()?;
        let cell = found.and_then(|idx| session.search.as_ref().map(|s| s.hits.cells[idx]));
        let (row, col) = cell.unwrap_or(from);
        session.state.cursor_row = row;
        session.state.cursor_col = col;
        update_scroll(app);
        found
    }

    fn origin(app: &App) -> (usize, usize) {
        app.table.as_ref().map_or((0, 0), |s| {
            s.search_origin.unwrap_or((s.state.cursor_row, s.state.cursor_col))
        })
    }

    fn windowed(app: &App) -> bool {
        app.table.as_ref().is_some_and(|s| s.source().is_windowed())
    }

    pub(super) fn update(app: &mut App, forward: bool) {
        if windowed(app) {
            return;
        }
        if let Err(why) = refresh(app) {
            app.messages.show(why);
            return;
        }
        let from = origin(app);
        land(app, from, forward, true);
    }

    pub(super) fn confirm(app: &mut App, forward: bool) {
        let from = origin(app);
        if let Some(session) = app.table.as_mut() {
            session.search_origin = None;
        }
        if app.search.query.is_empty() {
            return;
        }
        if let Err(why) = refresh(app) {
            app.messages.show(why);
            return;
        }
        let idx = land(app, from, forward, true);
        report(app, idx);
    }

    pub(super) fn cancel(app: &mut App) {
        let from = origin(app);
        if let Some((_, query)) = app.search.origin.take() {
            app.search.query = query;
        }
        if let Some(session) = app.table.as_mut() {
            session.search_origin = None;
            if let Some(search) = session.search.as_mut() {
                search.hidden = true;
            }
            session.state.cursor_row = from.0;
            session.state.cursor_col = from.1;
        }
        update_scroll(app);
    }

    pub(super) fn jump(app: &mut App, reverse: bool) {
        if app.search.query.is_empty() {
            return;
        }
        if let Err(why) = refresh(app) {
            app.messages.show(why);
            return;
        }
        let at = app
            .table
            .as_ref()
            .map_or((0, 0), |s| (s.state.cursor_row, s.state.cursor_col));
        let idx = land(app, at, !reverse, false);
        report(app, idx);
    }

    fn report(app: &mut App, idx: Option<usize>) {
        let query = app.search.query.clone();
        let ordinal = idx.and_then(|i| {
            app.table.as_ref().and_then(|s| s.search.as_ref()).map(|s| s.hits.ordinal(i))
        });
        app.messages.show(match ordinal {
            Some(at) => format!("Match {at} for \"{query}\""),
            None => format!("No matches for \"{query}\""),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ropey::Rope;

    fn app_with_text(src: &str) -> App {
        let mut app = App::new(None, Config::load());
        app.viewport_height = 40;
        app.viewport_width = 80;
        app.buffer.rope = Rope::from_str(src);
        app
    }

    fn type_keys(app: &mut App, keys: &str) {
        for c in keys.chars() {
            crate::input::handle_key(
                app,
                crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(c)),
            );
        }
    }

    fn press(app: &mut App, code: crossterm::event::KeyCode) {
        crate::input::handle_key(app, crossterm::event::KeyEvent::from(code));
    }

    #[test]
    fn search_is_case_insensitive_by_default() {
        let mut app = app_with_text("Hello world\nHELLO again\nhello there");
        app.search.query = "hello".to_string();
        search_compute_matches(&mut app);
        assert_eq!(app.search.matches.len(), 3);
    }

    #[test]
    fn entering_search_forward_clears_a_stale_query() {
        let mut app = app_with_text("foobar");
        app.search.query = "foo".to_string();
        search_compute_matches(&mut app);
        assert_eq!(app.search.matches.len(), 1);

        crate::exec::execute(&mut app, &crate::command::Command::SearchForward);
        assert!(app.search.query.is_empty());
        assert!(app.search.matches.is_empty());
    }

    /// Typing narrows onto the first match after where the search began, and
    /// Enter stays there.  Each keystroke used to search on from the match the
    /// last one landed on, so the first match was skipped.
    #[test]
    fn typing_a_query_lands_on_the_first_match_and_enter_keeps_it() {
        let mut app = app_with_text("x foo foo\nfoo\n");
        type_keys(&mut app, "/foo");
        assert_eq!(app.selection.head, 2);
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert_eq!(app.selection.head, 2);
        assert_eq!(app.mode, Mode::Normal);

        type_keys(&mut app, "n");
        assert_eq!(app.selection.head, 6);
    }

    #[test]
    fn escape_returns_to_where_the_search_began_with_the_previous_query() {
        let mut app = app_with_text("one two three two\n");
        type_keys(&mut app, "/two");
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert_eq!(app.selection.head, 4);

        type_keys(&mut app, "/thr");
        assert_eq!(app.selection.head, 8);
        press(&mut app, crossterm::event::KeyCode::Esc);
        assert_eq!(app.selection.head, 4);
        assert_eq!(app.search.query, "two");
    }

    /// Match positions are char offsets into the text as it was searched;
    /// after an edit `n` has to search again rather than jump to stale ones.
    #[test]
    fn next_match_searches_again_after_an_edit() {
        let mut app = app_with_text("aa foo\n");
        type_keys(&mut app, "/foo");
        press(&mut app, crossterm::event::KeyCode::Enter);
        app.selection = Selection::point(0);
        type_keys(&mut app, "d"); // "a foo"
        type_keys(&mut app, "n");
        assert_eq!(app.selection.head, 2);
    }
}
