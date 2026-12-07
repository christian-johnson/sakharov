//! The plot view: drawing table columns, and moving about a drawing.
//!
//! A plot is computed from the grid's *current* data — the top of its
//! transform stack — when it is opened, and is a snapshot from then on (like a
//! frequency table).  `q` goes back to the table it came from, the same way it
//! backs out of a computed table or a `*cell …*` buffer.
//!
//! Read-only twice over: the view has no buffer behind it, and nothing here
//! writes.  A figure to keep is `matplotlib` in a notebook cell.

use crate::{
    app::App,
    command::Command,
    plot::{self, layout, PairKind, PlotSession, Request},
    source::SourceId,
    table::Column,
    view::View,
};

/// What the plot view tells a refused command to do instead.
const ESCAPE_HATCH: &str = "q back to the table";

/// `p` / `:plot …` in the grid.
///
/// The argument is what follows the command word, with the kind first when
/// one was named (`:scatter a b` arrives as `scatter a b`):
///
/// | argument            | plot |
/// |---------------------|------|
/// | *(empty)*           | the cursor column's distribution |
/// | `col`               | `col`'s distribution |
/// | `x y`               | `y` against `x`, scatter or line by the data |
/// | `hist [col]`        | a distribution, explicitly |
/// | `scatter x [y]`     | `y` (default: the cursor column) against `x` |
/// | `line x [y]`        | the same, joined in x order |
///
/// A column name with a space in it is written in double quotes.
pub(super) fn plot_from_table(app: &mut App, arg: &str) {
    let Some(session) = app.table.as_ref() else {
        app.messages.show("Plots are drawn from a table — open one first");
        return;
    };
    let cursor = session.state.cursor_col;
    let request = match parse_request(arg, session.source().columns(), cursor) {
        Ok(r) => r,
        Err(why) => {
            app.messages.show(why);
            return;
        }
    };
    open(app, request);
}

/// `g p`, or a bare `:scatter` / `:line` — ask what to plot the cursor column
/// against.  `kind` is the plot asked for, if one was.
pub(super) fn prompt_against(app: &mut App, kind: Option<PairKind>) {
    if app.table.is_none() {
        app.messages.show("No table open");
        return;
    }
    app.command_buf.clear();
    app.mode = crate::mode::Mode::Prompt { kind: crate::mode::PromptKind::PlotAgainst(kind) };
}

/// The answer: an x column, optionally preceded by `scatter` or `line` when
/// the prompt did not already say which.  The rest of the line is the
/// column's name, so it may contain spaces.
pub(crate) fn apply_against(app: &mut App, asked: Option<PairKind>, input: &str) {
    let Some(session) = app.table.as_ref() else { return };
    let input = input.trim();
    let (kind, name) = match (asked, input.split_once(char::is_whitespace)) {
        (Some(kind), _) => (Some(kind), input),
        (None, Some(("scatter", rest))) => (Some(PairKind::Scatter), rest.trim()),
        (None, Some(("line", rest))) => (Some(PairKind::Line), rest.trim()),
        (None, _) => (None, input),
    };
    let name = name.trim_matches('"');
    let columns = session.source().columns();
    let y = session.state.cursor_col;
    match find_column(columns, name) {
        Ok(x) => open(app, Request::Pair { kind, x, y }),
        Err(why) => app.messages.show(why),
    }
}

/// Split `arg` into words, a `"quoted name"` being one word.
fn words(arg: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = arg.trim().chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let word: String = chars.by_ref().take_while(|&c| c != '"').collect();
            out.push(word);
        } else {
            let mut word = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                word.push(c);
                chars.next();
            }
            out.push(word);
        }
    }
    if arg.matches('"').count() % 2 == 1 {
        return Err("Unclosed quote in the column names".into());
    }
    Ok(out)
}

/// The column called `name`: an exact match first, then ignoring case.
fn find_column(columns: &[Column], name: &str) -> Result<usize, String> {
    columns
        .iter()
        .position(|c| c.name == name)
        .or_else(|| columns.iter().position(|c| c.name.eq_ignore_ascii_case(name)))
        .ok_or_else(|| format!("No column called `{name}`"))
}

fn parse_request(arg: &str, columns: &[Column], cursor: usize) -> Result<Request, String> {
    let mut words = words(arg)?;
    let kind = match words.first().map(String::as_str) {
        Some("hist") => Some(None),
        Some("scatter") => Some(Some(PairKind::Scatter)),
        Some("line") => Some(Some(PairKind::Line)),
        _ => None,
    };
    if kind.is_some() {
        words.remove(0);
    }
    let cols: Vec<usize> = words.iter().map(|w| find_column(columns, w)).collect::<Result<_, _>>()?;
    match (kind, cols.as_slice()) {
        // A distribution: `hist`, or no kind and at most one column.
        (Some(None) | None, []) => Ok(Request::Distribution { col: cursor }),
        (Some(None) | None, [col]) => Ok(Request::Distribution { col: *col }),
        (Some(None), _) => Err("`:hist` plots one column".into()),
        (None, [x, y]) => Ok(Request::Pair { kind: None, x: *x, y: *y }),
        (Some(Some(kind)), [x]) => Ok(Request::Pair { kind: Some(kind), x: *x, y: cursor }),
        (Some(Some(kind)), [x, y]) => Ok(Request::Pair { kind: Some(kind), x: *x, y: *y }),
        (Some(Some(_)), []) => Err("Name the x column — `:scatter x [y]`".into()),
        _ => Err("Too many columns — a plot takes at most two (x then y)".into()),
    }
}

