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
/// most of it, and nobody is going to press `n` that many times.
pub const MAX_HITS: usize = 1_000_000;

/// The cells that matched, in row-major order (row, then column).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hits {
    pub cells: Vec<(usize, usize)>,
    /// True when the search stopped at its limit, so `cells` is a prefix.
    pub truncated: bool,
}

impl Hits {
    /// True when `(row, col)` is a match — what the renderer asks per cell.
    pub fn contains(&self, row: usize, col: usize) -> bool {
        self.cells.binary_search(&(row, col)).is_ok()
    }

    /// Index of the hit to land on when searching from `at`.
    ///
    /// `inclusive` takes `at` itself if it is a hit, which is what typing a
    /// query wants (the cell you started on is a fine answer); `n`/`N` pass
    /// false so they always move.  Wraps past either end.
    pub fn nearest(&self, at: (usize, usize), forward: bool, inclusive: bool) -> Option<usize> {
        if self.cells.is_empty() {
            return None;
        }
        let idx = if forward {
            let first = if inclusive {
                self.cells.partition_point(|&c| c < at)
            } else {
                self.cells.partition_point(|&c| c <= at)
            };
            if first == self.cells.len() { 0 } else { first }
        } else {
            let after = if inclusive {
                self.cells.partition_point(|&c| c <= at)
            } else {
                self.cells.partition_point(|&c| c < at)
            };
            after.checked_sub(1).unwrap_or(self.cells.len() - 1)
        };
        Some(idx)
    }

    /// How the count reads in a message: `12` or `1000000+`.
    pub fn count_label(&self) -> String {
        if self.truncated {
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

/// Every matching cell of `source`, by reading it.  Only correct for a source
/// that holds its rows — a windowed one answers for the screenful it has.
pub fn find_local(source: &dyn TableSource, needle: &str, limit: usize) -> Hits {
    let mut hits = Hits::default();
    let cols = source.columns().len();
    for row in 0..source.loaded_rows() {
        for col in 0..cols {
            if source.cell(row, col).is_some_and(|text| cell_matches(text, needle)) {
                if hits.cells.len() == limit {
                    hits.truncated = true;
                    return hits;
                }
                hits.cells.push((row, col));
            }
        }
    }
    hits
}

/// Search `source` the way it can be searched: pushed down when the source
/// knows how, read locally when it holds its rows, refused when it does
/// neither (searching only the window would report "no matches" for a value
/// that is simply not on screen).
pub fn find(source: &dyn TableSource, needle: &str, limit: usize) -> Result<Hits, String> {
    if let Some(pushed) = source.find_cells(needle, limit) {
        return pushed;
    }
    if source.is_windowed() {
        return Err("This source can't be searched — it is read a window at a time".into());
    }
    Ok(find_local(source, needle, limit))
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
        let hits = find_local(&grid(), &needle("oslo"), MAX_HITS);
        assert_eq!(hits.cells, vec![(0, 0), (2, 0), (2, 1)]);
        assert!(!hits.truncated);
        assert!(hits.contains(2, 1));
        assert!(!hits.contains(1, 0));
    }

    #[test]
    fn a_search_stops_at_its_limit_and_says_so() {
        let hits = find_local(&grid(), &needle("o"), 2);
        assert_eq!(hits.cells.len(), 2);
        assert!(hits.truncated);
        assert_eq!(hits.count_label(), "2+");
    }

    #[test]
    fn nearest_wraps_and_respects_inclusive() {
        let hits = Hits { cells: vec![(0, 0), (2, 0), (2, 1)], truncated: false };
        // Typing: the cell you are on counts.
        assert_eq!(hits.nearest((2, 0), true, true), Some(1));
        // `n`: always moves on.
        assert_eq!(hits.nearest((2, 0), true, false), Some(2));
        // Past the last hit wraps to the first.
        assert_eq!(hits.nearest((2, 1), true, false), Some(0));
        // Backward.
        assert_eq!(hits.nearest((2, 0), false, false), Some(0));
        assert_eq!(hits.nearest((0, 0), false, false), Some(2));
        assert_eq!(hits.nearest((1, 5), false, true), Some(0));
        assert_eq!(Hits::default().nearest((0, 0), true, true), None);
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
        assert!(find(&Windowed(grid()), "oslo", MAX_HITS).is_err());
        assert_eq!(find(&grid(), "oslo", MAX_HITS).unwrap().cells.len(), 3);
    }
}
