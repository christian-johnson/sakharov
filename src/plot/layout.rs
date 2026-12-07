//! The single geometry model for a plot.
//!
//! Where the data area sits, how values map onto cells and braille dots, the
//! bins, the ticks, the cursor's slots and what each slot reads out — all
//! computed here and only here.  The renderer draws a [`Layout`]; the exec layer
//! clamps the cursor to [`Layout::slots`] of the *same* layout; the readout is
//! [`Layout::readout`].  If any of them computed a bin on its own, the bar
//! drawn highlighted and the numbers under it could describe different bins.
//!
//! Screen furniture, top to bottom:
//!
//! ```text
//!   title                       row 0
//!   caption                     row 1
//!   ticks │ data area           rows 2 .. 2+h
//!         └──────────           x axis
//!          tick labels          x labels
//!   readout                     last row
//! ```

use std::ops::Range;

use ratatui::layout::Rect;

use super::{time, Axis, Data, LogAxes, Plot};

/// Rows the furniture takes around the data area.
const FURNITURE_ROWS: u16 = 5;
/// Columns kept free right of the data area, so the last x label fits.
const RIGHT_MARGIN: u16 = 2;
/// Most histogram bins, however wide the screen.
const MAX_BINS: usize = 120;
/// Widest a category label is drawn in a value-count plot.
const MAX_LABEL: u16 = 24;

/// A value range an axis maps onto the screen.
///
/// On a log scale `lo` and `hi` are base-10 logarithms and only positive
/// values have a place ([`Scale::shows`]); [`Scale::unit`] and [`Scale::at`]
/// take and give the data's own values either way, so nothing outside this
/// type needs to know which kind of axis it is drawing on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub lo: f64,
    pub hi: f64,
    pub log: bool,
}

impl Scale {
    /// A linear range over `lo..=hi`, widened when it is a single value so
    /// that value lands mid-axis instead of dividing by zero.
    fn over(lo: f64, hi: f64, time: bool) -> Self {
        if hi > lo {
            Self { lo, hi, log: false }
        } else {
            let pad = if time { 43_200.0 } else if lo == 0.0 { 1.0 } else { lo.abs() * 0.1 };
            Self { lo: lo - pad, hi: hi + pad, log: false }
        }
    }

    /// A log range over the positive `lo..=hi`; a single value gets half a
    /// decade either side.
    fn log_over(lo: f64, hi: f64) -> Self {
        let (lo, hi) = (lo.log10(), hi.log10());
        if hi > lo { Self { lo, hi, log: true } } else { Self { lo: lo - 0.5, hi: hi + 0.5, log: true } }
    }

    /// The scale for `values` (any order), log when asked for and possible:
    /// a log scale needs a positive value to span.
    fn fit(values: impl Iterator<Item = f64>, log: bool, time: bool) -> Option<Self> {
        let (lo, hi) = values
            .filter(|v| !log || *v > 0.0)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
        if lo > hi {
            return None;
        }
        Some(if log { Self::log_over(lo, hi) } else { Self::over(lo, hi, time) })
    }

    /// Whether `v` has a place on this axis — everything but zero and
    /// negatives on a log scale.
    pub fn shows(&self, v: f64) -> bool {
        !self.log || v > 0.0
    }

    /// `v` as a fraction of the range, clamped to `[0, 1]` (see [`Scale::shows`]).
    pub fn unit(&self, v: f64) -> f64 {
        let v = if self.log { v.log10() } else { v };
        ((v - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0)
    }

    /// The value at fraction `u` of the range.
    fn at(&self, u: f64) -> f64 {
        let v = self.lo + u * (self.hi - self.lo);
        if self.log { 10f64.powf(v) } else { v }
    }
}

/// One histogram bin.
#[derive(Debug, Clone, PartialEq)]
pub struct Bin {
    pub lo: f64,
    pub hi: f64,
    pub count: usize,
    /// Screen columns the bin's bar occupies.
    pub cols: Range<u16>,
}

/// One bar of a value-count plot.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub label: String,
    pub count: usize,
    pub row: u16,
}

/// What is drawn in the data area.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// Vertical bars; `heights` are in eighths of a cell, the block glyphs'
    /// unit.  `discrete`: one bin per integer value.  `log`: binned in log
    /// steps, whose edges are not round numbers.
    Histogram { bins: Vec<Bin>, heights: Vec<u16>, discrete: bool, log: bool },
    /// Horizontal bars, one per row; `lengths` in eighths of a cell.
    Bars { bars: Vec<Bar>, lengths: Vec<u16>, hidden: usize },
    /// Braille dots, two across and four down per cell.
    Points { x: Scale, y: Scale },
}

/// Where everything goes, for one plot in one area.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub area: Rect,
    /// The data area.
    pub plot: Rect,
    pub y_ticks: Vec<(u16, String)>,
    pub x_ticks: Vec<(u16, String)>,
    pub shape: Shape,
    /// Values (or points) left out because a log axis has no place for them:
    /// zero and negatives.  The caption says how many.
    pub off_scale: usize,
}

/// What the cursor highlights for a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// A run of columns (a bin, or one column of a point plot).
    Columns(Range<u16>),
    /// A row (a bar).
    Row(u16),
}

