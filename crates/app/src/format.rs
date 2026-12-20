//! Number and date formatting, as TT1's `format.ts` wrote them.

pub fn tokens(n: i64) -> String {
    let (v, u) = tokens_split(n);
    format!("{v}{u}")
}

/// Token count with its magnitude unit apart, for a hero numeral ("2.1", "B").
pub fn tokens_split(n: i64) -> (String, &'static str) {
    let f = n as f64;
    let one = |x: f64, big: bool| if big { format!("{x:.0}") } else { format!("{x:.1}") };
    if f >= 1e9 {
        (one(f / 1e9, f >= 1e10), "B")
    } else if f >= 1e6 {
        (one(f / 1e6, f >= 1e7), "M")
    } else if f >= 1e3 {
        (one(f / 1e3, f >= 1e4), "K")
    } else {
        (n.to_string(), "")
    }
}

/// Two significant decimals where the headline rounds to one, for tooltips.
pub fn tokens_exact(n: i64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.*}B", if f >= 1e10 { 1 } else { 2 }, f / 1e9)
    } else if f >= 1e6 {
        format!("{:.*}M", if f >= 1e7 { 1 } else { 2 }, f / 1e6)
    } else if f >= 1e3 {
        format!("{:.*}K", if f >= 1e4 { 1 } else { 2 }, f / 1e3)
    } else {
        n.to_string()
    }
}

pub fn cost(c: Option<f64>) -> String {
    match c {
        None => "—".into(),
        Some(c) if !c.is_finite() => "—".into(),
        Some(c) if c >= 1000.0 => format!("${}", grouped(c.round() as i64)),
        Some(c) if c >= 0.01 => format!("${c:.2}"),
        Some(c) => format!("${c:.4}"),
    }
}

/// A price per million tokens, as a price list writes it ("$5", "$0.0028").
pub fn rate(dollars: f64) -> String {
    let full = format!("{dollars:.4}");
    let (whole, part) = full.split_once('.').unwrap_or((&full, ""));
    match part.trim_end_matches('0') {
        "" => format!("${whole}"),
        part => format!("${whole}.{part:0<2}"),
    }
}

/// Dollars and cents in full, as a tooltip gives them ("$7,284.12").
pub fn cost_exact(c: f64) -> String {
    if !c.is_finite() {
        return "—".into();
    }
    let cents = (c * 100.0).round() as i64;
    format!("${}.{:02}", grouped(cents / 100), (cents % 100).abs())
}

pub fn grouped(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

pub fn percent(f: f64) -> String {
    format!("{:.0}%", (f * 100.0).clamp(0.0, 100.0))
}

/// A share as a whole percent, with a sliver that rounds to nothing shown
/// as "<1%" rather than "0%".
pub fn share(f: f64) -> String {
    if f > 0.0 && f < 0.005 { "<1%".into() } else { percent(f) }
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// "sat 19 sep 2026" from a `YYYY-MM-DD` date.
pub fn weekday_date(date: &str) -> String {
    match date.parse::<jiff::civil::Date>() {
        Ok(d) => format!(
            "{} {} {} {}",
            DAYS[d.weekday().to_monday_zero_offset() as usize],
            d.day(),
            MONTHS[d.month() as usize - 1],
            d.year()
        ),
        Err(_) => date.to_string(),
    }
}

/// "tue 16 dec" from a `YYYY-MM-DD` date.
pub fn day_label(date: &str) -> String {
    match date.parse::<jiff::civil::Date>() {
        Ok(d) => format!(
            "{} {} {}",
            DAYS[d.weekday().to_monday_zero_offset() as usize],
            d.day(),
            MONTHS[d.month() as usize - 1]
        ),
        Err(_) => date.to_string(),
    }
}

pub fn weekday_short(i: usize) -> &'static str {
    DAYS[i % 7]
}

/// "14:02", local time.
pub fn clock(ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(ms) {
        Ok(t) => t.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M").to_string(),
        Err(_) => "--:--".into(),
    }
}

/// "4 mar" from a `YYYY-MM-DD` date.
pub fn short_date(date: &str) -> String {
    match date.parse::<jiff::civil::Date>() {
        Ok(d) => format!("{} {}", d.day(), MONTHS[d.month() as usize - 1]),
        Err(_) => date.to_string(),
    }
}

/// "4 mar 2025" from a `YYYY-MM-DD` date.
pub fn long_date(date: &str) -> String {
    match date.parse::<jiff::civil::Date>() {
        Ok(d) => format!("{} {} {}", d.day(), MONTHS[d.month() as usize - 1], d.year()),
        Err(_) => date.to_string(),
    }
}

/// "march 2025" from a `YYYY-MM-DD` date.
pub fn month_year(date: &str) -> String {
    const FULL: [&str; 12] =
        ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    match date.parse::<jiff::civil::Date>() {
        Ok(d) => format!("{} {}", FULL[d.month() as usize - 1], d.year()),
        Err(_) => date.to_string(),
    }
}

/// "mar" from a `YYYY-MM-DD` date.
pub fn month(date: &str) -> &'static str {
    date.parse::<jiff::civil::Date>().map(|d| MONTHS[d.month() as usize - 1]).unwrap_or("")
}

