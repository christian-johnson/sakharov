//! `/` in the grid: which cells contain the query.
//!
//! A match is a **cell**, not a character range: the grid draws a value
//! truncated to its column, so a substring position inside it would point at
//! text that may not even be on screen.  Highlighting the cell and putting the
//! cursor on it is what the grid can show truthfully.
//!
//! Matching is a case-insensitive substring test against the cell's text —
//! the same text the grid draws, which for a DuckDB source is the value cast
//! to `VARCHAR`.  Two executions share that definition: [`find_local`] reads
//! the source cell by cell, and a windowed source pushes the same test down to
//! its engine ([`TableSource::find_cells`]).  They must agree, and a test in
//! `duck` pins that they do.

use super::TableSource;

/// Most cells a search records.  Past this the search says so rather than
/// holding an unbounded list: a query of `e` over a million-row table matches
/// most of it.  `n`/`N` still reach every match — stepping out of the cells
/// a search covered searches again from the cursor ([`Step::Unknown`]).
pub const MAX_HITS: usize = 1_000_000;

/// A cell position past every real one: "the end of the table".
pub const END: (usize, usize) = (usize::MAX, usize::MAX);

/// Which rows a search reads, and from which end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    /// Rows `r..`, top down.  Cut short, it holds the matches nearest row `r`.
    From(usize),
    /// Rows `..=r` (every row for `None`), bottom up.  Cut short, it holds the
    /// matches nearest row `r` — what `N` needs, which a top-down search cut
    /// short could not supply.
    Through(Option<usize>),
}

/// The cells that matched, in row-major order (row, then column), and the
/// stretch of the table the search answers for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hits {
    pub cells: Vec<(usize, usize)>,
    /// True when the search stopped at its limit, so the table has matches
    /// outside `lo..=hi` that `cells` doesn't hold.
    pub truncated: bool,
    /// Every match in `lo..=hi` (cell positions, row-major) is in `cells`.
    lo: (usize, usize),
    hi: (usize, usize),
}

impl Default for Hits {
    /// No matches anywhere.
    fn default() -> Self {
        Self { cells: Vec::new(), truncated: false, lo: (0, 0), hi: END }
    }
}

/// Where `n`/`N` go from a cell, as far as one search can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The hit at this index of `cells`.
    Hit(usize),
    /// No match between the cell and that end of the table: wrap around.
    Wrap,
    /// The answer lies outside what this search covered: search again.
    Unknown,
}

impl Hits {
    /// The hits of a scan, in the order `scan` met them.
    pub fn new(mut cells: Vec<(usize, usize)>, scan: Scan, truncated: bool) -> Self {
        let (lo, hi) = match scan {
            Scan::From(row) => {
                let hi = if truncated { cells.last().copied().unwrap_or((row, 0)) } else { END };
                ((row, 0), hi)
            }
            Scan::Through(last) => {
                cells.reverse();
                let hi = last.map_or(END, |row| (row, usize::MAX));
                let lo = if truncated { cells.first().copied().unwrap_or(hi) } else { (0, 0) };
                (lo, hi)
            }
        };
        Self { cells, truncated, lo, hi }
    }

    /// True when `(row, col)` is a match — what the renderer asks per cell.
    pub fn contains(&self, row: usize, col: usize) -> bool {
        self.cells.binary_search(&(row, col)).is_ok()
    }

    /// The hit to land on when searching from `at`.
    ///
    /// `inclusive` takes `at` itself if it is a hit, which is what typing a
    /// query wants (the cell you started on is a fine answer); `n`/`N` pass
    /// false so they always move.
    pub fn step(&self, at: (usize, usize), forward: bool, inclusive: bool) -> Step {
        if !(self.lo <= at && at <= self.hi) {
            return Step::Unknown;
        }
        if forward {
            let first = if inclusive {
                self.cells.partition_point(|&c| c < at)
            } else {
                self.cells.partition_point(|&c| c <= at)
            };
            if first < self.cells.len() {
                Step::Hit(first)
            } else if self.hi == END {
                Step::Wrap
            } else {
                Step::Unknown
            }
        } else {
            let after = if inclusive {
                self.cells.partition_point(|&c| c <= at)
            } else {
                self.cells.partition_point(|&c| c < at)
            };
            match after.checked_sub(1) {
                Some(idx) => Step::Hit(idx),
                None if self.lo == (0, 0) => Step::Wrap,
                None => Step::Unknown,
            }
        }
    }