impl Layout {
    pub fn title_row(&self) -> u16 {
        self.area.y
    }
    pub fn caption_row(&self) -> u16 {
        self.area.y + 1
    }
    pub fn x_axis_row(&self) -> u16 {
        self.plot.y + self.plot.height
    }
    pub fn x_label_row(&self) -> u16 {
        self.x_axis_row() + 1
    }
    pub fn readout_row(&self) -> u16 {
        self.x_label_row() + 1
    }

    /// Positions the cursor can be on: bins, bars, or the data area's columns.
    pub fn slots(&self) -> usize {
        match &self.shape {
            Shape::Histogram { bins, .. } => bins.len(),
            Shape::Bars { bars, .. } => bars.len(),
            Shape::Points { .. } => self.plot.width as usize,
        }
        .max(1)
    }

    /// What to highlight for `slot`.
    pub fn mark(&self, slot: usize) -> Option<Mark> {
        match &self.shape {
            Shape::Histogram { bins, .. } => bins.get(slot).map(|b| Mark::Columns(b.cols.clone())),
            Shape::Bars { bars, .. } => bars.get(slot).map(|b| Mark::Row(b.row)),
            Shape::Points { .. } => (slot < self.plot.width as usize).then(|| {
                let c = self.plot.x + slot as u16;
                Mark::Columns(c..c + 1)
            }),
        }
    }

    /// What the cursor on `slot` reads out, in words.
    pub fn readout(&self, plot: &Plot, slot: usize) -> String {
        match (&self.shape, &plot.data) {
            (Shape::Histogram { bins, discrete, log, .. }, Data::Histogram { values }) => {
                let Some(bin) = bins.get(slot) else { return String::new() };
                let edge = |v: f64| plot.x.format(if *log { round_sig(v) } else { v });
                let range = if *discrete {
                    format!("= {}", plot.x.format((bin.lo + bin.hi) / 2.0))
                } else {
                    format!("[{}, {})", edge(bin.lo), edge(bin.hi))
                };
                format!(
                    "{} {range}  ·  {} ({})",
                    plot.x.name,
                    super::group_digits(bin.count),
                    percent(bin.count, values.len()),
                )
            }
            (Shape::Bars { bars, .. }, _) => {
                let Some(bar) = bars.get(slot) else { return String::new() };
                format!(
                    "{}  ·  {} ({})",
                    crate::table::layout::sanitize(&bar.label),
                    super::group_digits(bar.count),
                    percent(bar.count, plot.drawn()),
                )
            }
            (Shape::Points { x, .. }, Data::Points { points, line }) => {
                let y_axis = plot.y.as_ref().unwrap_or(&plot.x);
                points_readout(points, *line, *x, self.plot.width, slot, &plot.x, y_axis)
            }
            _ => String::new(),
        }
    }
}

/// `v` to three significant figures — the edges of a log-scale bin or screen
/// column, which fall between round numbers and read as noise at full precision.
fn round_sig(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let scale = 10f64.powi(2 - v.abs().log10().floor() as i32);
    (v * scale).round() / scale
}

/// `a` as a share of `b`, for a readout.
fn percent(a: usize, b: usize) -> String {
    if b == 0 {
        return "–".into();
    }
    let p = a as f64 * 100.0 / b as f64;
    if p >= 10.0 { format!("{p:.0}%") } else { format!("{p:.1}%") }
}

/// The x range screen column `slot` of `width` covers.
fn column_range(x: Scale, width: u16, slot: usize) -> (f64, f64) {
    let w = f64::from(width.max(1));
    (x.at(slot as f64 / w), x.at((slot + 1) as f64 / w))
}

/// Indices of the points whose x falls in column `slot` (the last column
/// includes the top of the range).
fn points_in_column(points: &[(f64, f64)], x: Scale, width: u16, slot: usize) -> Range<usize> {
    let (lo, hi) = column_range(x, width, slot);
    let start = points.partition_point(|p| p.0 < lo);
    let end = if slot + 1 >= width as usize {
        points.len()
    } else {
        points.partition_point(|p| p.0 < hi)
    };
    start..end.max(start)
}

fn points_readout(
    points: &[(f64, f64)],
    line: bool,
    x: Scale,
    width: u16,
    slot: usize,
    x_axis: &Axis,
    y_axis: &Axis,
) -> String {
    let range = points_in_column(points, x, width, slot);
    let here = &points[range.clone()];
    match here {
        [] if line => {
            // Between two points of a line: name the nearest one.
            let (lo, hi) = column_range(x, width, slot);
            let mid = (lo + hi) / 2.0;
            let i = range.start;
            let nearest = [i.checked_sub(1), (i < points.len()).then_some(i)]
                .into_iter()
                .flatten()
                .min_by(|&a, &b| (points[a].0 - mid).abs().total_cmp(&(points[b].0 - mid).abs()));
            match nearest {
                Some(n) => format!(
                    "nearest: {} = {}  ·  {} = {}",
                    x_axis.name,
                    x_axis.format(points[n].0),
                    y_axis.name,
                    y_axis.format(points[n].1)
                ),
                None => String::new(),
            }
        }
        [] => {
            let (lo, hi) = column_range(x, width, slot);
            let (lo, hi) = if x.log { (round_sig(lo), round_sig(hi)) } else { (lo, hi) };
            format!("{} {} – {}  ·  no points", x_axis.name, x_axis.format(lo), x_axis.format(hi))
        }
        [(px, py)] => format!(
            "{} = {}  ·  {} = {}",
            x_axis.name,
            x_axis.format(*px),
            y_axis.name,
            y_axis.format(*py)
        ),
        many => {
            let (lo_y, hi_y) = many
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.1), b.max(p.1)));
            format!(
                "{} {} – {}  ·  {} points  ·  {} {} – {}",
                x_axis.name,
                x_axis.format(many[0].0),
                x_axis.format(many[many.len() - 1].0),
                super::group_digits(many.len()),
                y_axis.name,
                y_axis.format(lo_y),
                y_axis.format(hi_y),
            )
        }
    }
}

