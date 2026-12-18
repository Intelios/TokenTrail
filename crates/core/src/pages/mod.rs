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
