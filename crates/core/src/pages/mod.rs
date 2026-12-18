//! One query per screen. Each returns a self-contained, comparable snapshot
//! (`PartialEq`), so the UI can swap it in only when something really changed.

pub mod model_card;
pub mod models;
pub mod overview;

use jiff::Timestamp;

/// `YYYY-MM-DD` of an epoch-ms instant, in UTC (days are UTC everywhere).
pub(crate) fn utc_date(ms: i64) -> String {
    Timestamp::from_millisecond(ms)
        .map(|t| t.strftime("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| "1970-01-01".into())
}

/// The UTC day after `date` (`YYYY-MM-DD`).
pub(crate) fn next_date(date: &str) -> String {
    date.parse::<jiff::civil::Date>()
        .ok()
        .and_then(|d| d.tomorrow().ok())
        .map(|d| d.to_string())
        .unwrap_or_else(|| "9999-12-31".into())
}

/// Whole days from `from` to `to` (`YYYY-MM-DD`), negative when `to` is earlier.
pub(crate) fn days_between(from: &str, to: &str) -> Option<i64> {
    let a = from.parse::<jiff::civil::Date>().ok()?;
    let b = to.parse::<jiff::civil::Date>().ok()?;
    Some(a.until(b).ok()?.get_days() as i64)
}

/// Idle runs shorter than this stay as empty days: a long weekend reads as
/// rhythm, a fortnight off as a hole worth folding (TT1's `MIN_QUIET_RUN`).
pub const MIN_QUIET_RUN: usize = 3;

/// One column of a daily chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// The day at this index (it may be idle: a gap shorter than
    /// [`MIN_QUIET_RUN`]).
    Day(usize),
    /// `days` idle days from index `first`, folded into one column.
    Quiet { first: usize, days: usize },
}

/// Lays a gap-free run of days out as chart columns, as TT1's charts did:
/// from the first active day to the last (dormancy before and after falls
/// outside), with every idle run of [`MIN_QUIET_RUN`] days or more folded
/// into one quiet column. Empty when no day is active.
pub fn fold_quiet(active: &[bool]) -> Vec<Column> {
    let (Some(first), Some(last)) = (active.iter().position(|&a| a), active.iter().rposition(|&a| a)) else {
        return Vec::new();
    };
    let mut cols = Vec::new();
    let mut i = first;
    while i <= last {
        if active[i] {
            cols.push(Column::Day(i));
            i += 1;
            continue;
        }
        let run = active[i..=last].iter().take_while(|&&a| !a).count();
        if run >= MIN_QUIET_RUN {
            cols.push(Column::Quiet { first: i, days: run });
        } else {
            cols.extend((i..i + run).map(Column::Day));
        }
        i += run;
    }
    cols
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_runs_fold_and_short_gaps_stay() {
        let t = true;
        let f = false;
        // Dormant before and after; a two-day gap stays, a four-day one folds.
        let active = [f, f, t, f, f, t, f, f, f, f, t, t, f];
        assert_eq!(
            fold_quiet(&active),
            vec![
                Column::Day(2),
                Column::Day(3),
                Column::Day(4),
                Column::Day(5),
                Column::Quiet { first: 6, days: 4 },
                Column::Day(10),
                Column::Day(11),
            ]
        );
        // Exactly the threshold folds.
        assert_eq!(fold_quiet(&[t, f, f, f, t]), vec![Column::Day(0), Column::Quiet { first: 1, days: 3 }, Column::Day(4)]);
        assert_eq!(fold_quiet(&[f, f]), Vec::new());
        assert_eq!(fold_quiet(&[t]), vec![Column::Day(0)]);
    }
}