// ---------------------------------------------------------------------------
// Computing a layout
// ---------------------------------------------------------------------------

/// Lay `plot` out in `area`, or `None` when the area is too small to hold one.
///
/// `log` is by screen direction: a histogram's x is its values and y its
/// counts; value-count bars run across, so their counts are x (a category axis
/// has no scale, and `log.y` is ignored); a point plot's are its two columns.
/// A log scale on a date axis, or on values none of which is positive, is
/// ignored here — `exec::plot` refuses to turn one on.
pub fn compute(plot: &Plot, log: LogAxes, area: Rect) -> Option<Layout> {
    if area.height < FURNITURE_ROWS + 2 || area.width < 20 {
        return None;
    }
    let plot_h = area.height - FURNITURE_ROWS;
    let top = area.y + 2;
    match &plot.data {
        Data::Histogram { values } => histogram(values, &plot.x, log, area, top, plot_h),
        Data::Bars { bars, .. } => Some(value_counts(bars, log.x, area, top, plot_h)),
        Data::Points { points, .. } => {
            let y_axis = plot.y.as_ref().unwrap_or(&plot.x);
            points_layout(points, &plot.x, y_axis, log, area, top, plot_h)
        }
    }
}

/// Why a log scale cannot go on `plot`'s x (`horizontal`) or y axis, if it
/// cannot.  Count axes always can.
pub fn log_refusal(plot: &Plot, horizontal: bool) -> Option<String> {
    let values: Box<dyn Iterator<Item = f64>> = match (&plot.data, horizontal) {
        (Data::Histogram { .. }, false) | (Data::Bars { .. }, true) => return None,
        (Data::Bars { .. }, false) => return Some("The bars are categories, which have no scale".into()),
        (Data::Histogram { values }, true) => Box::new(values.iter().copied()),
        (Data::Points { points, .. }, true) => Box::new(points.iter().map(|p| p.0)),
        (Data::Points { points, .. }, false) => Box::new(points.iter().map(|p| p.1)),
    };
    let axis = if horizontal { &plot.x } else { plot.y.as_ref().unwrap_or(&plot.x) };
    if axis.time {
        return Some(format!("{} is dates, which have no log scale", axis.name));
    }
    let mut values = values;
    if !values.any(|v| v > 0.0) {
        return Some(format!("{} has no positive values to put on a log scale", axis.name));
    }
    None
}

/// The data area right of a `label_w`-wide tick column and the axis line.
fn data_rect(area: Rect, label_w: u16, top: u16, plot_h: u16) -> Option<Rect> {
    let left = label_w + 1;
    let width = area.width.checked_sub(left + RIGHT_MARGIN).filter(|w| *w >= 4)?;
    Some(Rect { x: area.x + left, y: top, width, height: plot_h })
}

/// A count as the value axis sees it: linear, or `ln(1 + c)`.
fn count_scale(c: f64, log: bool) -> f64 {
    if log { c.ln_1p() } else { c }
}

/// Ticks for a count axis `0..=max`, as `(fraction of the axis, label)`.
fn count_ticks(max: usize, log: bool, slots: usize) -> Vec<(f64, String)> {
    let top = count_scale(max as f64, log).max(f64::MIN_POSITIVE);
    if log {
        let mut out = vec![(0.0, "0".to_string())];
        let mut p = 1usize;
        while p <= max.max(1) {
            out.push((count_scale(p as f64, true) / top, compact_count(p)));
            p = p.saturating_mul(10);
            if p == usize::MAX {
                break;
            }
        }
        out
    } else {
        number_ticks(0.0, max.max(1) as f64, slots)
            .into_iter()
            .filter(|(v, _)| v.fract() == 0.0)
            .map(|(v, l)| (v / top, l))
            .collect()
    }
}

fn compact_count(n: usize) -> String {
    match n {
        n if n >= 1_000_000_000 => format!("{}G", n / 1_000_000_000),
        n if n >= 1_000_000 => format!("{}M", n / 1_000_000),
        n if n >= 1_000 => format!("{}k", n / 1_000),
        n => n.to_string(),
    }
}

/// Rows of the data area for value fractions, `0` at the bottom.
fn row_of(plot: Rect, frac: f64) -> u16 {
    let h = f64::from(plot.height.saturating_sub(1));
    plot.y + plot.height - 1 - (frac.clamp(0.0, 1.0) * h).round() as u16
}

/// Columns of the data area for value fractions.
fn col_of(plot: Rect, frac: f64) -> u16 {
    let w = f64::from(plot.width);
    plot.x + ((frac.clamp(0.0, 1.0) * w) as u16).min(plot.width - 1)
}

/// How a histogram's bins sit on its axis.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Binning {
    /// Left edge of the first bin.
    lo: f64,
    /// Width of every bin.
    width: f64,
    count: usize,
    /// One bin per integer value — the bars stand apart, and a bin reads as
    /// the value it holds rather than as a range.
    discrete: bool,
}

