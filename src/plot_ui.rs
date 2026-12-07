//! Renderer for the plot view.
//!
//! Draws a [`layout::Layout`] and computes no geometry of its own: bins,
//! scales, ticks and the cursor's slot all come from [`crate::plot::layout`],
//! which is also what `exec::plot` clamps the cursor against.
//!
//! Histograms and value counts are runs of block glyphs, in eighths of a cell;
//! scatter and line plots are braille, two dots across and four down per cell,
//! so a 200-column terminal plots 400 distinct x positions.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::Paragraph,
    Frame,
};

use crate::{
    plot::{
        layout::{self, Layout, Mark, Shape},
        Data, PlotSession,
    },
    table::layout::{display_width, fit_cell, sanitize},
    theme,
};

/// Bottom-up partial blocks, by eighths.
const VERTICAL: [&str; 8] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
/// Left-to-right partial blocks, by eighths.
const HORIZONTAL: [&str; 8] = [" ", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

/// Draw `session`'s plot into `area`.
pub fn render(frame: &mut Frame, area: Rect, session: &PlotSession) {
    let th = theme::active();
    let Some(layout) = layout::compute(&session.plot, session.log, area) else {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "  (the window is too small to draw this plot)",
                Style::default().fg(th.dim),
            )),
            area,
        );
        return;
    };
    let cursor = session.cursor.min(layout.slots() - 1);
    let buf = frame.buffer_mut();
    let axis = Style::default().fg(th.table_plot_axis);
    let mark = Style::default().fg(th.table_plot);
    let hot = Style::default().fg(th.table_plot_cursor);

    // --- title and caption ---
    let mut title = sanitize(&session.plot.title());
    if let Some(note) = session.plot.log_note(session.log) {
        title.push_str(&format!("  ({})", sanitize(&note)));
    }
    put(buf, &layout, area.x + 1, layout.title_row(), &title, Style::default().fg(th.accent).add_modifier(Modifier::BOLD));
    let mut caption = session.plot.caption();
    if layout.off_scale > 0 {
        caption.push_str(&format!(" · {} ≤ 0 off the log scale", crate::plot::group_digits(layout.off_scale)));
    }
    if let Shape::Bars { hidden, .. } = &layout.shape {
        if *hidden > 0 {
            caption.push_str(&format!(" · {} more not shown", crate::plot::group_digits(*hidden)));
        }
    }
    if let Data::Bars { other, .. } = &session.plot.data {
        if *other > 0 {
            caption.push_str(&format!(" · {} in rarer values", crate::plot::group_digits(*other)));
        }
    }
    put(buf, &layout, area.x + 1, layout.caption_row(), &caption, Style::default().fg(th.dim));

    // --- the cursor's band, under everything else ---
    if let (Shape::Points { .. }, Some(Mark::Columns(cols))) = (&layout.shape, layout.mark(cursor)) {
        let band = Style::default().bg(th.table_row_bg);
        for x in cols {
            for y in layout.plot.y..layout.plot.y + layout.plot.height {
                buf[(x, y)].set_style(band);
            }
        }
    }

    // --- axes ---
    let p = layout.plot;
    let axis_x = p.x - 1;
    for y in p.y..p.y + p.height {
        buf[(axis_x, y)].set_symbol("│").set_style(axis);
    }
    buf[(axis_x, layout.x_axis_row())].set_symbol("└").set_style(axis);
    for x in p.x..p.x + p.width {
        buf[(x, layout.x_axis_row())].set_symbol("─").set_style(axis);
    }
    for (row, label) in &layout.y_ticks {
        buf[(axis_x, *row)].set_symbol("┤").set_style(axis);
        let w = display_width(label) as u16;
        if let Some(x) = axis_x.checked_sub(w).filter(|x| *x >= area.x) {
            put(buf, &layout, x, *row, label, axis);
        }
    }
    for (col, label) in &layout.x_ticks {
        buf[(*col, layout.x_axis_row())].set_symbol("┬").set_style(axis);
        let w = display_width(label) as u16;
        let x = col.saturating_sub(w / 2).max(area.x);
        put(buf, &layout, x, layout.x_label_row(), label, axis);
    }

    // --- data ---
    match &layout.shape {
        Shape::Histogram { bins, heights, discrete, .. } => {
            for (i, (bin, h)) in bins.iter().zip(heights).enumerate() {
                let style = if i == cursor { hot } else { mark };
                // Bins of a continuous variable touch, as a histogram's should;
                // separate values stand apart once there is a column to spare.
                let end = if *discrete && bin.cols.len() >= 2 { bin.cols.end - 1 } else { bin.cols.end };
                for x in bin.cols.start..end {
                    column_of_blocks(buf, p, x, *h, style);
                }
            }
        }
        Shape::Bars { bars, lengths, .. } => {
            let label_w = (p.x - 1 - area.x) as usize;
            for (i, (bar, len)) in bars.iter().zip(lengths).enumerate() {
                let on = i == cursor;
                let (text, _) = fit_cell(&bar.label, label_w);
                let label_style = if on {
                    Style::default().bg(th.table_cursor_bg).fg(theme::contrast_fg(th.table_cursor_bg))
                } else {
                    Style::default().fg(th.foreground.unwrap_or(th.dim))
                };
                put(buf, &layout, area.x, bar.row, &format!("{text:<label_w$}"), label_style);
                let style = if on { hot } else { mark };
                let (full, part) = (len / 8, (len % 8) as usize);
                for k in 0..full {
                    buf[(p.x + k, bar.row)].set_symbol("█").set_style(style);
                }
                if part > 0 {
                    buf[(p.x + full, bar.row)].set_symbol(HORIZONTAL[part]).set_style(style);
                }
                let after = p.x + full + u16::from(part > 0) + 1;
                put(buf, &layout, after, bar.row, &crate::plot::group_digits(bar.count), Style::default().fg(th.dim));
            }
        }
        Shape::Points { x, y } => {
            if let Data::Points { points, line } = &session.plot.data {
                let mut dots = Dots::new(p.width, p.height);
                let mut prev: Option<(i64, i64)> = None;
                for &(px, py) in points {
                    // Nothing for a log axis to place: the line breaks there.
                    if !x.shows(px) || !y.shows(py) {
                        prev = None;
                        continue;
                    }
                    let d = dots.place(x.unit(px), y.unit(py));
                    match prev {
                        Some(from) if *line => dots.line(from, d),
                        _ => dots.set(d),
                    }
                    prev = Some(d);
                }
                dots.draw(buf, p, mark);
            }
        }
    }

    // --- readout ---
    let readout = sanitize(&layout.readout(&session.plot, cursor));
    put(buf, &layout, area.x + 1, layout.readout_row(), &format!("▸ {readout}"), Style::default().add_modifier(Modifier::BOLD));
}

