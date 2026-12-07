//! Plots of table columns: a distribution (histogram, or value counts for a
//! text column), and one column against another (scatter or line).
//!
//! Drawn from any [`TableSource`] — the grid's *current* data, so a filter or a
//! sort applied in the grid is what gets plotted.  A source that holds its rows
//! is read cell by cell; a windowed one (DuckDB) is asked for its columns
//! ([`TableSource::scan_columns`]), which samples uniformly past a cap instead
//! of plotting the screenful it happens to hold.
//!
//! The module is split like the grid's:
//!
//! * here — what a plot *is* ([`Plot`]): the values, parsed once, and the axes;
//! * [`layout`] — the single geometry model: bins, scales, ticks, and what the
//!   cursor reads out.  The renderer ([`crate::plot_ui`]) and the cursor
//!   movement in `exec::plot` both derive from it, so the highlighted bin and
//!   the one the readout describes cannot disagree;
//! * [`time`] — the date parsing that lets a date column be an axis.
//!
//! A plot never writes, and has no `:plot-save`: a figure to keep is
//! `matplotlib` in a notebook cell, which is the reviewed, re-runnable path.

pub mod layout;
pub mod time;

use crate::source::SourceId;
use crate::table::{ColumnType, TableSource};

/// Rows a plot reads.  Past this a windowed source is sampled, and a table
/// held in memory is read at an even stride — either way the plot says so.
pub const MAX_POINTS: usize = 500_000;

/// Bars a value-count plot keeps (the most frequent; the rest are summed).
const MAX_BARS: usize = 200;

/// What was asked for, by column index into the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// The shape of one column.
    Distribution { col: usize },
    /// `y` against `x`.  `kind: None` picks one from the data.
    Pair { kind: Option<PairKind>, x: usize, y: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairKind {
    Scatter,
    Line,
}

/// How an axis's values read: numbers, or instants (seconds since the epoch).
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub name: String,
    pub time: bool,
    /// Every instant on the axis is a midnight — label it with dates alone.
    pub date_only: bool,
}

impl Axis {
    fn numeric(name: &str) -> Self {
        Self { name: name.to_string(), time: false, date_only: false }
    }

    /// A value on this axis as text, at full precision — for the readout.
    pub fn format(&self, v: f64) -> String {
        if self.time {
            time::format(v, self.date_only)
        } else {
            format_value(v)
        }
    }
}

/// The values a plot draws.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// One numeric (or date) column, **sorted**, so a bin's count is two
    /// binary searches and re-binning for a new width costs nothing.
    Histogram { values: Vec<f64> },
    /// Value counts of a column that is neither numbers nor dates, most
    /// frequent first.  `other` counts the values past the bars kept.
    Bars { bars: Vec<(String, usize)>, other: usize },
    /// `(x, y)` pairs, **sorted by x** — a line connects them in that order,
    /// and the readout finds a column's points by binary search.
    Points { points: Vec<(f64, f64)>, line: bool },
}

/// A plot, ready to lay out: data plus the facts its caption reports.
#[derive(Debug, Clone, PartialEq)]
pub struct Plot {
    pub data: Data,
    pub x: Axis,
    /// The value axis of a pair plot; `None` for a distribution (whose value
    /// axis is a count).
    pub y: Option<Axis>,
    /// Rows read.
    pub rows: usize,
    /// Rows read that contributed nothing: empty, or not a number/date.
    pub skipped: usize,
    /// `Some(total)` when `rows` were a sample of a table of `total`.
    pub sampled_from: Option<usize>,
}

impl Plot {
    /// What kind of plot this is, in a word — for the title and the buffer name.
    pub fn kind_name(&self) -> &'static str {
        match &self.data {
            Data::Histogram { .. } => "histogram",
            Data::Bars { .. } => "counts",
            Data::Points { line: true, .. } => "line",
            Data::Points { line: false, .. } => "scatter",
        }
    }

    /// `histogram of price`, `revenue by date`.
    pub fn title(&self) -> String {
        match &self.y {
            Some(y) => format!("{} by {}", y.name, self.x.name),
            None => format!("{} of {}", self.kind_name(), self.x.name),
        }
    }

    /// What the log scales in `log` put on a log axis, for the title:
    /// `log price, log count`.  `None` when everything is linear.
    pub fn log_note(&self, log: LogAxes) -> Option<String> {
        let count = "log count".to_string();
        let of = |axis: &Axis| format!("log {}", axis.name);
        let y_axis = self.y.as_ref().unwrap_or(&self.x);
        let parts: Vec<String> = match &self.data {
            Data::Histogram { .. } => [log.x.then(|| of(&self.x)), log.y.then_some(count)].into_iter().flatten().collect(),
            Data::Bars { .. } => log.x.then_some(count).into_iter().collect(),
            Data::Points { .. } => [log.x.then(|| of(&self.x)), log.y.then(|| of(y_axis))].into_iter().flatten().collect(),
        };
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// Values (or points) actually drawn.
    pub fn drawn(&self) -> usize {
        match &self.data {
            Data::Histogram { values } => values.len(),
            Data::Bars { bars, other } => bars.iter().map(|b| b.1).sum::<usize>() + other,
            Data::Points { points, .. } => points.len(),
        }
    }

    /// The line under the title: how much of the table this plot covers.
    pub fn caption(&self) -> String {
        let mut parts = vec![format!("{} {}", group_digits(self.drawn()), match &self.data {
            Data::Points { .. } => "points",
            _ => "values",
        })];
        if self.skipped > 0 {
            parts.push(format!("{} empty or unreadable skipped", group_digits(self.skipped)));
        }
        if let Some(total) = self.sampled_from {
            parts.push(format!(
                "a sample of {} of {} rows",
                group_digits(self.rows),
                group_digits(total)
            ));
        }
        parts.join(" · ")
    }
}

