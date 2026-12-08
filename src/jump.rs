use ropey::{Rope, RopeSlice};

/// Targets on one line are never closer than this many chars.
const MIN_GAP: usize = 4;
/// Words longer than this get extra targets inside them.
const LONG_WORD: usize = 12;
/// Rough spacing of the extra targets inside a long word.
const SPLIT_EVERY: usize = 8;

/// Collect char-index positions of every jump target in the visible row range.
///
/// A target is the start of each word (a run of alphanumerics or `_`), plus
/// evenly spaced points inside words longer than `LONG_WORD`. Punctuation-only
/// tokens (`)`, `->`, `"""`) are targets only where no word target is nearby.
/// Targets on a line are kept at least `MIN_GAP` chars apart, earlier first.
pub fn visible_word_starts(rope: &Rope, scroll_row: usize, visible_rows: usize) -> Vec<usize> {
    let end_row = (scroll_row + visible_rows).min(rope.len_lines());
    let mut positions = Vec::new();
    for line_idx in scroll_row..end_row {
        let line_start = rope.line_to_char(line_idx);
        positions.extend(line_targets(rope.line(line_idx)).into_iter().map(|off| line_start + off));
    }
    positions
}

/// Jump targets of one line, as sorted char offsets from the line start.
fn line_targets(line: RopeSlice) -> Vec<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut words = Vec::new();
    let mut punct_tokens = Vec::new();
    // Open runs: (start, has a word char) for the whitespace-delimited token,
    // and the start of the current word.
    let mut token: Option<(usize, bool)> = None;
    let mut word: Option<usize> = None;

    for (off, c) in line.chars().chain(std::iter::once(' ')).enumerate() {
        if !is_word(c) {
            if let Some(start) = word.take() {
                push_word(&mut words, start, off);
            }
        } else if word.is_none() {
            word = Some(off);
        }
        if c.is_whitespace() {
            if let Some((start, false)) = token.take() {
                punct_tokens.push(start);
            }
        } else {
            let tok = token.get_or_insert((off, false));
            tok.1 |= is_word(c);
        }
    }

    let mut kept: Vec<usize> = Vec::with_capacity(words.len());
    for pos in words {
        if kept.last().map_or(true, |&last| pos >= last + MIN_GAP) {
            kept.push(pos);
        }
    }
    for pos in punct_tokens {
        let i = kept.partition_point(|&k| k < pos);
        let clear_before = i == 0 || pos >= kept[i - 1] + MIN_GAP;
        let clear_after = kept.get(i).map_or(true, |&next| next >= pos + MIN_GAP);
        if clear_before && clear_after {
            kept.insert(i, pos);
        }
    }
    kept
}

/// Push the targets of the word spanning `start..end`: its start, plus evenly
/// spaced interior points when it is long.
fn push_word(out: &mut Vec<usize>, start: usize, end: usize) {
    let len = end - start;
    out.push(start);
    if len > LONG_WORD {
        let pieces = len.div_ceil(SPLIT_EVERY);
        out.extend((1..pieces).map(|i| start + len * i / pieces));
    }
}

/// Assign 2-char labels to positions using the given key alphabet.
/// Supports up to `keys.len()²` targets (26 keys → 676 targets).
pub fn generate_labels(positions: &[usize], keys: &[char]) -> Vec<(usize, String)> {
    if keys.is_empty() {
        return vec![];
    }
    let k = keys.len();
    positions
        .iter()
        .take(k * k)
        .enumerate()
        .map(|(i, &pos)| {
            let first = keys[i / k];
            let second = keys[i % k];
            (pos, format!("{first}{second}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(line: &str) -> Vec<usize> {
        line_targets(Rope::from_str(line).slice(..))
    }

    #[test]
    fn every_word_start_is_a_target() {
        assert_eq!(targets("def foo(bar, baz):\n"), vec![0, 4, 8, 13]);
    }

    #[test]
    fn targets_are_never_closer_than_the_minimum_gap() {
        let t = targets(r#"  print("\x1b[31m{msg}\x1b[0m")"#);
        assert!(t.windows(2).all(|w| w[1] - w[0] >= MIN_GAP), "{t:?}");
        assert_eq!(t[0], 2, "indentation is skipped");
    }

    #[test]
    fn a_long_word_gets_interior_targets() {
        let t = targets("abcdefghijklmnopqrstuvwxyz x");
        assert_eq!(t, vec![0, 6, 13, 19, 27]);
    }

    #[test]
    fn punctuation_tokens_fill_gaps_but_never_crowd_words() {
        // `)` alone on a line is a target; `#` right before a word is not.
        assert_eq!(targets("    )\n"), vec![4]);
        assert_eq!(targets("# comment\n"), vec![2]);
    }
}