/// The smallest "nice" width at least `raw`: 1, 2, 2.5 or 5 × 10ⁿ for
/// numbers; a clock or calendar unit for instants.
fn nice_width(raw: f64, time: bool) -> f64 {
    const DAY: f64 = 86_400.0;
    if time {
        const UNITS: &[f64] = &[
            1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0,
            7200.0, 10_800.0, 21_600.0, 43_200.0, DAY, 2.0 * DAY, 7.0 * DAY, 14.0 * DAY,
            30.0 * DAY, 91.0 * DAY, 182.0 * DAY, 365.0 * DAY,
        ];
        if let Some(w) = UNITS.iter().copied().find(|w| *w >= raw) {
            return w;
        }
        return nice_width(raw / (365.0 * DAY), false) * 365.0 * DAY;
    }
    let mag = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * mag)
        .find(|w| *w >= raw * (1.0 - 1e-12))
        .unwrap_or(10.0 * mag)
}

/// Bins for sorted `values` in at most `max` of them.
///
/// Integers spanning fewer values than there is room for get one bin per
/// integer (a die roll, an age, a rating), so no bin straddles two values and
/// none sits empty between them.  Otherwise the Freedman–Diaconis width, which
/// follows the spread of the middle of the data rather than its outliers,
/// rounded up to a nice width so the edges read as round numbers (or dates).
///
/// On a log axis `values` are logarithms, which are never "integers" in the
/// sense of one bin per value: `discrete` is off there.
fn binning(values: &[f64], max: usize, time: bool, log: bool) -> Binning {
    let (lo, hi) = (values[0], values[values.len() - 1]);
    let max = max.clamp(1, MAX_BINS);
    let integral = !time && !log && values.iter().all(|v| v.fract() == 0.0);
    if integral && hi - lo < max as f64 {
        return Binning { lo: lo - 0.5, width: 1.0, count: (hi - lo) as usize + 1, discrete: true };
    }
    if hi <= lo {
        let s = Scale::over(lo, hi, time);
        return Binning { lo: s.lo, width: s.hi - s.lo, count: 1, discrete: false };
    }
    let n = values.len() as f64;
    let q = |p: f64| values[((n - 1.0) * p).round() as usize];
    let iqr = q(0.75) - q(0.25);
    let fd = if iqr > 0.0 { 2.0 * iqr / n.cbrt() } else { (hi - lo) / n.sqrt().ceil() };
    // Never more bins than there is room for.
    let mut width = nice_width(fd.max((hi - lo) / max as f64), time);
    loop {
        let first = (lo / width).floor() * width;
        // Half-open bins: the maximum sits inside the last one, not on its edge.
        let count = ((hi - first) / width).floor() as usize + 1;
        if count <= max {
            return Binning { lo: first, width, count, discrete: false };
        }
        width = nice_width(width * 1.01, time);
    }
}

fn histogram(values: &[f64], axis: &Axis, log: LogAxes, area: Rect, top: u16, plot_h: u16) -> Option<Layout> {
    // On a log x the bins are even in log10 of the value; zero and negatives
    // have no bin.  `values` is sorted, so the positive ones are a tail and
    // their logarithms stay sorted.
    let log_x = log.x && !axis.time && values.last().is_some_and(|v| *v > 0.0);
    let logs: Vec<f64>;
    let (values, off_scale) = if log_x {
        let first = values.partition_point(|v| *v <= 0.0);
        logs = values[first..].iter().map(|v| v.log10()).collect();
        (&logs[..], first)
    } else {
        (values, 0)
    };
    // Bin edges on the screen's axis, back to the data's own units.
    let real = |v: f64| if log_x { 10f64.powf(v) } else { v };
    if values.is_empty() {
        return None;
    }
    // The tick labels decide the left margin, the margin decides the width,
    // the width decides the bins, and the bins decide the labels.  Start from
    // a guess and widen once if the labels turn out longer.
    let mut label_w = 1u16;
    for _ in 0..2 {
        let plot = data_rect(area, label_w, top, plot_h)?;
        let bins = binning(values, plot.width as usize, axis.time, log_x);
        // Every bin the same number of columns, so the bars are even; the data
        // area shrinks to fit them exactly, and the axis with it.
        let per = (plot.width as usize / bins.count).max(1) as u16;
        let plot = Rect { width: per * bins.count as u16, ..plot };
        let mut out = Vec::with_capacity(bins.count);
        for i in 0..bins.count {
            let b_lo = bins.lo + i as f64 * bins.width;
            let b_hi = bins.lo + (i + 1) as f64 * bins.width;
            let start = values.partition_point(|v| *v < b_lo);
            let end = if i + 1 == bins.count { values.len() } else { values.partition_point(|v| *v < b_hi) };
            let x = plot.x + i as u16 * per;
            out.push(Bin { lo: real(b_lo), hi: real(b_hi), count: end - start, cols: x..x + per });
        }
        let max = out.iter().map(|b| b.count).max().unwrap_or(0);
        let ticks = count_ticks(max, log.y, (plot.height / 3).max(2) as usize);
        let widest = ticks.iter().map(|(_, l)| l.len()).max().unwrap_or(1) as u16;
        if widest > label_w {
            label_w = widest;
            continue;
        }
        let top_v = count_scale(max as f64, log.y).max(f64::MIN_POSITIVE);
        let eighths = f64::from(plot.height) * 8.0;
        let heights = out
            .iter()
            .map(|b| {
                let h = (count_scale(b.count as f64, log.y) / top_v * eighths).round() as u16;
                // A bin with anything in it is never drawn as empty.
                if b.count > 0 { h.max(1) } else { 0 }
            })
            .collect();
        let y_ticks = ticks.into_iter().map(|(f, l)| (row_of(plot, f), l)).collect();
        let x = Scale { lo: bins.lo, hi: bins.lo + bins.count as f64 * bins.width, log: log_x };
        let x_ticks = axis_ticks(axis, x, plot);
        return Some(Layout {
            area,
            plot,
            y_ticks,
            x_ticks,
            shape: Shape::Histogram { bins: out, heights, discrete: bins.discrete, log: log_x },
            off_scale,
        });
    }
    None
}