/// A plot open on screen: what it is, where it came from, and the cursor.
pub struct PlotSession {
    pub plot: Plot,
    /// The buffer-list identity (`*plot …*`).
    pub id: SourceId,
    /// The table it was drawn from — what `q` goes back to.
    pub origin: SourceId,
    /// Index of the slot the cursor is on ([`layout::Layout::slots`]): a bin,
    /// a bar, or a screen column.  Clamped to the layout on every frame.
    pub cursor: usize,
    /// Which axes are on a log scale.
    pub log: LogAxes,
}

/// Which of a plot's axes are on a log scale, by screen direction — see
/// [`layout::compute`] for what each means per kind of plot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogAxes {
    pub x: bool,
    pub y: bool,
}

// ---------------------------------------------------------------------------
// Building a plot
// ---------------------------------------------------------------------------

/// Read what `req` needs from `source` and build the plot.
pub fn build(source: &dyn TableSource, req: Request) -> Result<Plot, String> {
    let columns = source.columns();
    let name = |c: usize| {
        columns
            .get(c)
            .map(|col| col.name.clone())
            .ok_or_else(|| format!("no column {}", c + 1))
    };
    match req {
        Request::Distribution { col } => {
            let name = name(col)?;
            let ty = columns[col].ty;
            let scan = read_columns(source, &[col], MAX_POINTS)?;
            let values: Vec<&str> = scan.rows.iter().map(|r| r[0].trim()).collect();
            distribution(&name, ty, &values, scan.rows.len(), scan.sampled_from)
        }
        Request::Pair { kind, x, y } => {
            let (x_name, y_name) = (name(x)?, name(y)?);
            let scan = read_columns(source, &[x, y], MAX_POINTS)?;
            let xs: Vec<&str> = scan.rows.iter().map(|r| r[0].trim()).collect();
            let ys: Vec<&str> = scan.rows.iter().map(|r| r[1].trim()).collect();
            pair(
                (&x_name, columns[x].ty, &xs),
                (&y_name, columns[y].ty, &ys),
                kind,
                scan.sampled_from,
            )
        }
    }
}

/// Rows of `cols`, read the way the source can be read.
fn read_columns(source: &dyn TableSource, cols: &[usize], limit: usize) -> Result<crate::table::ColumnScan, String> {
    if let Some(scan) = source.scan_columns(cols, limit) {
        return scan;
    }
    if source.is_windowed() {
        return Err("This source can't be plotted — it is read a window at a time".into());
    }
    let total = source.loaded_rows();
    // An even stride rather than the first `limit` rows: a file sorted by
    // time would otherwise plot only its beginning.
    let picked: Vec<usize> = if total > limit {
        (0..limit).map(|i| i * total / limit).collect()
    } else {
        (0..total).collect()
    };
    Ok(crate::table::ColumnScan {
        rows: picked
            .into_iter()
            .map(|r| cols.iter().map(|&c| source.cell(r, c).unwrap_or("").to_string()).collect())
            .collect(),
        sampled_from: (total > limit).then_some(total),
    })
}

/// How a column's values are read on an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AxisKind {
    Number,
    Time,
    Category,
}

/// Decide how to read a column: its declared type if numeric, otherwise
/// dates if (nearly) every non-empty value parses as one.
fn axis_kind(ty: ColumnType, values: &[&str]) -> AxisKind {
    if ty.is_numeric() {
        return AxisKind::Number;
    }
    let present: Vec<&&str> = values.iter().filter(|v| !v.is_empty()).collect();
    if present.is_empty() {
        return AxisKind::Category;
    }
    // A sample is enough to decide, and keeps this cheap on a big column.
    let probe = present.len().min(2000);
    let step = present.len() / probe;
    let dates = (0..probe).filter(|i| time::parse(present[i * step]).is_some()).count();
    // A stray `n/a` in a date column shouldn't turn it into categories.
    if dates * 100 >= probe * 95 {
        AxisKind::Time
    } else if ty == ColumnType::Text && numbers_fraction(&present) >= 0.95 {
        // A CSV column the sampler typed as text (one odd value early on) but
        // which is numbers.
        AxisKind::Number
    } else {
        AxisKind::Category
    }
}