    /// How hit `idx` reads in a message: `3/12`, `3/1000000+`, or `?/1000000+`
    /// when the search began past the top and so can't number its hits.
    pub fn ordinal(&self, idx: usize) -> String {
        if self.lo == (0, 0) {
            format!("{}/{}", idx + 1, self.count_label())
        } else {
            format!("?/{}+", self.cells.len())
        }
    }

    /// How the count reads in a message: `12`, or `1000000+` when the table
    /// may hold more matches than were recorded.
    pub fn count_label(&self) -> String {
        if self.truncated || self.lo != (0, 0) || self.hi != END {
            format!("{}+", self.cells.len())
        } else {
            self.cells.len().to_string()
        }
    }
}

/// The form a query is matched in: lowercased, so matching is case-insensitive.
///
/// Full Unicode lowercasing rather than ASCII folding, because that is what the
/// engine's `lower()` does and the two executions have to agree.
pub fn needle(query: &str) -> String {
    query.to_lowercase()
}

/// True when `cell` contains `needle` (already [`needle`]-folded).
pub fn cell_matches(cell: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    if needle.is_ascii() && cell.is_ascii() {
        // The common case, without allocating a lowered copy of every cell.
        let (hay, pat) = (cell.as_bytes(), needle.as_bytes());
        return hay.len() >= pat.len()
            && hay.windows(pat.len()).any(|w| w.eq_ignore_ascii_case(pat));
    }
    cell.to_lowercase().contains(needle)
}

/// Every matching cell of `source` in the rows `scan` names, by reading it.
/// Only correct for a source that holds its rows — a windowed one answers for
/// the screenful it has.
pub fn find_local(source: &dyn TableSource, needle: &str, scan: Scan, limit: usize) -> Hits {
    let cols = source.columns().len();
    let rows = source.loaded_rows();
    let mut cells = Vec::new();
    let mut truncated = false;
    let mut visit = |row: usize, col: usize| -> bool {
        if source.cell(row, col).is_some_and(|text| cell_matches(text, needle)) {
            if cells.len() == limit {
                truncated = true;
                return false;
            }
            cells.push((row, col));
        }
        true
    };
    match scan {
        Scan::From(first) => 'rows: for row in first..rows {
            for col in 0..cols {
                if !visit(row, col) {
                    break 'rows;
                }
            }
        },
        Scan::Through(last) => {
            let end = last.map_or(rows, |r| r.saturating_add(1).min(rows));
            'rows: for row in (0..end).rev() {
                for col in (0..cols).rev() {
                    if !visit(row, col) {
                        break 'rows;
                    }
                }
            }
        }
    }
    Hits::new(cells, scan, truncated)
}