fn value_counts(bars: &[(String, usize)], log: bool, area: Rect, top: u16, plot_h: u16) -> Layout {
    let widest = bars
        .iter()
        .map(|(l, _)| crate::table::layout::display_width(&crate::table::layout::sanitize(l)))
        .max()
        .unwrap_or(1) as u16;
    let label_w = widest.clamp(1, MAX_LABEL.min(area.width / 3));
    let left = label_w + 1;
    let width = area.width.saturating_sub(left + RIGHT_MARGIN).max(1);
    let plot = Rect { x: area.x + left, y: top, width, height: plot_h };
    let shown = bars.len().min(plot_h as usize);
    let max = bars.iter().map(|b| b.1).max().unwrap_or(0);
    let top_v = count_scale(max as f64, log).max(f64::MIN_POSITIVE);
    // Room is left after the longest bar for its count.
    let count_w = super::group_digits(max).len() as u16 + 1;
    let room = f64::from(plot.width.saturating_sub(count_w).max(1)) * 8.0;
    let mut out = Vec::with_capacity(shown);
    let mut lengths = Vec::with_capacity(shown);
    for (i, (label, count)) in bars.iter().take(shown).enumerate() {
        out.push(Bar { label: label.clone(), count: *count, row: top + i as u16 });
        let l = (count_scale(*count as f64, log) / top_v * room).round() as u16;
        lengths.push(if *count > 0 { l.max(1) } else { 0 });
    }
    let bar_room = Rect { width: plot.width.saturating_sub(count_w).max(1), ..plot };
    let x_ticks = count_ticks(max, log, (bar_room.width / 8).max(2) as usize)
        .into_iter()
        .map(|(f, l)| (col_of(bar_room, f), l))
        .collect();
    Layout {
        area,
        plot,
        y_ticks: Vec::new(),
        x_ticks,
        shape: Shape::Bars { bars: out, lengths, hidden: bars.len() - shown },
        off_scale: 0,
    }
}

fn points_layout(
    points: &[(f64, f64)],
    x_axis: &Axis,
    y_axis: &Axis,
    log: LogAxes,
    area: Rect,
    top: u16,
    plot_h: u16,
) -> Option<Layout> {
    // A log axis spans the positive values (falling back to linear when there
    // are none); y spans the points x has a place for.
    let xs = || points.iter().map(|p| p.0);
    let x = Scale::fit(xs(), log.x && !x_axis.time, x_axis.time)
        .or_else(|| Scale::fit(xs(), false, x_axis.time))?;
    let ys = || points.iter().filter(|p| x.shows(p.0)).map(|p| p.1);
    let y = Scale::fit(ys(), log.y && !y_axis.time, y_axis.time)
        .or_else(|| Scale::fit(ys(), false, y_axis.time))?;
    let off_scale = points.iter().filter(|p| !x.shows(p.0) || !y.shows(p.1)).count();
    let y_labels = scale_ticks(y_axis, y, (plot_h / 3).max(2) as usize);
    let label_w = y_labels.iter().map(|(_, l)| l.chars().count()).max().unwrap_or(1) as u16;
    let plot = data_rect(area, label_w, top, plot_h)?;
    let y_ticks = y_labels.into_iter().map(|(v, l)| (row_of(plot, y.unit(v)), l)).collect();
    let x_ticks = axis_ticks(x_axis, x, plot);
    Some(Layout { area, plot, y_ticks, x_ticks, shape: Shape::Points { x, y }, off_scale })
}

/// Ticks along the x axis, placed in the data area's columns.
fn axis_ticks(axis: &Axis, scale: Scale, plot: Rect) -> Vec<(u16, String)> {
    // Room for each label plus a gap, judged from a representative label.
    let sample = if axis.time { time::format(scale.hi, axis.date_only).len() } else { 7 };
    let max = (plot.width as usize / (sample + 3)).max(2);
    let mut ticks: Vec<(u16, String)> = scale_ticks(axis, scale, max)
        .into_iter()
        .map(|(v, l)| (col_of(plot, scale.unit(v)), l))
        .collect();
    // Drop any label that would run into the one before it.
    let mut next_free = 0u16;
    ticks.retain(|(col, label)| {
        let start = col.saturating_sub(label.chars().count() as u16 / 2);
        let keep = start >= next_free;
        if keep {
            next_free = start + label.chars().count() as u16 + 1;
        }
        keep
    });
    ticks
}