fn numbers_fraction(values: &[&&str]) -> f64 {
    let n = values.len().min(2000);
    let ok = values[..n].iter().filter(|v| parse_number(v).is_some()).count();
    ok as f64 / n.max(1) as f64
}

/// A value as a number on an axis of `kind`, or `None` to skip it.
fn read(kind: AxisKind, raw: &str) -> Option<f64> {
    match kind {
        AxisKind::Number => parse_number(raw),
        AxisKind::Time => time::parse(raw),
        AxisKind::Category => None,
    }
}

/// A finite number, or `None`.
pub fn parse_number(raw: &str) -> Option<f64> {
    raw.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn axis(name: &str, kind: AxisKind, values: impl Iterator<Item = f64>) -> Axis {
    match kind {
        AxisKind::Time => {
            let mut date_only = true;
            for v in values {
                if v.rem_euclid(86_400.0) != 0.0 {
                    date_only = false;
                    break;
                }
            }
            Axis { name: name.to_string(), time: true, date_only }
        }
        AxisKind::Number | AxisKind::Category => Axis::numeric(name),
    }
}

fn distribution(
    name: &str,
    ty: ColumnType,
    values: &[&str],
    rows: usize,
    sampled_from: Option<usize>,
) -> Result<Plot, String> {
    let kind = axis_kind(ty, values);
    if kind == AxisKind::Category {
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut skipped = 0;
        for v in values {
            if v.is_empty() {
                skipped += 1;
            } else {
                *counts.entry(v).or_insert(0) += 1;
            }
        }
        if counts.is_empty() {
            return Err(format!("Nothing to plot — {name} is empty"));
        }
        let mut all: Vec<(String, usize)> = counts.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        all.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let other = all.iter().skip(MAX_BARS).map(|b| b.1).sum();
        all.truncate(MAX_BARS);
        return Ok(Plot {
            data: Data::Bars { bars: all, other },
            x: Axis::numeric(name),
            y: None,
            rows,
            skipped,
            sampled_from,
        });
    }
    let mut parsed: Vec<f64> = values.iter().filter_map(|v| read(kind, v)).collect();
    if parsed.is_empty() {
        return Err(format!("Nothing to plot — {name} has no readable values"));
    }
    parsed.sort_unstable_by(f64::total_cmp);
    let skipped = values.len() - parsed.len();
    Ok(Plot {
        x: axis(name, kind, parsed.iter().copied()),
        data: Data::Histogram { values: parsed },
        y: None,
        rows,
        skipped,
        sampled_from,
    })
}

type Column<'a> = (&'a str, ColumnType, &'a [&'a str]);

fn pair(
    (x_name, x_ty, xs): Column,
    (y_name, y_ty, ys): Column,
    kind: Option<PairKind>,
    sampled_from: Option<usize>,
) -> Result<Plot, String> {
    let x_kind = axis_kind(x_ty, xs);
    let y_kind = axis_kind(y_ty, ys);
    if x_kind == AxisKind::Category {
        return Err(format!("{x_name} is neither numbers nor dates, so it can't be an axis"));
    }
    if y_kind == AxisKind::Category {
        return Err(format!("{y_name} is neither numbers nor dates, so it can't be plotted against {x_name}"));
    }
    let mut points: Vec<(f64, f64)> = xs
        .iter()
        .zip(ys)
        .filter_map(|(x, y)| Some((read(x_kind, x)?, read(y_kind, y)?)))
        .collect();
    if points.is_empty() {
        return Err(format!("Nothing to plot — no row has both {x_name} and {y_name}"));
    }
    // Before sorting: whether x already rose row by row (a step counter, a
    // timestamp), which is what makes a line the natural reading.
    let ordered = points.windows(2).all(|w| w[0].0 <= w[1].0);
    let line = match kind {
        Some(PairKind::Line) => true,
        Some(PairKind::Scatter) => false,
        None => x_kind == AxisKind::Time || ordered,
    };
    // Stable, so points sharing an x keep their row order along a line.
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    let skipped = xs.len() - points.len();
    Ok(Plot {
        x: axis(x_name, x_kind, points.iter().map(|p| p.0)),
        y: Some(axis(y_name, y_kind, points.iter().map(|p| p.1))),
        data: Data::Points { points, line },
        rows: xs.len(),
        skipped,
        sampled_from,
    })
}