/// Search `source` the way it can be searched: pushed down when the source
/// knows how, read locally when it holds its rows, refused when it does
/// neither (searching only the window would report "no matches" for a value
/// that is simply not on screen).
pub fn find(source: &dyn TableSource, needle: &str, scan: Scan, limit: usize) -> Result<Hits, String> {
    if let Some(pushed) = source.find_cells(needle, scan, limit) {
        return pushed;
    }
    if source.is_windowed() {
        return Err("This source can't be searched — it is read a window at a time".into());
    }
    Ok(find_local(source, needle, scan, limit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::MemSource;

    fn grid() -> MemSource {
        MemSource::new(
            &["city", "note"],
            &[&["Oslo", "cold"], &["Bergen", "rain"], &["OSLO", "Oslo again"], &["Åre", "ÅRE"]],
        )
    }

    #[test]
    fn matching_is_case_insensitive_and_by_substring() {
        assert!(cell_matches("Oslo", &needle("osl")));
        assert!(cell_matches("OSLO", &needle("oSl")));
        assert!(!cell_matches("Bergen", &needle("osl")));
        assert!(!cell_matches("", &needle("a")));
        // An empty query matches nothing, rather than every cell.
        assert!(!cell_matches("Oslo", ""));
        // Beyond ASCII too.
        assert!(cell_matches("ÅRE", &needle("åre")));
    }

    #[test]
    fn hits_are_cells_in_row_major_order() {
        let hits = find_local(&grid(), &needle("oslo"), Scan::From(0), MAX_HITS);
        assert_eq!(hits.cells, vec![(0, 0), (2, 0), (2, 1)]);
        assert!(!hits.truncated);
        assert!(hits.contains(2, 1));
        assert!(!hits.contains(1, 0));
    }

    #[test]
    fn a_search_stops_at_its_limit_and_says_so() {
        let hits = find_local(&grid(), &needle("o"), Scan::From(0), 2);
        assert_eq!(hits.cells.len(), 2);
        assert!(hits.truncated);
        assert_eq!(hits.count_label(), "2+");
    }

    #[test]
    fn step_moves_within_a_complete_search_and_wraps_at_its_ends() {
        let hits = Hits::new(vec![(0, 0), (2, 0), (2, 1)], Scan::From(0), false);
        // Typing: the cell you are on counts.
        assert_eq!(hits.step((2, 0), true, true), Step::Hit(1));
        // `n`: always moves on.
        assert_eq!(hits.step((2, 0), true, false), Step::Hit(2));
        // Past the last hit there is nothing more to the end of the table.
        assert_eq!(hits.step((2, 1), true, false), Step::Wrap);
        assert_eq!(hits.step(END, true, true), Step::Wrap);
        // Backward.
        assert_eq!(hits.step((2, 0), false, false), Step::Hit(0));
        assert_eq!(hits.step((0, 0), false, false), Step::Wrap);
        assert_eq!(hits.step(END, false, true), Step::Hit(2));
        assert_eq!(hits.step((1, 5), false, true), Step::Hit(0));
        assert_eq!(Hits::default().step((0, 0), true, true), Step::Wrap);
        assert_eq!(hits.ordinal(1), "2/3");
    }

    /// A search cut short answers only for the cells it covered; past them
    /// the caller has to search again rather than wrap to the top.
    #[test]
    fn a_truncated_search_says_when_it_does_not_know() {
        let top = find_local(&grid(), &needle("o"), Scan::From(0), 2);
        assert_eq!(top.cells, vec![(0, 0), (0, 1)]);
        assert_eq!(top.step((0, 0), true, false), Step::Hit(1));
        assert_eq!(top.step((0, 1), true, false), Step::Unknown);
        assert_eq!(top.step((3, 0), false, false), Step::Unknown);
        assert_eq!(top.ordinal(1), "2/2+");

        // From the bottom up: the two matches nearest the end, in row order.
        let bottom = find_local(&grid(), &needle("o"), Scan::Through(None), 2);
        assert_eq!(bottom.cells, vec![(2, 0), (2, 1)]);
        assert_eq!(bottom.step(END, false, true), Step::Hit(1));
        assert_eq!(bottom.step((2, 1), false, false), Step::Hit(0));
        assert_eq!(bottom.step((2, 0), false, false), Step::Unknown);
        assert_eq!(bottom.step((3, 1), true, false), Step::Wrap);
        assert_eq!(bottom.ordinal(0), "?/2+");

        // Bounded above: rows up to 1 only.
        let upto = find_local(&grid(), &needle("o"), Scan::Through(Some(1)), MAX_HITS);
        assert_eq!(upto.cells, vec![(0, 0), (0, 1)]);
        assert_eq!(upto.step((1, 0), false, false), Step::Hit(1));
        assert_eq!(upto.step((1, 0), true, false), Step::Unknown);

        // From a row down.
        let from = find_local(&grid(), &needle("o"), Scan::From(2), MAX_HITS);
        assert_eq!(from.cells, vec![(2, 0), (2, 1)]);
        assert_eq!(from.step((2, 1), true, false), Step::Wrap);
        assert_eq!(from.step((2, 0), false, false), Step::Unknown);
    }

    #[test]
    fn a_windowed_source_without_pushdown_is_refused_not_half_searched() {
        struct Windowed(MemSource);
        impl TableSource for Windowed {
            fn columns(&self) -> &[crate::table::Column] { self.0.columns() }
            fn row_count(&self) -> Option<usize> { self.0.row_count() }
            fn loaded_rows(&self) -> usize { self.0.loaded_rows() }
            fn cell(&self, r: usize, c: usize) -> Option<&str> { self.0.cell(r, c) }
            fn describe(&self) -> String { String::new() }
            fn is_windowed(&self) -> bool { true }
        }
        assert!(find(&Windowed(grid()), "oslo", Scan::From(0), MAX_HITS).is_err());
        assert_eq!(find(&grid(), "oslo", Scan::From(0), MAX_HITS).unwrap().cells.len(), 3);
    }
}
