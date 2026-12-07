//! Dates and timestamps as plot coordinates: seconds since 1970-01-01, in
//! whatever zone the data was written in (an explicit offset is honoured).
//!
//! Hand-written rather than a date crate: the formats a data file writes a date
//! in are few (ISO 8601 and the `YYYY/MM/DD` variant), and the calendar
//! arithmetic is two well-known functions.

const DAY: f64 = 86_400.0;

/// Days from 1970-01-01 to the given civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count from 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

fn digits(s: &str, n: usize) -> Option<i64> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// `YYYY-MM-DD`, optionally followed by `[T ]HH:MM[:SS[.frac]]` and a zone
/// (`Z`, `±HH`, `±HH:MM`, `±HHMM`).  `/` works as the date separator too.
pub fn parse(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.len() < 10 || !s.is_char_boundary(10) {
        return None;
    }
    let (date, rest) = s.split_at(10);
    if !date.is_ascii() {
        return None;
    }
    let sep = date.as_bytes()[4];
    if !(sep == b'-' || sep == b'/') || date.as_bytes()[7] != sep {
        return None;
    }
    let y = digits(&date[0..4], 4)?;
    let m = digits(&date[5..7], 2)?;
    let d = digits(&date[8..10], 2)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) as f64 * DAY;
    let rest = rest.strip_prefix(['T', ' ']).unwrap_or(rest);
    if rest.is_empty() {
        return Some(secs);
    }

    // Time of day, then an optional zone.
    let zone_at = rest
        .char_indices()
        .skip(1)
        .find(|(_, c)| matches!(c, '+' | '-' | 'Z'))
        .map_or(rest.len(), |(i, _)| i);
    let (clock, zone) = rest.split_at(zone_at);
    let mut parts = clock.split(':');
    let h = digits(parts.next()?, 2)?;
    let mi = digits(parts.next()?, 2)?;
    let sec: f64 = match parts.next() {
        Some(s) => {
            let whole = s.split('.').next()?;
            digits(whole, 2)?;
            s.parse().ok()?
        }
        None => 0.0,
    };
    if parts.next().is_some() || h > 23 || mi > 59 || sec >= 61.0 {
        return None;
    }
    secs += (h * 3600 + mi * 60) as f64 + sec;

    match zone {
        "" | "Z" => {}
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let body = z[1..].replace(':', "");
            let (zh, zm) = match body.len() {
                2 => (digits(&body, 2)?, 0),
                4 => (digits(&body[..2], 2)?, digits(&body[2..], 2)?),
                _ => return None,
            };
            secs -= (sign * (zh * 3600 + zm * 60)) as f64;
        }
    }
    Some(secs)
}

/// An instant as text: `2024-03-05`, or with its time of day.
pub fn format(secs: f64, date_only: bool) -> String {
    let days = (secs / DAY).floor();
    let (y, m, d) = civil_from_days(days as i64);
    if date_only {
        return format!("{y:04}-{m:02}-{d:02}");
    }
    let tod = secs - days * DAY;
    let (h, mi, s) = ((tod / 3600.0) as i64, ((tod % 3600.0) / 60.0) as i64, tod % 60.0);
    if s.fract() == 0.0 {
        format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{:02}", s as i64)
    } else {
        format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:06.3}")
    }
}

/// A tick spacing on a time axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Seconds(f64),
    Months(i64),
}

/// The candidate spacings, finest first.  Months and years land on the first
/// of the month, which is what anyone reading a date axis expects.
const STEPS: &[Step] = &[
    Step::Seconds(1.0),
    Step::Seconds(5.0),
    Step::Seconds(15.0),
    Step::Seconds(30.0),
    Step::Seconds(60.0),
    Step::Seconds(300.0),
    Step::Seconds(900.0),
    Step::Seconds(1800.0),
    Step::Seconds(3600.0),
    Step::Seconds(3.0 * 3600.0),
    Step::Seconds(6.0 * 3600.0),
    Step::Seconds(12.0 * 3600.0),
    Step::Seconds(DAY),
    Step::Seconds(2.0 * DAY),
    Step::Seconds(7.0 * DAY),
    Step::Seconds(14.0 * DAY),
    Step::Months(1),
    Step::Months(2),
    Step::Months(3),
    Step::Months(6),
    Step::Months(12),
    Step::Months(24),
    Step::Months(60),
    Step::Months(120),
    Step::Months(240),
    Step::Months(600),
    Step::Months(1200),
];

