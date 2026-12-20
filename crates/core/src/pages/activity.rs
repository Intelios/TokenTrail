//! The Activity page: all-time coding habits, peak days for four windows,
//! and personal records. Day records and streaks are UTC, as everywhere else;
//! night habits are local wall-clock time. All four peak windows travel in
//! the snapshot, so switching windows never asks the store again.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::tz::TimeZone;
use jiff::Timestamp;

use crate::aggregate::{self, DbResult};
use crate::pages::overview::Range;
use crate::pages::{days_between, project_names, utc_date};
use crate::rollup::{add_cost as add_rollup_cost, format_day, parse_day, RollupCache};
use crate::store::Store;

/// The windows Peak days offers, in the UI's order.
pub const PEAK_WINDOWS: [Range; 4] = [Range::D30, Range::D90, Range::Y1, Range::All];
/// Calls in one harness session join a sitting while the gap between them
/// stays within two hours.
pub const SITTING_GAP_MS: i64 = 2 * 60 * 60 * 1000;

/// One of the five biggest model-days in a window.
#[derive(Debug, Clone, PartialEq)]
pub struct PeakDay {
    pub model: String,
    /// UTC date, `YYYY-MM-DD`.
    pub date: String,
    pub tokens: i64,
    /// `None` when no event on that day was priced.
    pub cost_usd: Option<f64>,
    /// The model's average over its active days inside the same window.
    pub usual_day: f64,
    /// This day's tokens over its usual day.
    pub multiple: f64,
}