/// Write `text` at `(x, y)`, clipped to the layout's area.
fn put(buf: &mut Buffer, layout: &Layout, x: u16, y: u16, text: &str, style: Style) {
    let right = layout.area.x + layout.area.width;
    if x >= right || y >= layout.area.y + layout.area.height {
        return;
    }
    buf.set_stringn(x, y, text, (right - x) as usize, style);
}

/// One column of a vertical bar `eighths` tall, from the bottom of `plot`.
fn column_of_blocks(buf: &mut Buffer, plot: Rect, x: u16, eighths: u16, style: Style) {
    let (full, part) = (eighths / 8, (eighths % 8) as usize);
    let bottom = plot.y + plot.height - 1;
    for k in 0..full.min(plot.height) {
        buf[(x, bottom - k)].set_symbol("█").set_style(style);
    }
    if part > 0 && full < plot.height {
        buf[(x, bottom - full)].set_symbol(VERTICAL[part]).set_style(style);
    }
}

/// A braille canvas: `2 × width` dots across, `4 × height` down.
struct Dots {
    width: u16,
    height: u16,
    cells: Vec<u8>,
}

impl Dots {
    fn new(width: u16, height: u16) -> Self {
        Self { width, height, cells: vec![0; width as usize * height as usize] }
    }

    /// The dot for unit coordinates (`0..=1`, y up).
    fn place(&self, ux: f64, uy: f64) -> (i64, i64) {
        let w = i64::from(self.width) * 2 - 1;
        let h = i64::from(self.height) * 4 - 1;
        ((ux * w as f64).round() as i64, ((1.0 - uy) * h as f64).round() as i64)
    }