// ---------------------------------------------------------------------------
// Number formatting
// ---------------------------------------------------------------------------

/// A value at readable precision: integers as integers, six significant
/// digits otherwise, scientific notation at the extremes.
pub fn format_value(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    let a = v.abs();
    if a != 0.0 && !(1e-4..1e15).contains(&a) {
        return format!("{v:.4e}");
    }
    if v.fract() == 0.0 {
        return format!("{v:.0}");
    }
    let digits = (5 - a.log10().floor() as i32).clamp(0, 10) as usize;
    let s = format!("{v:.digits$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

/// `1234567` → `1,234,567`.
pub fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::MemSource;

    fn src() -> MemSource {
        MemSource::new(
            &["day", "sales", "city", "step"],
            &[
                &["2024-01-03", "5", "oslo", "1"],
                &["2024-01-01", "3", "lima", "2"],
                &["2024-01-02", "", "oslo", "3"],
                &["n/a", "4", "", "4"],
            ],
        )
    }

    #[test]
    fn a_numeric_column_is_a_sorted_histogram_that_counts_what_it_skipped() {
        let p = build(&src(), Request::Distribution { col: 1 }).unwrap();
        assert_eq!(p.data, Data::Histogram { values: vec![3.0, 4.0, 5.0] });
        assert_eq!((p.rows, p.skipped), (4, 1));
        assert!(!p.x.time);
        assert_eq!(p.title(), "histogram of sales");
    }

    #[test]
    fn a_text_column_is_value_counts_most_frequent_first() {
        let p = build(&src(), Request::Distribution { col: 2 }).unwrap();
        assert_eq!(
            p.data,
            Data::Bars { bars: vec![("oslo".into(), 2), ("lima".into(), 1)], other: 0 }
        );
        assert_eq!(p.skipped, 1);
    }

    #[test]
    fn dates_are_an_axis_and_a_pair_over_dates_is_a_line() {
        // Three of four values are dates: not enough to call the column dates.
        assert!(matches!(build(&src(), Request::Distribution { col: 0 }).unwrap().data, Data::Bars { .. }));

        let s = MemSource::new(
            &["day", "sales"],
            &[&["2024-01-03", "5"], &["2024-01-01", "3"], &["2024-01-02", "4"]],
        );
        let p = build(&s, Request::Pair { kind: None, x: 0, y: 1 }).unwrap();
        assert!(p.x.time && p.x.date_only);
        let Data::Points { points, line } = &p.data else { panic!("points") };
        assert!(*line, "a date axis reads as a line");
        // Sorted by x, whatever the row order was.
        assert_eq!(points.iter().map(|p| p.1).collect::<Vec<_>>(), vec![3.0, 4.0, 5.0]);
        assert_eq!(p.title(), "sales by day");
    }

    #[test]
    fn the_pair_kind_is_picked_from_the_data_unless_asked_for() {
        // `step` rises row by row: a line.
        let p = build(&src(), Request::Pair { kind: None, x: 3, y: 1 }).unwrap();
        assert_eq!(p.kind_name(), "line");
        // `sales` against itself out of row order: a scatter.
        let p = build(&src(), Request::Pair { kind: None, x: 1, y: 3 }).unwrap();
        assert_eq!(p.kind_name(), "scatter");
        let p = build(&src(), Request::Pair { kind: Some(PairKind::Line), x: 1, y: 3 }).unwrap();
        assert_eq!(p.kind_name(), "line");
        // Rows missing either value are skipped, and counted.
        assert_eq!(p.skipped, 1);
    }

    #[test]
    fn a_text_axis_is_refused_with_a_reason() {
        let err = build(&src(), Request::Pair { kind: None, x: 2, y: 1 }).unwrap_err();
        assert!(err.contains("city"), "{err}");
    }

    #[test]
    fn a_big_table_is_read_at_a_stride_and_says_so() {
        let rows: Vec<Vec<String>> = (0..10).map(|i| vec![i.to_string()]).collect();
        let cols = vec![crate::table::Column { name: "n".into(), ty: ColumnType::Int, width_hint: 1 }];
        let s = MemSource::with_columns(cols, rows, String::new());
        let scan = read_columns(&s, &[0], 4).unwrap();
        assert_eq!(scan.sampled_from, Some(10));
        let firsts: Vec<&str> = scan.rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(firsts, vec!["0", "2", "5", "7"]);
    }

    #[test]
    fn values_format_readably() {
        assert_eq!(format_value(3.0), "3");
        assert_eq!(format_value(2.5), "2.5");
        assert_eq!(format_value(1.0 / 3.0), "0.333333");
        assert_eq!(format_value(123456.789), "123457");
        assert_eq!(format_value(1e20), "1.0000e20");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(12), "12");
    }
}