/// Peak days for one window, largest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Peaks {
    pub window: Range,
    pub days: Vec<PeakDay>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DayRecord {
    pub tokens: i64,
    pub date: String,
    pub models: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpanRecord {
    pub tokens: i64,
    /// The week's Monday or the month's first day, UTC.
    pub start: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CountRecord {
    pub value: i64,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SittingRecord {
    pub seconds: i64,
    /// UTC date the sitting started.
    pub date: String,
    pub project: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NightRecord {
    /// Local clock minute of the day, 0..1440.
    pub clock_minute: u16,
    /// The local date the night began; after-midnight calls belong to the
    /// previous date.
    pub night_of: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Records {
    pub biggest_day: Option<DayRecord>,
    pub biggest_week: Option<SpanRecord>,
    pub biggest_month: Option<SpanRecord>,
    pub most_calls: Option<CountRecord>,
    pub most_models: Option<CountRecord>,
    pub most_harnesses: Option<CountRecord>,
    pub longest_sitting: Option<SittingRecord>,
    pub latest_night: Option<NightRecord>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActivityPage {
    pub today: String,
    pub first: Option<String>,
    /// Calendar days from `first` through today, inclusive.
    pub span_days: i64,
    pub active_days: i64,
    pub current_streak: i64,
    pub current_since: Option<String>,
    pub longest_streak: i64,
    pub longest_start: Option<String>,
    pub longest_end: Option<String>,
    pub longest_current: bool,
    pub night_share: Option<f64>,
    /// All visible models by all-time tokens, most first (for family colours).
    pub model_order: Vec<String>,
    /// One entry per [`PEAK_WINDOWS`] entry.
    pub peaks: Vec<Peaks>,
    pub records: Records,
}

impl ActivityPage {
    pub fn peaks_for(&self, window: Range) -> &[PeakDay] {
        self.peaks.iter().find(|p| p.window == window).map_or(&[], |p| p.days.as_slice())
    }
}

/// One day's visible totals for one display model and harness.
#[derive(Debug, Clone, PartialEq)]
pub struct DayCell {
    pub date: String,
    pub model: String,
    pub source: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

/// A rollup interval from one harness session, with its project.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionInterval {
    pub source: String,
    pub session_id: String,
    pub project: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub calls: i64,
}

/// One UTC hour of visible tokens and the latest visible call in it.
#[derive(Debug, Clone, PartialEq)]
pub struct HourBucket {
    /// UTC hour's first millisecond.
    pub hour_ms: i64,
    pub tokens: i64,
    pub latest_ms: i64,
}

/// Everything the built-in rules need.
#[derive(Debug, Clone, Default)]
pub struct History {
    pub days: Vec<DayCell>,
    pub sessions: Vec<SessionInterval>,
    pub hours: Vec<HourBucket>,
    /// Raw project path to the name the rest of the UI shows.
    pub project_names: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
struct DayAgg {
    tokens: i64,
    calls: i64,
    models: HashSet<String>,
    sources: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Run {
    start: String,
    end: String,
    len: i64,
}

/// A sitting under construction.
struct Sit {
    start_ms: i64,
    end_ms: i64,
    calls: i64,
    projects: HashMap<Option<String>, i64>,
}

impl ActivityPage {
    pub fn build(history: &History, today: &str, tz: &TimeZone) -> ActivityPage {
        let mut page = ActivityPage { today: today.to_string(), ..ActivityPage::default() };

        let mut by_day: BTreeMap<String, DayAgg> = BTreeMap::new();
        let mut model_days: BTreeMap<String, BTreeMap<String, (i64, Option<f64>)>> = BTreeMap::new();
        let mut model_totals: BTreeMap<String, i64> = BTreeMap::new();
        for cell in &history.days {
            if cell.date.as_str() > today {
                continue;
            }
            let day = by_day.entry(cell.date.clone()).or_insert_with(|| DayAgg {
                tokens: 0,
                calls: 0,
                models: HashSet::new(),
                sources: HashSet::new(),
            });
            day.tokens += cell.tokens;
            day.calls += cell.calls;
            day.models.insert(cell.model.clone());
            day.sources.insert(cell.source.clone());

            let entry = model_days.entry(cell.model.clone()).or_default().entry(cell.date.clone()).or_insert((0, None));
            entry.0 += cell.tokens;
            add_cost(&mut entry.1, cell.cost_usd);
            *model_totals.entry(cell.model.clone()).or_insert(0) += cell.tokens;
        }

        page.first = by_day.keys().next().cloned();
        page.active_days = by_day.len() as i64;
        if let Some(first) = page.first.as_deref() {
            page.span_days = days_between(first, today).map_or(0, |d| (d + 1).max(0));
        }

        let dates: Vec<String> = by_day.keys().cloned().collect();
        let runs = streak_runs(&dates);
        let yesterday = shift_date(today, -1);
        let current = runs.iter().rev().find(|r| {
            r.end == today || (yesterday.as_deref() == Some(r.end.as_str()) && !by_day.contains_key(today))
        });
        if let Some(run) = current {
            page.current_streak = run.len;
            page.current_since = Some(run.start.clone());
        }
        if let Some(best) = runs.iter().fold(None::<&Run>, |best, run| match best {
            Some(b) if b.len >= run.len => Some(b),
            _ => Some(run),
        }) {
            page.longest_streak = best.len;
            page.longest_start = Some(best.start.clone());
            page.longest_end = Some(best.end.clone());
            page.longest_current = page.current_streak == best.len
                && page.current_since.as_deref() == Some(best.start.as_str());
        }

        let mut order: Vec<(i64, String)> = model_totals.into_iter().map(|(m, t)| (t, m)).collect();
        order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        page.model_order = order.into_iter().map(|(_, m)| m).collect();

        page.peaks = PEAK_WINDOWS
            .iter()
            .map(|&window| Peaks { window, days: peak_days(&model_days, window, today) })
            .collect();
        page.records = records(&by_day, &history.sessions, &history.project_names);

        let (share, latest) = nights(&history.hours, tz);
        page.night_share = share;
        page.records.latest_night = latest;
        page
    }
}

fn add_cost(total: &mut Option<f64>, value: Option<f64>) {
    if let Some(v) = value {
        *total = Some(total.unwrap_or(0.0) + v);
    }
}

/// Consecutive UTC-day runs over sorted `YYYY-MM-DD` dates.
fn streak_runs(dates: &[String]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for date in dates {
        match runs.last_mut() {
            Some(run) if days_between(&run.end, date) == Some(1) => {
                run.end = date.clone();
                run.len += 1;
            }
            _ => runs.push(Run { start: date.clone(), end: date.clone(), len: 1 }),
        }
    }
    runs
}

fn peak_days(model_days: &BTreeMap<String, BTreeMap<String, (i64, Option<f64>)>>, window: Range, today: &str) -> Vec<PeakDay> {
    let days = window.days();
    let start = (days > 0).then(|| shift_date(today, -(days - 1))).flatten();
    let in_window = |date: &str| {
        date <= today && start.as_deref().is_none_or(|s| date >= s)
    };

    let mut candidates: Vec<PeakDay> = Vec::new();
    for (model, dates) in model_days {
        let active: Vec<(&String, i64, Option<f64>)> = dates
            .iter()
            .filter(|(date, (tokens, _))| *tokens > 0 && in_window(date))
            .map(|(date, (tokens, cost))| (date, *tokens, *cost))
            .collect();
        if active.is_empty() {
            continue;
        }
        let usual = active.iter().map(|(_, tokens, _)| *tokens as f64).sum::<f64>() / active.len() as f64;
        for (date, tokens, cost) in active {
            candidates.push(PeakDay {
                model: model.clone(),
                date: date.clone(),
                tokens,
                cost_usd: cost,
                usual_day: usual,
                multiple: tokens as f64 / usual.max(1.0),
            });
        }
    }
    candidates.sort_by(|a, b| {
        b.tokens.cmp(&a.tokens).then_with(|| b.date.cmp(&a.date)).then_with(|| a.model.cmp(&b.model))
    });
    candidates.into_iter().take(5).collect()
}

fn records(
    by_day: &BTreeMap<String, DayAgg>,
    sessions: &[SessionInterval],
    project_names: &HashMap<String, String>,
) -> Records {
    let mut out = Records { longest_sitting: longest_sitting(sessions, project_names), ..Records::default() };
    if by_day.is_empty() {
        return out;
    }

    // Biggest day and the per-day count records. Ties go to the later day.
    let mut best_day: Option<(&String, &DayAgg)> = None;
    let mut best_calls: Option<(&String, i64)> = None;
    let mut best_models: Option<(&String, i64)> = None;
    let mut best_harnesses: Option<(&String, i64)> = None;
    for (date, day) in by_day {
        if day.tokens > 0 && best_day.is_none_or(|(_, b)| day.tokens >= b.tokens) {
            best_day = Some((date, day));
        }
        let calls = day.calls;
        if calls > 0 && best_calls.is_none_or(|(_, b)| calls >= b) {
            best_calls = Some((date, calls));
        }
        let models = day.models.len() as i64;
        if models > 0 && best_models.is_none_or(|(_, b)| models >= b) {
            best_models = Some((date, models));
        }
        let harnesses = day.sources.len() as i64;
        if harnesses > 0 && best_harnesses.is_none_or(|(_, b)| harnesses >= b) {
            best_harnesses = Some((date, harnesses));
        }
    }
    if let Some((date, day)) = best_day {
        out.biggest_day = Some(DayRecord { tokens: day.tokens, date: date.clone(), models: day.models.len() });
    }
    if let Some((date, value)) = best_calls {
        out.most_calls = Some(CountRecord { value, date: date.clone() });
    }
    if let Some((date, value)) = best_models {
        out.most_models = Some(CountRecord { value, date: date.clone() });
    }
    if let Some((date, value)) = best_harnesses {
        out.most_harnesses = Some(CountRecord { value, date: date.clone() });
    }

    // Calendar weeks (Monday-based) and months, UTC.
    let mut weeks: BTreeMap<String, i64> = BTreeMap::new();
    let mut months: BTreeMap<String, i64> = BTreeMap::new();
    for (date, day) in by_day {
        *weeks.entry(week_start(date)).or_insert(0) += day.tokens;
        *months.entry(date[..7].to_string()).or_insert(0) += day.tokens;
    }
    let best_bucket = |buckets: &BTreeMap<String, i64>| -> Option<(String, i64)> {
        let mut best: Option<(String, i64)> = None;
        for (key, tokens) in buckets {
            if *tokens > 0 && best.as_ref().is_none_or(|(_, b)| *tokens >= *b) {
                best = Some((key.clone(), *tokens));
            }
        }
        best
    };
    out.biggest_week = best_bucket(&weeks).map(|(start, tokens)| SpanRecord { tokens, start });
    out.biggest_month = best_bucket(&months).map(|(m, tokens)| SpanRecord { tokens, start: format!("{m}-01") });

    out
}

fn week_start(date: &str) -> String {
    let Ok(d) = date.parse::<jiff::civil::Date>() else { return date.to_string() };
    let back = d.weekday().to_monday_zero_offset() as i64;
    shift_date(date, -back).unwrap_or_else(|| date.to_string())
}

fn longest_sitting(sessions: &[SessionInterval], project_names: &HashMap<String, String>) -> Option<SittingRecord> {
    let mut groups: BTreeMap<(String, String), Vec<&SessionInterval>> = BTreeMap::new();
    for row in sessions {
        if row.session_id.is_empty() {
            continue;
        }
        groups.entry((row.source.clone(), row.session_id.clone())).or_default().push(row);
    }

    let mut best: Option<(Sit, String)> = None;
    for ((source, _), mut rows) in groups {
        rows.sort_by_key(|r| (r.start_ms, r.end_ms));
        let mut current: Option<Sit> = None;
        let mut completed: Vec<Sit> = Vec::new();
        for row in rows {
            let start = row.start_ms.min(row.end_ms);
            let end = row.start_ms.max(row.end_ms);
            let extend = current
                .as_ref()
                .is_some_and(|s| start.saturating_sub(s.end_ms) <= SITTING_GAP_MS);
            if extend {
                let s = current.as_mut().unwrap();
                s.end_ms = s.end_ms.max(end);
                s.calls += row.calls;
                *s.projects.entry(row.project.clone()).or_insert(0) += row.calls;
            } else {
                if let Some(s) = current.take() {
                    completed.push(s);
                }
                let mut projects = HashMap::new();
                *projects.entry(row.project.clone()).or_insert(0) += row.calls;
                current = Some(Sit { start_ms: start, end_ms: end, calls: row.calls, projects });
            }
        }
        if let Some(s) = current {
            completed.push(s);
        }
        for sit in completed {
            if sit.calls < 2 {
                continue;
            }
            let secs = (sit.end_ms - sit.start_ms).max(0) / 1000;
            let better = best.as_ref().is_none_or(|(b, _)| secs > (b.end_ms - b.start_ms).max(0) / 1000)
                || best.as_ref().is_some_and(|(b, _)| {
                    secs == (b.end_ms - b.start_ms).max(0) / 1000 && sit.start_ms >= b.start_ms
                });
            if better {
                best = Some((sit, source.clone()));
            }
        }
    }

    let (sit, source) = best?;
    let project = sit
        .projects
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .and_then(|(raw, _)| raw)
        .filter(|p| !p.is_empty())
        .map(|p| project_names.get(&p).cloned().unwrap_or(p));
    Some(SittingRecord {
        seconds: (sit.end_ms - sit.start_ms).max(0) / 1000,
        date: utc_date(sit.start_ms),
        project,
        source,
    })
}

/// Night share (all-time, local hours 22:00–06:00) and the latest night call.
fn nights(hours: &[HourBucket], tz: &TimeZone) -> (Option<f64>, Option<NightRecord>) {
    let mut local = [0i64; 24];
    let mut total = 0i64;
    let mut best: Option<(u16, String, u16)> = None;
    for bucket in hours {
        if let Ok(t) = Timestamp::from_millisecond(bucket.hour_ms) {
            let z = t.to_zoned(tz.clone());
            let h = z.hour().rem_euclid(24) as usize;
            local[h] += bucket.tokens;
            total += bucket.tokens;
        }
        let Ok(t) = Timestamp::from_millisecond(bucket.latest_ms) else { continue };
        let z = t.to_zoned(tz.clone());
        let h = z.hour().rem_euclid(24);
        if (6..22).contains(&h) {
            continue;
        }
        let m = z.minute().rem_euclid(60);
        let night_date = if h >= 22 {
            z.date().to_string()
        } else {
            match z.date().yesterday() {
                Ok(d) => d.to_string(),
                Err(_) => continue,
            }
        };
        // How far into a night the clock time sits: 22:00 is 0, 03:00 is later
        // than 23:30.
        let order = ((h + 2).rem_euclid(24) as u16) * 60 + m as u16;
        let clock = (h as u16) * 60 + m as u16;
        let better = best
            .as_ref()
            .is_none_or(|(bo, bd, _)| order > *bo || (order == *bo && night_date.as_str() > bd.as_str()));
        if better {
            best = Some((order, night_date, clock));
        }
    }
    let night_tokens: i64 = local.iter().enumerate().filter(|(h, _)| *h < 6 || *h >= 22).map(|(_, t)| *t).sum();
    let share = (total > 0).then(|| night_tokens as f64 / total as f64);
    let latest = best.map(|(_, night_of, clock_minute)| NightRecord { clock_minute, night_of });
    (share, latest)
}

fn shift_date(date: &str, days: i64) -> Option<String> {
    Some(format_day(parse_day(date)? + days as i32))
}

/// Gather the Activity snapshot from the store. Reads from the memoised
/// rollup cache, resolving aliases at the event time and excluding hidden models.
pub fn activity_page(store: &Store) -> DbResult<ActivityPage> {
    let cache = RollupCache::get(store)?;
    let win = cache.window(store, None)?;
    let session_names = cache.sessions(store)?;

    struct DayCellAgg {
        tokens: i64,
        calls: i64,
        cost: Option<f64>,
    }
    let mut day_agg: BTreeMap<(i32, u16, u16), DayCellAgg> = BTreeMap::new();
    let mut sessions: Vec<SessionInterval> = Vec::new();
    let mut hour_agg: BTreeMap<i64, (i64, i64)> = BTreeMap::new();

    win.for_each_visible(|r| {
        let tok = r.tokens();
        let n = r.n as i64;
        let d = day_agg
            .entry((r.day, r.model, r.source))
            .or_insert(DayCellAgg { tokens: 0, calls: 0, cost: None });
        d.tokens += tok;
        d.calls += n;
        add_rollup_cost(&mut d.cost, r);

        if r.session_ref != 0 {
            if let Some(sid) = session_names.get(&r.session_ref) {
                if !sid.is_empty() {
                    let project = (r.raw_project != 0)
                        .then(|| cache.raw_projects[r.raw_project as usize].clone());
                    sessions.push(SessionInterval {
                        source: cache.sources[r.source as usize].clone(),
                        session_id: sid.clone(),
                        project,
                        start_ms: r.min_ts,
                        end_ms: r.max_ts,
                        calls: n,
                    });
                }
            }
        }

        let hour_key = r.min_ts / 3_600_000;
        let h = hour_agg.entry(hour_key).or_insert((0, r.max_ts));
        h.0 += tok;
        h.1 = h.1.max(r.max_ts);
    });

    let mut days = Vec::with_capacity(day_agg.len());
    let mut last_day: Option<(i32, String)> = None;
    for ((day, mid, src), cell) in day_agg {
        let date = match &last_day {
            Some((d, s)) if *d == day => s.clone(),
            _ => {
                let s = format_day(day);
                last_day = Some((day, s.clone()));
                s
            }
        };
        days.push(DayCell {
            date,
            model: cache.models[mid as usize].clone(),
            source: cache.sources[src as usize].clone(),
            tokens: cell.tokens,
            calls: cell.calls,
            cost_usd: cell.cost,
        });
    }

    sessions.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.session_id.cmp(&b.session_id))
            .then(a.start_ms.cmp(&b.start_ms))
            .then(a.end_ms.cmp(&b.end_ms))
    });

    let hours: Vec<HourBucket> = hour_agg
        .into_iter()
        .map(|(h, (tokens, latest_ms))| HourBucket {
            hour_ms: h * 3_600_000,
            tokens,
            latest_ms,
        })
        .collect();

    let mut paths: Vec<String> = sessions.iter().filter_map(|s| s.project.clone()).filter(|p| !p.is_empty()).collect();
    paths.sort();
    paths.dedup();
    let project_names: HashMap<String, String> = paths.iter().cloned().zip(project_names(&paths)).collect();

    let today = utc_date(aggregate::now_ms());
    let tz = TimeZone::system();
    Ok(ActivityPage::build(
        &History {
            days,
            sessions,
            hours,
            project_names,
        },
        &today,
        &tz,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    fn cell(date: &str, model: &str, source: &str, tokens: i64, calls: i64) -> DayCell {
        DayCell { date: date.into(), model: model.into(), source: source.into(), tokens, calls, cost_usd: None }
    }

    fn history(days: Vec<DayCell>) -> History {
        History { days, ..History::default() }
    }

    fn ts(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_millisecond()
    }

    fn interval(session: &str, project: &str, start: &str, end: &str, calls: i64) -> SessionInterval {
        SessionInterval {
            source: "claude_code".into(),
            session_id: session.into(),
            project: Some(project.into()),
            start_ms: ts(start),
            end_ms: ts(end),
            calls,
        }
    }

    #[test]
    fn streaks_tolerate_today_not_happening_yet_and_remember_their_dates() {
        let days = vec![
            cell("2026-12-10", "a", "codex", 10, 1),
            cell("2026-12-11", "a", "codex", 10, 1),
            cell("2026-12-14", "a", "codex", 10, 1),
            cell("2026-12-15", "a", "codex", 10, 1),
            cell("2026-12-16", "a", "codex", 10, 1),
            cell("2026-12-17", "a", "codex", 10, 1),
        ];
        let p = ActivityPage::build(&history(days), "2026-12-18", &TimeZone::UTC);
        assert_eq!(p.first.as_deref(), Some("2026-12-10"));
        assert_eq!(p.span_days, 9);
        assert_eq!(p.active_days, 6);
        assert_eq!((p.current_streak, p.current_since.as_deref()), (4, Some("2026-12-14")));
        assert_eq!((p.longest_streak, p.longest_start.as_deref(), p.longest_end.as_deref()), (4, Some("2026-12-14"), Some("2026-12-17")));
        assert!(p.longest_current);

        let mut with_today = history(vec![
            cell("2026-12-14", "a", "codex", 10, 1),
            cell("2026-12-15", "a", "codex", 10, 1),
            cell("2026-12-18", "a", "codex", 10, 1),
        ]);
        let stale = ActivityPage::build(&with_today, "2026-12-18", &TimeZone::UTC);
        assert_eq!(stale.current_streak, 1, "a gap resets the current run");
        assert_eq!(stale.longest_streak, 2);
        assert!(!stale.longest_current);

        let earlier = history(vec![
            cell("2026-12-14", "a", "codex", 10, 1),
            cell("2026-12-15", "a", "codex", 10, 1),
            cell("2026-12-17", "a", "codex", 10, 1),
            cell("2026-12-18", "a", "codex", 10, 1),
        ]);
        let tie = ActivityPage::build(&earlier, "2026-12-19", &TimeZone::UTC);
        assert_eq!((tie.current_streak, tie.current_since.as_deref()), (2, Some("2026-12-17")));
        assert_eq!((tie.longest_streak, tie.longest_start.as_deref()), (2, Some("2026-12-14")));
        assert!(!tie.longest_current, "the earliest of equal runs is the record");

        with_today.days.push(cell("2026-12-19", "a", "codex", 10, 1));
        let p = ActivityPage::build(&with_today, "2026-12-19", &TimeZone::UTC);
        assert_eq!(p.current_streak, 2);
        assert_eq!(p.span_days, 6);
    }

    #[test]
    fn an_empty_history_has_no_records_or_peaks() {
        let p = ActivityPage::build(&History::default(), "2026-12-18", &TimeZone::UTC);
        assert!(p.first.is_none());
        assert_eq!(p.span_days, 0);
        assert_eq!(p.current_streak, 0);
        assert!(p.records.biggest_day.is_none());
        assert!(p.records.longest_sitting.is_none());
        assert!(p.peaks.iter().all(|w| w.days.is_empty()));
        assert!(p.night_share.is_none());
    }

    #[test]
    fn personal_records_use_utc_weeks_months_and_distinct_counts() {
        let h = history(vec![
            cell("2026-11-30", "a", "codex", 70, 1),
            cell("2026-12-01", "a", "claude_code", 100, 3),
            cell("2026-12-01", "b", "codex", 1, 1),
            cell("2026-12-13", "a", "claude_code", 200, 1),
            cell("2026-12-14", "a", "claude_code", 60, 1),
            cell("2026-12-15", "a", "claude_code", 60, 1),
        ]);
        let records = ActivityPage::build(&h, "2026-12-18", &TimeZone::UTC).records;
        let day = records.biggest_day.unwrap();
        assert_eq!((day.tokens, day.date.as_str(), day.models), (200, "2026-12-13", 1));
        let week = records.biggest_week.unwrap();
        assert_eq!(week.tokens, 200, "Sun 13 Dec closes the week starting Mon 7 Dec");
        assert_eq!(week.start, "2026-12-07");
        let month = records.biggest_month.unwrap();
        assert_eq!(month.tokens, 421);
        assert_eq!(month.start, "2026-12-01");
        assert_eq!(records.most_calls, Some(CountRecord { value: 4, date: "2026-12-01".into() }));
        assert_eq!(records.most_models, Some(CountRecord { value: 2, date: "2026-12-01".into() }));
        assert_eq!(records.most_harnesses, Some(CountRecord { value: 2, date: "2026-12-01".into() }));
    }

    #[test]
    fn record_ties_go_to_the_latest_day() {
        let h = history(vec![
            cell("2026-12-01", "a", "codex", 100, 2),
            cell("2026-12-02", "a", "codex", 100, 2),
        ]);
        let records = ActivityPage::build(&h, "2026-12-18", &TimeZone::UTC).records;
        assert_eq!(records.biggest_day.unwrap().date, "2026-12-02");
        assert_eq!(records.most_calls.unwrap().date, "2026-12-02");
    }

    #[test]
    fn peak_windows_are_sliced_from_one_history_with_their_own_usual_days() {
        let mut days = vec![
            cell("2026-12-18", "a", "codex", 100, 2),
            cell("2026-12-17", "a", "codex", 50, 1),
            cell("2026-12-17", "b", "claude_code", 120, 3),
            cell("2026-12-18", "b", "claude_code", 80, 2),
            cell("2026-11-01", "b", "claude_code", 300, 4),
            cell("2026-11-19", "c", "codex", 40, 1),
            cell("2026-11-18", "c", "codex", 500, 5),
        ];
        days[0].cost_usd = Some(2.5);
        let p = ActivityPage::build(&history(days), "2026-12-18", &TimeZone::UTC);

        let d30 = p.peaks_for(Range::D30);
        assert_eq!(d30.iter().map(|x| (x.model.as_str(), x.date.as_str(), x.tokens)).collect::<Vec<_>>(), vec![
            ("b", "2026-12-17", 120),
            ("a", "2026-12-18", 100),
            ("b", "2026-12-18", 80),
            ("a", "2026-12-17", 50),
            ("c", "2026-11-19", 40),
        ]);
        assert!((d30[0].usual_day - 100.0).abs() < 1e-9);
        assert!((d30[0].multiple - 1.2).abs() < 1e-9);
        assert!(d30[0].cost_usd.is_none());
        assert_eq!(d30[1].cost_usd, Some(2.5));
        assert!((d30[1].multiple - 100.0 / 75.0).abs() < 1e-9);
        assert!((d30[4].multiple - 1.0).abs() < 1e-9, "one active day is its own usual day");

        let d90 = p.peaks_for(Range::D90);
        assert_eq!((d90[0].model.as_str(), d90[0].date.as_str(), d90[0].tokens), ("c", "2026-11-18", 500));
        assert_eq!((d90[1].model.as_str(), d90[1].date.as_str(), d90[1].tokens), ("b", "2026-11-01", 300));
        assert!((d90[1].usual_day - (300.0 + 120.0 + 80.0) / 3.0).abs() < 1e-9);
        assert!((d90[0].usual_day - (500.0 + 40.0) / 2.0).abs() < 1e-9);
        assert_eq!(p.model_order, vec!["c", "b", "a"]);
    }

    #[test]
    fn sittings_join_within_two_hours_and_split_after() {
        let mut h = History {
            sessions: vec![
                interval("s1", "/w/p1", "2026-12-18T10:00:00Z", "2026-12-18T10:30:00Z", 1),
                interval("s1", "/w/p2", "2026-12-18T12:30:00Z", "2026-12-18T13:00:00Z", 1),
                interval("s1", "/w/p2", "2026-12-18T15:00:01Z", "2026-12-18T15:10:00Z", 1),
                interval("s2", "/w/p2", "2026-12-17T23:00:00Z", "2026-12-17T23:30:00Z", 1),
                interval("s2", "/w/p2", "2026-12-18T00:30:00Z", "2026-12-18T01:00:00Z", 1),
            ],
            ..History::default()
        };
        h.project_names.insert("/w/p1".into(), "First".into());
        h.project_names.insert("/w/p2".into(), "Second".into());
        let sitting = ActivityPage::build(&h, "2026-12-18", &TimeZone::UTC).records.longest_sitting.unwrap();
        assert_eq!(sitting.seconds, 3 * 3600, "10:00 to 13:00 with a two-hour gap still one sitting");
        assert_eq!(sitting.date, "2026-12-18");
        assert_eq!(sitting.project.as_deref(), Some("First"), "ties pick a stable project");
        assert_eq!(sitting.source, "claude_code");

        let none = ActivityPage::build(
            &History {
                sessions: vec![interval("only", "/w/p1", "2026-12-18T10:00:00Z", "2026-12-18T11:00:00Z", 1)],
                ..History::default()
            },
            "2026-12-18",
            &TimeZone::UTC,
        );
        assert!(none.records.longest_sitting.is_none(), "one call is not a sitting");
    }

    #[test]
    fn a_longer_gap_splits_and_the_later_equal_sitting_wins() {
        let h = History {
            sessions: vec![
                interval("old", "/w/p", "2026-12-18T10:00:00Z", "2026-12-18T10:30:00Z", 1),
                interval("old", "/w/p", "2026-12-18T12:30:00.001Z", "2026-12-18T13:00:00Z", 1),
                SessionInterval {
                    source: "codex".into(),
                    session_id: "old".into(),
                    project: Some("/w/q".into()),
                    start_ms: ts("2026-12-18T10:00:00Z"),
                    end_ms: ts("2026-12-18T11:00:00Z"),
                    calls: 2,
                },
                interval("later", "/w/q", "2026-12-18T20:00:00Z", "2026-12-18T23:00:00Z", 2),
            ],
            ..History::default()
        };
        let sitting = ActivityPage::build(&h, "2026-12-18", &TimeZone::UTC).records.longest_sitting.unwrap();
        assert_eq!(sitting.seconds, 3 * 3600);
        assert_eq!(sitting.source, "claude_code", "the later of equal sittings wins");
    }

    #[test]
    fn night_share_and_latest_night_use_local_wall_clock() {
        let tz = TimeZone::get("America/New_York").unwrap();
        let hours = vec![
            HourBucket { hour_ms: ts("2026-12-18T04:00:00Z"), tokens: 100, latest_ms: ts("2026-12-18T04:30:00Z") }, // 23:30 Dec 17
            HourBucket { hour_ms: ts("2026-12-18T08:00:00Z"), tokens: 50, latest_ms: ts("2026-12-18T08:10:00Z") },  // 03:10 Dec 18
            HourBucket { hour_ms: ts("2026-12-18T17:00:00Z"), tokens: 150, latest_ms: ts("2026-12-18T17:00:00Z") }, // 12:00
            HourBucket { hour_ms: ts("2026-12-18T11:00:00Z"), tokens: 100, latest_ms: ts("2026-12-18T11:00:00Z") }, // 06:00, outside
            HourBucket { hour_ms: ts("2026-12-19T02:00:00Z"), tokens: 50, latest_ms: ts("2026-12-19T02:59:00Z") },  // 21:59, outside
        ];
        let (share, latest) = nights(&hours, &tz);
        assert!((share.unwrap() - 150.0 / 450.0).abs() < 1e-9);
        let latest = latest.unwrap();
        assert_eq!(latest.clock_minute, 3 * 60 + 10);
        assert_eq!(latest.night_of, "2026-12-17", "a 03:10 call belongs to the night before");

        let dst = TimeZone::get("America/New_York").unwrap();
        let hours = vec![
            HourBucket { hour_ms: ts("2026-03-08T03:00:00Z"), tokens: 10, latest_ms: ts("2026-03-08T03:30:00Z") }, // 22:30 Mar 7
            HourBucket { hour_ms: ts("2026-03-09T02:00:00Z"), tokens: 10, latest_ms: ts("2026-03-09T02:30:00Z") }, // 22:30 Mar 8
        ];
        let (share, latest) = nights(&hours, &dst);
        assert_eq!(share, Some(1.0));
        let latest = latest.unwrap();
        assert_eq!(latest.clock_minute, 22 * 60 + 30);
        assert_eq!(latest.night_of, "2026-03-08", "DST shifts the UTC hour but not the night date");

        let (share, latest) = nights(&[HourBucket { hour_ms: ts("2026-12-18T17:00:00Z"), tokens: 10, latest_ms: ts("2026-12-18T17:00:00Z") }], &tz);
        assert_eq!(share, Some(0.0));
        assert!(latest.is_none());
    }

    fn event(id: &str, source: Source, model: &str, ts: i64, session: &str, project: &str, tokens: i64) -> UsageEvent {
        UsageEvent {
            source,
            source_event_id: id.into(),
            ts,
            session_id: Some(session.into()),
            project: Some(project.into()),
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: tokens,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        }
    }

    #[test]
    fn the_store_query_merges_aliases_excludes_hidden_and_names_projects() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let base = aggregate::now_ms() - 3 * 3_600_000;
        store
            .insert_events(&[
                event("a0", Source::ClaudeCode, "raw-old", base - 60_000, "s0", "/w/app", 1),
                event("a1", Source::ClaudeCode, "raw-a", base, "s1", "/w/app", 100),
                event("a2", Source::ClaudeCode, "raw-a", base + 10 * 60_000, "s1", "/w/app", 50),
                event("h1", Source::Codex, "secret", base + 60_000, "s2", "/w/other", 5_000),
            ])
            .unwrap();
        store.merge_models(&["raw-a".into(), "raw-old".into()], "raw-a").unwrap();
        store.hide_models(&["secret".into()]).unwrap();

        let page = activity_page(&store).unwrap();
        assert_eq!(page.model_order, vec!["raw-a"]);
        assert!(page.peaks.iter().flat_map(|w| &w.days).all(|p| p.model == "raw-a"));
        assert!(page.records.biggest_day.as_ref().is_some_and(|d| d.tokens <= 151));
        let sitting = page.records.longest_sitting.unwrap();
        assert_eq!(sitting.project.as_deref(), Some("app"));
        assert_eq!(sitting.source, "claude_code");
        assert_eq!(sitting.seconds, 600);
    }
}