    fn set(&mut self, (x, y): (i64, i64)) {
        if x < 0 || y < 0 || x >= i64::from(self.width) * 2 || y >= i64::from(self.height) * 4 {
            return;
        }
        // Braille dot numbering: columns of 1-2-3-7 and 4-5-6-8.
        const BITS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
        let idx = (y / 4) as usize * self.width as usize + (x / 2) as usize;
        self.cells[idx] |= BITS[(x % 2) as usize][(y % 4) as usize];
    }

    /// Bresenham from `a` to `b`, both ends included.
    fn line(&mut self, a: (i64, i64), b: (i64, i64)) {
        let (mut x, mut y) = a;
        let (dx, dy) = ((b.0 - x).abs(), -(b.1 - y).abs());
        let (sx, sy) = (if x < b.0 { 1 } else { -1 }, if y < b.1 { 1 } else { -1 });
        let mut err = dx + dy;
        loop {
            self.set((x, y));
            if (x, y) == b {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    fn draw(&self, buf: &mut Buffer, plot: Rect, style: Style) {
        for (i, bits) in self.cells.iter().enumerate() {
            if *bits == 0 {
                continue;
            }
            let x = plot.x + (i % self.width as usize) as u16;
            let y = plot.y + (i / self.width as usize) as u16;
            let ch = char::from_u32(0x2800 + u32::from(*bits)).unwrap_or(' ');
            buf[(x, y)].set_char(ch).set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plot::{Axis, Plot};
    use crate::source::SourceId;
    use ratatui::{backend::TestBackend, Terminal};

    fn session(data: Data, y: bool) -> PlotSession {
        let axis = |n: &str| Axis { name: n.into(), time: false, date_only: false };
        PlotSession {
            plot: Plot {
                data,
                x: axis("x"),
                y: y.then(|| axis("y")),
                rows: 0,
                skipped: 0,
                sampled_from: None,
            },
            id: SourceId::virtual_named("plot"),
            origin: SourceId::virtual_named("t"),
            cursor: 0,
            log: Default::default(),
        }
    }

    fn draw(s: &PlotSession, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(f, f.area(), s)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect()
    }

    #[test]
    fn a_histogram_draws_its_bars_axes_and_readout() {
        let s = session(Data::Histogram { values: vec![1.0, 2.0, 2.0, 3.0] }, false);
        let rows = draw(&s, 60, 16);
        assert!(rows[0].contains("histogram of x"));
        assert!(rows.iter().any(|r| r.contains('█')), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains('└')));
        let readout = rows.last().unwrap();
        assert!(readout.contains("▸ x"), "{readout}");
        assert!(readout.contains("(25%)"), "{readout}");
    }

    #[test]
    fn a_line_plot_is_drawn_in_braille() {
        let points = (0..50).map(|i| (i as f64, (i as f64 / 5.0).sin())).collect();
        let s = session(Data::Points { points, line: true }, true);
        let rows = draw(&s, 60, 16);
        let braille = rows
            .iter()
            .flat_map(|r| r.chars())
            .filter(|c| ('\u{2801}'..='\u{28ff}').contains(c))
            .count();
        assert!(braille > 40, "{rows:#?}");
    }

    #[test]
    fn value_counts_draw_labels_bars_and_counts() {
        let bars = vec![("oslo".to_string(), 10), ("lima\nx".to_string(), 3)];
        let s = session(Data::Bars { bars, other: 0 }, false);
        let rows = draw(&s, 60, 16);
        let oslo = rows.iter().find(|r| r.starts_with("oslo")).expect("label drawn");
        assert!(oslo.contains('█') && oslo.contains("10"), "{oslo}");
        // A control character in a label never reaches the screen raw.
        assert!(rows.iter().any(|r| r.starts_with("lima↵x")), "{rows:#?}");
    }

    #[test]
    fn a_too_small_window_says_so() {
        let s = session(Data::Histogram { values: vec![1.0] }, false);
        let rows = draw(&s, 60, 5);
        assert!(rows[0].contains("too small"));
    }

    #[test]
    fn braille_lines_join_their_ends() {
        let mut d = Dots::new(4, 2);
        d.line((0, 0), (7, 7));
        // A diagonal across the whole canvas touches every cell column.
        for col in 0..4 {
            assert!((0..2).any(|row| d.cells[row * 4 + col] != 0));
        }
        // Out-of-range dots are ignored, not wrapped.
        d.set((100, 0));
        d.set((-1, 0));
    }
}
