//! The overview: a range's headline numbers, daily tokens per harness, the top
//! models, harness shares and when in the week the work happens.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use jiff::Timestamp;

use crate::aggregate::{self, cutoff, DbResult};
use crate::pages::{Column, fold_quiet};
use crate::rollup::{add_cost, format_day, RollupCache};
use crate::store::Store;

/// The overview's time windows. All time is the default: it is the view the
/// user reads almost always.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Range {
    D7,
    D30,
    D90,
    Y1,
    #[default]
    All,
}

impl Range {
    pub const ALL: [Range; 5] = [Range::D7, Range::D30, Range::D90, Range::Y1, Range::All];

    /// Window length in days; 0 is all time (as `aggregate::cutoff` reads it).
    pub fn days(self) -> i64 {
        match self {
            Range::D7 => 7,
            Range::D30 => 30,
            Range::D90 => 90,
            Range::Y1 => 365,
            Range::All => 0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Range::D7 => "7d",
            Range::D30 => "30d",
            Range::D90 => "90d",
            Range::Y1 => "1y",
            Range::All => "all",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverviewPage {
    pub range: Range,
    pub total_tokens: i64,
    /// API-equivalent estimate; `None` when nothing in the range is priced.
    pub cost_usd: Option<f64>,
    pub requests: i64,
    /// Cache reads over cache reads plus fresh input, 0..=1 (TT1's "cache served").
    pub cache_served: f64,
    /// Consecutive active UTC days up to today (or yesterday), all time.
    pub current_streak: i64,
    /// Harnesses with usage in the range, most tokens first.
    pub sources: Vec<SourceShare>,
    /// One point per UTC day from the window's first day to today, gaps zero.
    pub days: Vec<DayPoint>,
    /// The five display models with the most tokens in the range.
    pub top_models: Vec<ModelShare>,
    /// Tokens by local weekday (Monday first) × local hour.
    pub work: [[i64; 24]; 7],
    pub busiest: Option<Busiest>,
}

impl OverviewPage {
    /// The daily chart's columns: `days` from the first active one to the
    /// last, idle runs of three days or more folded (`pages::fold_quiet`).
    pub fn columns(&self) -> Vec<Column> {
        fold_quiet(&self.days.iter().map(|d| d.total > 0).collect::<Vec<_>>())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceShare {
    pub source: String,
    pub tokens: i64,
    /// Of the range's total, 0..=1.
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DayPoint {
    /// `YYYY-MM-DD`, UTC.
    pub date: String,
    pub total: i64,
    /// Tokens per harness, aligned with `OverviewPage::sources`.
    pub by_source: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelShare {
    pub model: String,
    /// Brand family from `families::family_for`, for the model's colour.
    pub family: &'static str,
    pub tokens: i64,
    pub share: f64,
}

/// The busiest three local hours of the day, and whether weekends or weekdays
/// carry them (by tokens per day, so five weekdays don't win on count alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busiest {
    pub start_hour: u8,
    pub hours: u8,
    pub weekend: bool,
}

pub fn overview_page(store: &Store, range: Range) -> DbResult<OverviewPage> {
    let cache = RollupCache::get(store)?;
    let current_streak = aggregate::current_streak(store)?;
    let since = cutoff(range.days());
    let win = cache.window(store, Some(since))?;

    let mut total = 0i64;
    let mut requests = 0i64;
    let mut cost: Option<f64> = None;
    let mut input = 0i64;
    let mut cache_read = 0i64;
    let mut src_tokens = vec![0i64; cache.sources.len()];
    let mut src_seen = vec![false; cache.sources.len()];
    let mut model_tokens = vec![0i64; cache.models.len()];
    let mut model_seen = vec![false; cache.models.len()];
    let mut day_src: HashMap<(i32, u16), i64> = HashMap::new();
    let mut min_day: Option<i32> = None;
    let mut by_hour: HashMap<i64, i64> = HashMap::new();

    win.for_each_visible(|r| {
        let tok = r.tokens();
        total += tok;
        requests += r.n as i64;
        input += r.input;
        cache_read += r.cache_read;
        add_cost(&mut cost, r);

        let si = r.source as usize;
        src_tokens[si] += tok;
        src_seen[si] = true;

        let mi = r.model as usize;
        model_tokens[mi] += tok;
        model_seen[mi] = true;

        *day_src.entry((r.day, r.source)).or_insert(0) += tok;
        min_day = Some(min_day.map_or(r.day, |m| m.min(r.day)));

        if r.min_ts >= 0 {
            *by_hour.entry(r.hour).or_insert(0) += tok;
        }
    });

    // Per harness, most tokens first (ties by name).
    let mut src_order: Vec<usize> = (0..cache.sources.len()).filter(|&i| src_seen[i]).collect();
    src_order.sort_by(|&a, &b| {
        src_tokens[b]
            .cmp(&src_tokens[a])
            .then_with(|| cache.sources[a].cmp(&cache.sources[b]))
    });
    let mut src_col = vec![usize::MAX; cache.sources.len()];
    let sources: Vec<SourceShare> = src_order
        .iter()
        .enumerate()
        .map(|(col, &si)| {
            src_col[si] = col;
            SourceShare {
                source: cache.sources[si].clone(),
                tokens: src_tokens[si],
                share: share(src_tokens[si], total),
            }
        })
        .collect();

    // Daily tokens per harness, laid on a gap-free run of days.
    let today_day = aggregate::now_ms().div_euclid(86_400_000) as i32;
    let first_day = if range == Range::All {
        min_day.unwrap_or(today_day)
    } else {
        since.div_euclid(86_400_000) as i32
    };
    let last_day = first_day.max(today_day);
    let n_days = (last_day - first_day + 1) as usize;
    let mut days: Vec<DayPoint> = (0..n_days)
        .map(|i| DayPoint {
            date: format_day(first_day + i as i32),
            total: 0,
            by_source: vec![0; sources.len()],
        })
        .collect();
    for ((day, src), tok) in day_src {
        if day >= first_day && day <= last_day {
            let col = src_col[src as usize];
            if col != usize::MAX {
                let d = &mut days[(day - first_day) as usize];
                d.by_source[col] += tok;
                d.total += tok;
            }
        }
    }

    // Local weekday × hour, one rollup hour bucket at a time so daylight
    // saving lands every bucket on its own wall-clock hour.
    let mut work = [[0i64; 24]; 7];
    let tz = TimeZone::system();
    for (hour, tokens) in by_hour {
        if let Ok(t) = Timestamp::from_millisecond(hour * 3_600_000) {
            let local = t.to_zoned(tz.clone());
            let wd = local.weekday().to_monday_zero_offset() as usize;
            work[wd][local.hour() as usize] += tokens;
        }
    }

    let mut model_order: Vec<usize> = (0..cache.models.len()).filter(|&i| model_seen[i]).collect();
    model_order.sort_by_key(|&i| std::cmp::Reverse(model_tokens[i]));
    let top_models = model_order
        .into_iter()
        .take(5)
        .map(|i| ModelShare {
            family: cache.model_families[i],
            share: share(model_tokens[i], total),
            model: cache.models[i].clone(),
            tokens: model_tokens[i],
        })
        .collect();

    Ok(OverviewPage {
        range,
        total_tokens: total,
        cost_usd: cost,
        requests,
        cache_served: if input + cache_read > 0 { cache_read as f64 / (input + cache_read) as f64 } else { 0.0 },
        current_streak,
        sources,
        days,
        top_models,
        busiest: busiest(&work),
        work,
    })
}

fn share(part: i64, whole: i64) -> f64 {
    if whole > 0 { part as f64 / whole as f64 } else { 0.0 }
}

const BUSIEST_HOURS: usize = 3;

fn busiest(work: &[[i64; 24]; 7]) -> Option<Busiest> {
    let mut by_hour = [0i64; 24];
    for day in work {
        for (h, t) in day.iter().enumerate() {
            by_hour[h] += t;
        }
    }
    let window = |start: usize| (0..BUSIEST_HOURS).map(|k| by_hour[(start + k) % 24]).sum::<i64>();
    let start = (0..24).max_by_key(|&s| (window(s), std::cmp::Reverse(s)))?;
    if window(start) == 0 {
        return None;
    }
    let in_window = |days: &[[i64; 24]]| -> i64 {
        days.iter().map(|d| (0..BUSIEST_HOURS).map(|k| d[(start + k) % 24]).sum::<i64>()).sum()
    };
    // Per day: five weekdays against two weekend days.
    let weekday = in_window(&work[..5]) as f64 / 5.0;
    let weekend = in_window(&work[5..]) as f64 / 2.0;
    Some(Busiest { start_hour: start as u8, hours: BUSIEST_HOURS as u8, weekend: weekend > weekday })
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    fn event(id: &str, source: Source, model: &str, ts: i64, input: i64, cache_read: i64) -> UsageEvent {
        UsageEvent {
            source,
            source_event_id: id.into(),
            ts,
            session_id: Some("s".into()),
            project: None,
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: input,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: cache_read,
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

    const DAY: i64 = 86_400_000;

    fn store_with_usage() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        let today = now - now % DAY + 3_600_000; // 01:00 UTC today
        store
            .insert_events(&[
                event("a", Source::ClaudeCode, "claude-opus-5", today, 100, 300),
                event("b", Source::ClaudeCode, "claude-sonnet-5", today - 2 * DAY, 50, 0),
                event("c", Source::Codex, "gpt-6", today - 2 * DAY, 30, 70),
                event("d", Source::Codex, "gpt-6", today - 40 * DAY, 1_000, 0),
            ])
            .unwrap();
        store
    }

    #[test]
    fn totals_shares_and_cache_served_follow_the_range() {
        let store = store_with_usage();
        let all = overview_page(&store, Range::All).unwrap();
        assert_eq!(all.total_tokens, 1_550);
        assert_eq!(all.requests, 4);
        assert_eq!(all.sources[0].source, "codex", "most tokens first");
        assert_eq!(all.sources[0].tokens, 1_100);
        assert!((all.cache_served - 370.0 / 1_550.0).abs() < 1e-9);
        assert_eq!(all.top_models[0].model, "gpt-6");
        assert_eq!(all.top_models[0].family, "GPT");

        let month = overview_page(&store, Range::D30).unwrap();
        assert_eq!(month.total_tokens, 550, "the 40-day-old call is outside 30d");
        assert_eq!(month.sources[0].source, "claude_code");
        assert_eq!(month.days.len(), 31, "a gap-free run of days, both ends included");
    }

    #[test]
    fn days_are_gap_free_and_add_up() {
        let store = store_with_usage();
        let all = overview_page(&store, Range::All).unwrap();
        assert_eq!(all.days.len(), 41);
        let sum: i64 = all.days.iter().map(|d| d.total).sum();
        assert_eq!(sum, all.total_tokens);
        for d in &all.days {
            assert_eq!(d.by_source.len(), all.sources.len());
            assert_eq!(d.by_source.iter().sum::<i64>(), d.total);
        }
        assert!(all.days.windows(2).all(|w| w[0].date < w[1].date));
    }

    #[test]
    fn the_week_grid_holds_every_token() {
        let store = store_with_usage();
        let all = overview_page(&store, Range::All).unwrap();
        let grid: i64 = all.work.iter().flatten().sum();
        assert_eq!(grid, all.total_tokens);
        assert!(all.busiest.is_some());
    }

    #[test]
    fn an_empty_store_has_a_quiet_overview() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let page = overview_page(&store, Range::All).unwrap();
        assert_eq!(page.total_tokens, 0);
        assert_eq!(page.days.len(), 1, "just today");
        assert!(page.busiest.is_none());
        assert!(page.top_models.is_empty());
    }

    #[test]
    fn busiest_window_prefers_the_heavier_days_per_day() {
        let mut work = [[0i64; 24]; 7];
        work[5][21] = 100; // Saturday 21:00
        work[0][9] = 120; // Monday 09:00
        let b = busiest(&work).unwrap();
        assert!(b.start_hour <= 9 && 9 < b.start_hour + b.hours, "{b:?}");
        assert!(!b.weekend);
    }
}