/// Build the plot from the open table and show it.
fn open(app: &mut App, request: Request) {
    let Some(session) = app.table.as_ref() else { return };
    let plot = match plot::build(session.source(), request) {
        Ok(p) => p,
        Err(why) => {
            app.messages.show(why);
            return;
        }
    };
    let origin = session.id.clone();
    let id = SourceId::virtual_named(&format!("plot {}", plot.title()));
    let title = plot.title();

    super::buffers::teardown_current_buffer(app);
    super::table::detach_buffer(app);
    app.open_buffers.retain(|stored| *stored != id);
    app.open_buffers.push(id.clone());
    app.plot = Some(PlotSession { plot, id, origin, cursor: 0, log: plot::LogAxes::default() });
    update_scroll(app);
    let hint = |name| app.keymap.hint(crate::keymap::Layer::Plot, name);
    let (left, right, back) = (hint("move-left"), hint("move-right"), hint("plot-close"));
    let (log_y, log_x) = (hint("plot-log-y"), hint("plot-log-x"));
    app.messages.show(format!("{title} — {left}/{right} move the cursor, {log_y}/{log_x} log y/x, {back} back"));
}

/// Bring a stashed plot back (buffer switching, the buffer picker).
pub(super) fn restore(app: &mut App, session: PlotSession) {
    super::buffers::teardown_current_buffer(app);
    super::table::detach_buffer(app);
    app.plot = Some(session);
    update_scroll(app);
}

/// `q` / `:bd` on a plot — back to the table it was drawn from.  Returns false
/// when no plot is open, so `:bd` can carry on with its own close.
pub(super) fn close(app: &mut App) -> bool {
    let Some(session) = app.plot.as_ref() else { return false };
    let (id, origin) = (session.id.clone(), session.origin.clone());
    // `open_path` knows how to bring back a stashed table, file-backed or not.
    super::open_path(app, &origin.to_path());
    // Stashed on the way past; a plot is redrawn in a keystroke, so drop it.
    app.stashes.discard(&id);
    app.open_buffers.retain(|stored| *stored != id);
    if app.plot.is_some() {
        // The table was gone (closed meanwhile): say so rather than leaving a
        // plot on screen that `q` cannot leave.
        app.plot = None;
        app.messages.show(format!("{} is no longer open", origin.label()));
    }
    true
}

/// The layout the screen will show — the one geometry the cursor is clamped
/// against (the renderer computes the same one from the same area).
fn current_layout(app: &App) -> Option<layout::Layout> {
    let session = app.plot.as_ref()?;
    let area = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: app.viewport_width as u16,
        height: app.viewport_height as u16,
    };
    layout::compute(&session.plot, session.log, area)
}

/// Keep the cursor on a slot that exists — the slots are bins, bars or screen
/// columns, so a resize can take the one it was on away.
pub(super) fn update_scroll(app: &mut App) {
    let slots = current_layout(app).map_or(1, |l| l.slots());
    if let Some(session) = app.plot.as_mut() {
        session.cursor = session.cursor.min(slots - 1);
    }
}

/// `S` / `s` — the x or y axis onto a log scale, or back.  Refused, with the
/// reason, where there is nothing a log scale could mean.
fn toggle_log(app: &mut App, horizontal: bool) {
    let Some(s) = app.plot.as_mut() else { return };
    let on = if horizontal { &mut s.log.x } else { &mut s.log.y };
    // Turning one off is always possible; turning one on is checked.
    if !*on {
        if let Some(why) = layout::log_refusal(&s.plot, horizontal) {
            // A category axis: point at the axis that does have a scale.
            let other = if horizontal { "plot-log-y" } else { "plot-log-x" };
            let tip = match (&s.plot.data, horizontal) {
                (plot::Data::Bars { .. }, false) => {
                    format!(" — their counts run across: {}", app.keymap.hint(crate::keymap::Layer::Plot, other))
                }
                _ => String::new(),
            };
            app.messages.show(format!("{why}{tip}"));
            return;
        }
    }
    *on = !*on;
    let now = *on;
    let note = s.plot.log_note(s.log);
    let axis = if horizontal { "x" } else { "y" };
    app.messages.show(match (now, note) {
        (true, Some(note)) => format!("Log scale: {note}"),
        _ => format!("The {axis} axis is linear"),
    });
}