fn scale_ticks(axis: &Axis, scale: Scale, max: usize) -> Vec<(f64, String)> {
    if scale.log {
        log_ticks(scale.lo, scale.hi, max)
    } else if axis.time {
        time::ticks(scale.lo, scale.hi, max)
    } else {
        number_ticks(scale.lo, scale.hi, max)
    }
}

/// Ticks for a log axis from `10^lo` to `10^hi`, as `(value, label)`: the
/// powers of ten, thinned to every second (third, …) one when there are too
/// many, or with the 2s and 5s between them when the range spans too few to
/// read.  Under a decade, plain linear ticks inside the range.
fn log_ticks(lo: f64, hi: f64, max: usize) -> Vec<(f64, String)> {
    let max = max.max(2);
    let inside = |v: f64| {
        let l = v.log10();
        l >= lo - 1e-9 && l <= hi + 1e-9
    };
    let (first, last) = (lo.ceil() as i32, hi.floor() as i32);
    let decades = (last - first + 1).max(0) as usize;
    let mut out: Vec<f64> = Vec::new();
    if decades >= 2 {
        let every = decades.div_ceil(max).max(1) as i32;
        out.extend((first..=last).filter(|e| (e - first) % every == 0).map(|e| 10f64.powi(e)));
    }
    if out.len() < 3 {
        let with_steps: Vec<f64> = (lo.floor() as i32..=hi.ceil() as i32)
            .flat_map(|e| [1.0, 2.0, 5.0].map(|m| m * 10f64.powi(e)))
            .filter(|v| inside(*v))
            .collect();
        if with_steps.len() <= max && with_steps.len() > out.len() {
            out = with_steps;
        }
    }
    if out.len() < 2 {
        return number_ticks(10f64.powf(lo), 10f64.powf(hi), max)
            .into_iter()
            .filter(|(v, _)| *v > 0.0)
            .collect();
    }
    out.into_iter().map(|v| (v, log_label(v))).collect()
}

/// A log axis's tick: `0.01`, `5`, `20k`, `1M`, or `1e-6` once a decimal
/// would be long.
fn log_label(v: f64) -> String {
    if v >= 1e4 {
        let (div, suffix) = match v {
            v if v >= 1e12 => (1e12, "T"),
            v if v >= 1e9 => (1e9, "G"),
            v if v >= 1e6 => (1e6, "M"),
            _ => (1e3, "k"),
        };
        format!("{}{suffix}", super::format_value(v / div))
    } else if v >= 1e-3 {
        super::format_value(v)
    } else {
        format!("{v:.0e}")
    }
}

/// "Nice" ticks — multiples of 1, 2 or 5 × 10ⁿ — inside `[lo, hi]`.
pub fn number_ticks(lo: f64, hi: f64, max: usize) -> Vec<(f64, String)> {
    let span = hi - lo;
    if !span.is_finite() || span <= 0.0 {
        return vec![(lo, super::format_value(lo))];
    }
    let raw = span / max.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = mag * match raw / mag {
        n if n <= 1.0 => 1.0,
        n if n <= 2.0 => 2.0,
        n if n <= 5.0 => 5.0,
        _ => 10.0,
    };
    let biggest = lo.abs().max(hi.abs());
    let (div, suffix) = match biggest {
        b if b >= 1e12 => (1e12, "T"),
        b if b >= 1e9 => (1e9, "G"),
        b if b >= 1e6 => (1e6, "M"),
        b if b >= 1e4 => (1e3, "k"),
        _ => (1.0, ""),
    };
    let decimals = decimals_for(step / div);
    let mut out = Vec::new();
    let mut i = (lo / step).ceil();
    loop {
        let mut v = i * step;
        if v > hi + step * 1e-9 || out.len() > max * 2 {
            break;
        }
        if v.abs() < step * 1e-9 {
            v = 0.0;
        }
        // Zero is "0" whatever the scale: "0k" reads as a typo.
        let label = if v == 0.0 { "0".to_string() } else { format!("{:.*}{suffix}", decimals, v / div) };
        out.push((v, label));
        i += 1.0;
    }
    out
}