fn local(ms: i64) -> Option<jiff::Zoned> {
    jiff::Timestamp::from_millisecond(ms).ok().map(|t| t.to_zoned(jiff::tz::TimeZone::system()))
}

/// "4 mar 2025, 09:12", local time.
pub fn moment(ms: i64) -> String {
    match local(ms) {
        Some(z) => format!("{} {} {}, {}", z.day(), MONTHS[z.month() as usize - 1], z.year(), z.strftime("%H:%M")),
        None => "—".into(),
    }
}

/// A day for a short label: "4 mar" this year, "mar 2025" before it.
pub fn day_or_month(ms: i64, now: i64) -> String {
    let (Some(then), Some(today)) = (local(ms), local(now)) else { return "—".into() };
    if then.year() == today.year() {
        format!("{} {}", then.day(), MONTHS[then.month() as usize - 1])
    } else {
        format!("{} {}", MONTHS[then.month() as usize - 1], then.year())
    }
}

/// How long ago `ms` was, by local calendar day: "today, 14:02",
/// "yesterday", "3 days ago".
pub fn ago(ms: i64, now: i64) -> String {
    let (Some(then), Some(today)) = (local(ms), local(now)) else { return "—".into() };
    let days = then.date().until(today.date()).map(|s| s.get_days()).unwrap_or(0);
    match days {
        ..=0 => format!("today, {}", then.strftime("%H:%M")),
        1 => "yesterday".into(),
        n => format!("{n} days ago"),
    }
}

/// A day in a list: "today", "yesterday", or "4 mar".
pub fn day_ago(ms: i64, now: i64) -> String {
    let (Some(then), Some(today)) = (local(ms), local(now)) else { return "—".into() };
    match then.date().until(today.date()).map(|s| s.get_days()).unwrap_or(0) {
        ..=0 => "today".into(),
        1 => "yesterday".into(),
        _ => format!("{} {}", then.day(), MONTHS[then.month() as usize - 1]),
    }
}

/// "weekday evenings, 21:00–23:00".
pub fn busiest(weekend: bool, start_hour: u8, hours: u8) -> String {
    let part = match start_hour {
        5..=11 => "mornings",
        12..=16 => "afternoons",
        17..=21 => "evenings",
        _ => "nights",
    };
    let end = (start_hour as u32 + hours as u32 - 1) % 24;
    format!(
        "{} {part}, {start_hour:02}:00–{end:02}:00",
        if weekend { "weekend" } else { "weekday" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_tt1() {
        assert_eq!(cost_exact(7284.123), "$7,284.12");
        assert_eq!(cost_exact(0.5), "$0.50");
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(1_234), "1.2K");
        assert_eq!(tokens(12_345), "12K");
        assert_eq!(tokens(2_150_000_000), "2.1B");
        assert_eq!(tokens_split(46_000_000_000), ("46".into(), "B"));
        assert_eq!(cost(Some(1234.4)), "$1,234");
        assert_eq!(cost(Some(12.345)), "$12.35");
        assert_eq!(cost(None), "—");
        assert_eq!(grouped(254_388), "254,388");
        assert_eq!([5.0, 12.5, 0.4, 0.435, 0.0028].map(rate), ["$5", "$12.50", "$0.40", "$0.435", "$0.0028"]);
        assert_eq!(day_label("2026-12-15"), "tue 15 dec");
        assert_eq!(busiest(false, 21, 3), "weekday evenings, 21:00–23:00");
        assert_eq!(short_date("2026-03-04"), "4 mar");
        assert_eq!(month("2026-11-30"), "nov");
    }
}