impl Step {
    fn approx_secs(self) -> f64 {
        match self {
            Step::Seconds(s) => s,
            Step::Months(m) => m as f64 * 30.44 * DAY,
        }
    }

    /// The label format this spacing needs.
    fn label(self, secs: f64) -> String {
        let days = (secs / DAY).floor();
        let (y, m, d) = civil_from_days(days as i64);
        let tod = secs - days * DAY;
        let (h, mi, s) = ((tod / 3600.0) as i64, ((tod % 3600.0) / 60.0) as i64, (tod % 60.0) as i64);
        match self {
            Step::Months(n) if n >= 12 => format!("{y:04}"),
            Step::Months(_) => format!("{y:04}-{m:02}"),
            Step::Seconds(s_) if s_ >= DAY => format!("{y:04}-{m:02}-{d:02}"),
            Step::Seconds(s_) if s_ >= 60.0 => format!("{m:02}-{d:02} {h:02}:{mi:02}"),
            Step::Seconds(_) => format!("{h:02}:{mi:02}:{s:02}"),
        }
    }
}

/// Ticks for `[lo, hi]` at most `max` of them: `(value, label)`.
pub fn ticks(lo: f64, hi: f64, max: usize) -> Vec<(f64, String)> {
    let max = max.max(1);
    let span = (hi - lo).max(1.0);
    let step = STEPS
        .iter()
        .copied()
        .find(|s| span / s.approx_secs() <= max as f64)
        .unwrap_or(Step::Months(12 * 1000));
    let mut out = Vec::new();
    match step {
        Step::Seconds(s) => {
            let mut t = (lo / s).ceil() * s;
            while t <= hi && out.len() <= max {
                out.push((t, step.label(t)));
                t += s;
            }
        }
        Step::Months(n) => {
            let (y, m, _) = civil_from_days((lo / DAY).floor() as i64);
            // Months since year 0, rounded up to a multiple of the step.
            let mut idx = y * 12 + (m - 1);
            idx = idx.div_euclid(n) * n;
            loop {
                let t = days_from_civil(idx.div_euclid(12), idx.rem_euclid(12) + 1, 1) as f64 * DAY;
                if t > hi || out.len() > max {
                    break;
                }
                if t >= lo {
                    out.push((t, step.label(t)));
                }
                idx += n;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_timestamps_parse_to_epoch_seconds() {
        assert_eq!(parse("1970-01-01"), Some(0.0));
        assert_eq!(parse("1970-01-02"), Some(DAY));
        assert_eq!(parse("2000/03/01"), parse("2000-03-01"));
        assert_eq!(parse("2024-02-29 12:30:00"), Some(parse("2024-02-29").unwrap() + 45_000.0));
        assert_eq!(parse("2024-02-29T12:30"), parse("2024-02-29 12:30:00"));
        assert_eq!(parse("1970-01-01T00:00:01.5Z"), Some(1.5));
        // An offset is honoured: 02:00 at +02:00 is midnight UTC.
        assert_eq!(parse("1970-01-01 02:00:00+02:00"), Some(0.0));
        assert_eq!(parse("1970-01-01 02:00:00+02"), Some(0.0));
        assert_eq!(parse("1969-12-31 22:00:00-0200"), Some(0.0));
        for bad in ["", "2024", "2024-13-01", "20240101", "2024-01-01 25:00", "abc-de-fg", "2024-01-01x", "2024-01-01é", "2024-0é-01"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_calendar_round_trips() {
        for days in [-1_000_000, -1, 0, 59, 60, 11_016, 19_782, 2_000_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(format(parse("2024-03-05").unwrap(), true), "2024-03-05");
        assert_eq!(format(parse("2024-03-05 07:08:09").unwrap(), false), "2024-03-05 07:08:09");
    }

    #[test]
    fn month_ticks_land_on_the_first_of_the_month() {
        let lo = parse("2023-01-15").unwrap();
        let hi = parse("2024-01-15").unwrap();
        let ticks = ticks(lo, hi, 6);
        assert!(!ticks.is_empty() && ticks.len() <= 7);
        for (t, label) in &ticks {
            assert!(*t >= lo && *t <= hi);
            assert!(format(*t, true).ends_with("-01"), "{label}");
        }
        // A span of hours gets clock labels.
        let day = parse("2024-01-01").unwrap();
        let hours = super::ticks(day, day + 6.0 * 3600.0, 4);
        assert!(hours.iter().all(|(_, l)| l.contains(':')), "{hours:?}");
    }
}