/// Decimal places needed to write multiples of `step` exactly.
fn decimals_for(step: f64) -> usize {
    (0..=8)
        .find(|&d| {
            let scaled = step * 10f64.powi(d as i32);
            (scaled - scaled.round()).abs() < 1e-6 * scaled.abs().max(1.0)
        })
        .unwrap_or(8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plot::{Axis, Plot};

    fn axis(name: &str) -> Axis {
        Axis { name: name.into(), time: false, date_only: false }
    }

    fn hist(values: Vec<f64>) -> Plot {
        Plot {
            data: Data::Histogram { values },
            x: axis("v"),
            y: None,
            rows: 0,
            skipped: 0,
            sampled_from: None,
        }
    }

    const AREA: Rect = Rect { x: 0, y: 0, width: 80, height: 24 };

    #[test]
    fn nice_ticks_are_round_and_inside_the_range() {
        let ticks: Vec<String> = number_ticks(0.0, 10.0, 5).into_iter().map(|t| t.1).collect();
        assert_eq!(ticks, vec!["0", "2", "4", "6", "8", "10"]);
        let ticks: Vec<String> = number_ticks(-0.3, 0.3, 3).into_iter().map(|t| t.1).collect();
        assert_eq!(ticks, vec!["-0.2", "0", "0.2"]);
        let ticks: Vec<String> = number_ticks(0.0, 3_000_000.0, 3).into_iter().map(|t| t.1).collect();
        assert_eq!(ticks, vec!["0", "1M", "2M", "3M"]);
    }

    /// The bins tile the range, every value lands in exactly one, and each
    /// bin's columns are inside the data area without overlapping the next.
    #[test]
    fn bins_cover_every_value_once_and_tile_the_data_area() {
        let values: Vec<f64> = (0..1000).map(|i| (i as f64 * 0.37).sin() * 50.0).collect();
        let mut sorted = values.clone();
        sorted.sort_by(f64::total_cmp);
        let plot = hist(sorted);
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        let Shape::Histogram { bins, heights, .. } = &layout.shape else { panic!() };
        assert_eq!(bins.iter().map(|b| b.count).sum::<usize>(), 1000);
        assert_eq!(heights.len(), bins.len());
        for w in bins.windows(2) {
            assert_eq!(w[0].hi, w[1].lo);
            assert_eq!(w[0].cols.end, w[1].cols.start);
        }
        assert_eq!(bins[0].cols.start, layout.plot.x);
        assert_eq!(bins.last().unwrap().cols.end, layout.plot.x + layout.plot.width);
        // The tallest bin fills the data area exactly.
        assert_eq!(*heights.iter().max().unwrap(), layout.plot.height * 8);
        assert_eq!(layout.slots(), bins.len());
    }

    #[test]
    fn small_integer_ranges_get_one_bin_per_value() {
        let plot = hist(vec![1.0, 2.0, 2.0, 3.0, 6.0]);
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        let Shape::Histogram { bins, .. } = &layout.shape else { panic!() };
        assert_eq!(bins.len(), 6);
        assert_eq!(bins.iter().map(|b| b.count).collect::<Vec<_>>(), vec![1, 2, 1, 0, 0, 1]);
        let readout = layout.readout(&plot, 1);
        assert!(readout.contains("2 (40%)"), "{readout}");
    }

    #[test]
    fn a_single_value_still_lays_out() {
        let plot = hist(vec![5.5, 5.5]);
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        assert_eq!(layout.slots(), 1);
    }

    #[test]
    fn a_tiny_area_is_refused_rather_than_overdrawn() {
        let plot = hist(vec![1.0, 2.0]);
        assert!(compute(&plot, LogAxes::default(), Rect { height: 5, ..AREA }).is_none());
        assert!(compute(&plot, LogAxes::default(), Rect { width: 10, ..AREA }).is_none());
    }

    #[test]
    fn a_point_readout_names_the_points_in_the_cursor_column() {
        let points: Vec<(f64, f64)> = (0..=100).map(|i| (i as f64, (i * 2) as f64)).collect();
        let plot = Plot {
            data: Data::Points { points, line: true },
            x: axis("t"),
            y: Some(axis("y")),
            rows: 101,
            skipped: 0,
            sampled_from: None,
        };
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        assert_eq!(layout.slots(), layout.plot.width as usize);
        // The first column holds x = 0 (and maybe 1); the last holds 100.
        assert!(layout.readout(&plot, 0).contains("t 0") || layout.readout(&plot, 0).contains("t = 0"));
        let last = layout.readout(&plot, layout.slots() - 1);
        assert!(last.contains("100"), "{last}");
        // Every point is in exactly one column.
        let Shape::Points { x, .. } = layout.shape else { panic!() };
        let Data::Points { points, .. } = &plot.data else { panic!() };
        let total: usize = (0..layout.slots())
            .map(|s| points_in_column(points, x, layout.plot.width, s).len())
            .sum();
        assert_eq!(total, points.len());
    }

    #[test]
    fn bars_fit_the_rows_and_say_how_many_did_not() {
        let bars: Vec<(String, usize)> = (0..40).map(|i| (format!("v{i}"), 40 - i)).collect();
        let plot = Plot {
            data: Data::Bars { bars, other: 0 },
            x: axis("c"),
            y: None,
            rows: 0,
            skipped: 0,
            sampled_from: None,
        };
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        let Shape::Bars { bars, lengths, hidden } = &layout.shape else { panic!() };
        assert_eq!(bars.len(), layout.plot.height as usize);
        assert_eq!(*hidden, 40 - bars.len());
        assert!(lengths.windows(2).all(|w| w[0] >= w[1]), "most frequent is longest");
        assert_eq!(layout.mark(0), Some(Mark::Row(layout.plot.y)));
    }

    #[test]
    fn log_counts_keep_small_bins_visible() {
        let mut values = vec![0.0; 10_000];
        values.push(9.0);
        let plot = hist(values);
        let lin = compute(&plot, LogAxes::default(), AREA).unwrap();
        let log = compute(&plot, LogAxes { x: false, y: true }, AREA).unwrap();
        let (Shape::Histogram { heights: a, .. }, Shape::Histogram { heights: b, .. }) = (&lin.shape, &log.shape)
        else {
            panic!()
        };
        // Linear: the single value is the one-eighth minimum; log: clearly taller.
        assert_eq!(*a.last().unwrap(), 1);
        assert!(*b.last().unwrap() > 8);
    }

    #[test]
    fn continuous_bins_have_round_edges_and_half_open_readouts() {
        let values: Vec<f64> = (0..5000).map(|i| 3.7 + (i as f64 * 0.731) % 97.3).collect();
        let mut sorted = values;
        sorted.sort_by(f64::total_cmp);
        let plot = hist(sorted);
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        let Shape::Histogram { bins, discrete, .. } = &layout.shape else { panic!() };
        assert!(!discrete);
        let width = bins[0].hi - bins[0].lo;
        assert_eq!(nice_width(width, false), width, "a nice width");
        for b in bins {
            let k = b.lo / width;
            assert!((k - k.round()).abs() < 1e-9, "edge {} is a multiple of {width}", b.lo);
        }
        let readout = layout.readout(&plot, 0);
        assert!(readout.starts_with("v [") && readout.contains(')'), "{readout}");
        // Every bin the same width on screen.
        assert!(bins.windows(2).all(|w| w[0].cols.len() == w[1].cols.len()));
    }

    #[test]
    fn a_discrete_bin_reads_as_its_value() {
        let plot = hist(vec![1.0, 2.0, 2.0, 3.0]);
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        assert_eq!(layout.readout(&plot, 1), "v = 2  ·  2 (50%)");
    }

    /// The count labels are measured, not guessed: a bin of 300 needs three
    /// columns of labels, and gets them.
    #[test]
    fn count_labels_get_the_room_they_need() {
        let mut values = vec![5.0; 300];
        values.extend([1.0, 9.0]);
        values.sort_by(f64::total_cmp);
        let plot = hist(values);
        let layout = compute(&plot, LogAxes::default(), AREA).unwrap();
        let room = (layout.plot.x - layout.area.x - 1) as usize;
        for (_, label) in &layout.y_ticks {
            assert!(label.len() <= room, "{label} in {room}");
        }
        assert!(layout.y_ticks.iter().any(|(_, l)| l == "300"));
    }

    #[test]
    fn nice_widths() {
        assert_eq!(nice_width(0.3, false), 0.5);
        assert_eq!(nice_width(2.1, false), 2.5);
        assert_eq!(nice_width(7.0, false), 10.0);
        assert_eq!(nice_width(3000.0, true), 3600.0);
        assert_eq!(nice_width(100_000.0, true), 2.0 * 86_400.0);
    }

    /// On a log x the bins are even in log10 of the value, so a variable that
    /// spans decades gets as many bins per decade at the bottom as the top;
    /// zero and negatives are left out and counted.
    #[test]
    fn a_log_x_histogram_bins_in_log_steps() {
        let mut values: Vec<f64> = (0..3000).map(|i| 10f64.powf(i as f64 / 1000.0)).collect();
        values.extend([0.0, -1.0]);
        values.sort_by(f64::total_cmp);
        let plot = hist(values);
        let layout = compute(&plot, LogAxes { x: true, y: false }, AREA).unwrap();
        assert_eq!(layout.off_scale, 2);
        let Shape::Histogram { bins, discrete, .. } = &layout.shape else { panic!() };
        assert!(!discrete);
        let ratios: Vec<f64> = bins.iter().map(|b| b.hi / b.lo).collect();
        assert!(ratios.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-9), "{ratios:?}");
        assert_eq!(bins.iter().map(|b| b.count).sum::<usize>(), 3000);
        // The readout rounds log edges to something readable.
        let readout = layout.readout(&plot, 0);
        assert!(readout.starts_with("v [1, 1.78)"), "{readout}");
        // Ticks are powers of ten, labelled plainly.
        let labels: Vec<&str> = layout.x_ticks.iter().map(|t| t.1.as_str()).collect();
        assert!(labels.contains(&"10") && labels.contains(&"100"), "{labels:?}");
    }

    #[test]
    fn log_ticks_are_decades_or_their_1_2_5_steps() {
        let labels = |lo: f64, hi: f64, max| log_ticks(lo, hi, max).into_iter().map(|t| t.1).collect::<Vec<_>>();
        assert_eq!(labels(0.0, 6.0, 10), vec!["1", "10", "100", "1000", "10k", "100k", "1M"]);
        assert_eq!(labels(0.0, 6.0, 3), vec!["1", "1000", "1M"]);
        assert_eq!(labels(0.0, 1.5, 10), vec!["1", "2", "5", "10", "20"]);
        assert_eq!(labels(-7.0, -5.0, 10), vec!["1e-7", "1e-6", "1e-5"]);
        // Inside one decade: linear ticks, all positive.
        assert!(log_ticks(0.1, 0.5, 4).iter().all(|t| t.0 > 1.0 && t.0 < 3.2));
    }

    #[test]
    fn a_log_point_axis_leaves_out_what_it_cannot_place() {
        let plot = Plot {
            data: Data::Points { points: vec![(-1.0, 5.0), (1.0, 0.0), (10.0, 50.0), (100.0, 500.0)], line: false },
            x: axis("x"),
            y: Some(axis("y")),
            rows: 4,
            skipped: 0,
            sampled_from: None,
        };
        let both = compute(&plot, LogAxes { x: true, y: true }, AREA).unwrap();
        assert_eq!(both.off_scale, 2);
        let Shape::Points { x, y } = both.shape else { panic!() };
        assert!(x.log && y.log && x.unit(10.0) > 0.4 && x.unit(10.0) < 0.6);
        assert_eq!(compute(&plot, LogAxes::default(), AREA).unwrap().off_scale, 0);

        assert!(log_refusal(&plot, true).is_none());
        let negative = Plot { data: Data::Points { points: vec![(-1.0, -1.0)], line: false }, ..plot };
        assert!(log_refusal(&negative, false).is_some_and(|m| m.contains("no positive")));
    }
}