/// Handle `cmd` in the plot view; true when consumed.
pub(super) fn handle(app: &mut App, cmd: &Command) -> bool {
    debug_assert_eq!(app.view(), View::Plot);
    let slots = current_layout(app).map_or(1, |l| l.slots());
    let page = (slots / 10).max(1);
    let step = |app: &mut App, f: &dyn Fn(usize) -> usize| {
        if let Some(s) = app.plot.as_mut() {
            s.cursor = f(s.cursor).min(slots - 1);
        }
    };
    match cmd {
        // One step: left/up toward the first slot, right/down toward the last,
        // so the keys work whichever way the bars run.
        Command::MoveLeft | Command::MoveUp => step(app, &|c| c.saturating_sub(1)),
        Command::MoveRight | Command::MoveDown => step(app, &|c| c + 1),
        Command::MoveWordBackward | Command::MoveBigWordBackward | Command::PageUp => {
            step(app, &|c| c.saturating_sub(page))
        }
        Command::MoveWordForward
        | Command::MoveWordEnd
        | Command::MoveBigWordForward
        | Command::MoveBigWordEnd
        | Command::PageDown => step(app, &|c| c + page),
        Command::MoveLineStart | Command::MoveLineFirstNonWs | Command::GotoFileStart => {
            step(app, &|_| 0)
        }
        Command::MoveLineEnd | Command::GotoFileEnd => step(app, &|_| usize::MAX),
        Command::PlotLogX | Command::PlotLogY => toggle_log(app, matches!(cmd, Command::PlotLogX)),
        // `q` is "go back" in every computed view.
        Command::PlotClose | Command::TableCloseDerived => {
            close(app);
            return true;
        }
        // Copying what the cursor reads out is the one yank a plot has.
        Command::YankSelection | Command::TableYankCell => {
            let text = match (app.plot.as_ref(), current_layout(app)) {
                (Some(s), Some(l)) => l.readout(&s.plot, s.cursor),
                _ => String::new(),
            };
            crate::clipboard::write(&text);
            app.messages.show(format!("Yanked: {text}"));
            return true;
        }
        // Grid commands mean nothing here; say where they do.
        Command::TablePlot(_)
        | Command::TableScatter(_)
        | Command::TableLine(_)
        | Command::TableHistogram(_)
        | Command::TablePlotAgainst
        | Command::TableSort
        | Command::TableFilter
        | Command::TableGroupBy
        | Command::TableColumnSummary
        | Command::TableColumnFrequency => {
            app.messages.show(format!("`{}` acts on a table ({ESCAPE_HATCH})", cmd.name()));
            return true;
        }
        _ => match crate::view::refusal(cmd) {
            Some(why) => {
                app.messages.show(why.message(cmd, ESCAPE_HATCH));
                return true;
            }
            None => return false,
        },
    }
    update_scroll(app);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{MemSource, TableSource};

    fn cols() -> Vec<Column> {
        MemSource::new(&["day", "sales", "unit price"], &[&["2024-01-01", "1", "2"]]).columns().to_vec()
    }

    #[test]
    fn plot_arguments_parse_into_requests() {
        let c = cols();
        assert_eq!(parse_request("", &c, 1), Ok(Request::Distribution { col: 1 }));
        assert_eq!(parse_request("day", &c, 1), Ok(Request::Distribution { col: 0 }));
        assert_eq!(parse_request("hist SALES", &c, 0), Ok(Request::Distribution { col: 1 }));
        assert_eq!(parse_request("day sales", &c, 2), Ok(Request::Pair { kind: None, x: 0, y: 1 }));
        assert_eq!(
            parse_request("scatter \"unit price\"", &c, 1),
            Ok(Request::Pair { kind: Some(PairKind::Scatter), x: 2, y: 1 })
        );
        assert_eq!(
            parse_request("line day sales", &c, 2),
            Ok(Request::Pair { kind: Some(PairKind::Line), x: 0, y: 1 })
        );
        assert!(parse_request("nope", &c, 0).unwrap_err().contains("nope"));
        assert!(parse_request("scatter", &c, 0).is_err());
        assert!(parse_request("a b c", &c, 0).is_err());
        assert!(parse_request("\"unit price", &c, 0).is_err());
    }

    #[test]
    fn the_command_line_spellings_reach_their_commands() {
        let arg = |input: &str| match Command::parse(input) {
            Some(Command::TablePlot(a)) => format!("plot {a}"),
            Some(Command::TableScatter(a)) => format!("scatter {a}"),
            Some(Command::TableLine(a)) => format!("line {a}"),
            Some(Command::TableHistogram(a)) => format!("histogram {a}"),
            other => panic!("{input} parsed as {other:?}"),
        };
        assert_eq!(arg("plot"), "plot ");
        assert_eq!(arg("plot x y"), "plot x y");
        assert_eq!(arg("scatter x y"), "scatter x y");
        assert_eq!(arg("line x"), "line x");
        assert_eq!(arg("hist"), "histogram ");
        assert_eq!(arg("histogram price"), "histogram price");
        // `:plot scatter x y` still names the kind inside the argument.
        let c = cols();
        assert_eq!(
            parse_request("scatter day sales", &c, 0),
            Ok(Request::Pair { kind: Some(PairKind::Scatter), x: 0, y: 1 })
        );
    }
}
