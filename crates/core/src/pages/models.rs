//! The Models page: every display model in the range with its harness shares
//! and 90-day trend, the range's totals, and the leaderboard feed.
//!
//! Ordering by a measure, the top six, the top and costliest model and search
//! are left to the view, which derives them from `rows`: switching measure or
//! typing never asks the database anything.

use std::collections::HashMap;

use crate::aggregate::{self, DbResult};
use crate::families;
use crate::logos::{self, Brand};
use crate::pages::overview::Range;
use crate::pages::{days_between, utc_date};
use crate::store::Store;

/// Days in a row's trend: the last 90, today included, oldest first.
pub const TREND_DAYS: usize = 90;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelsPage {
    pub range: Range,
    /// Most tokens first.
    pub rows: Vec<ModelRow>,
    pub tokens: i64,
    /// API-equivalent estimate; `None` when nothing in the range is priced.
    pub cost_usd: Option<f64>,
    pub calls: i64,
    /// Days in the range with any visible usage.
    pub active_days: i64,
    /// Newest first.
    pub feed: Vec<FeedItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub model: String,
    /// Brand family from `families::family_for`, for the model's colour.
    pub family: &'static str,
    /// Its maker's logo, when the name says who that is.
    pub logo: Option<Brand>,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    pub active_days: i64,
    /// Tokens per harness in the range, most first.
    pub harnesses: Vec<(String, i64)>,
    /// Tokens per UTC day over the last 90 (whatever the range), oldest
    /// first, today last.
    pub trend: [i64; TREND_DAYS],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedKind {
    /// Passed `other` for rank `rank`; `tokens` is the lead it opened.
    Overtake,
    /// Took Big 6 seat `rank` (from `other`, when one was displaced).
    Promotion,
    /// Lost its Big 6 seat (to `other`) after `tenure_days`.
    Demotion,
    /// Entered the top 5 for the first time, with history before it.
    Debut,
    /// A new daily high; `tokens` is the day's.
    Record,
    /// Its first day ever; `tokens` is the day's.
    FirstSeen,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedEvent {
    pub kind: FeedKind,
    pub model: String,
    pub other: Option<String>,
    pub rank: Option<i64>,
    /// `YYYY-MM-DD`, UTC.
    pub date: String,
    pub tokens: i64,
    pub tenure_days: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FeedItem {
    One(FeedEvent),
    /// One model passing several others on one day, told as one line that
    /// opens onto each pass. Passes keep the leaderboard's order.
    Group { model: String, date: String, passes: Vec<FeedEvent> },
}

impl FeedItem {
    /// Stable identity for the view: the date, the model and what it did.
    pub fn key(&self) -> String {
        match self {
            FeedItem::One(e) => {
                format!("{}/{:?}/{}/{}", e.date, e.kind, e.model, e.other.as_deref().unwrap_or(""))
            }
            FeedItem::Group { model, date, .. } => format!("{date}/group/{model}"),
        }
    }
}

pub fn models_page(store: &Store, range: Range) -> DbResult<ModelsPage> {
    let days = range.days();
    let stats = aggregate::model_stats(store, days)?;
    let mut harnesses: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for (model, source, tokens) in aggregate::model_harnesses(store, days)? {
        if tokens > 0 {
            harnesses.entry(model).or_default().push((source, tokens));
        }
    }

    // The daily trend: the last slot is today, the first 89 days back.
    let today = utc_date(aggregate::now_ms());
    let mut trends: HashMap<String, [i64; TREND_DAYS]> = HashMap::new();
    for row in aggregate::daily_by_model(store, TREND_DAYS as i64 + 1)? {
        let Some(back) = days_between(&row.date, &today) else { continue };
        if !(0..TREND_DAYS as i64).contains(&back) {
            continue;
        }
        trends.entry(row.model).or_insert([0; TREND_DAYS])[TREND_DAYS - 1 - back as usize] += row.tokens;
    }

    let mut page = ModelsPage {
        range,
        rows: Vec::with_capacity(stats.len()),
        tokens: 0,
        cost_usd: None,
        calls: 0,
        active_days: aggregate::active_days_for_range(store, days)?,
        feed: feed(aggregate::leaderboard_events(store, days)?),
    };
    for s in stats {
        page.tokens += s.tokens;
        page.calls += s.events;
        if let Some(c) = s.cost_usd {
            page.cost_usd = Some(page.cost_usd.unwrap_or(0.0) + c);
        }
        page.rows.push(ModelRow {
            family: families::family_for(&s.model),
            logo: logos::for_model(&s.model),
            harnesses: harnesses.remove(&s.model).unwrap_or_default(),
            trend: trends.remove(&s.model).unwrap_or([0; TREND_DAYS]),
            model: s.model,
            tokens: s.tokens,
            calls: s.events,
            cost_usd: s.cost_usd,
            active_days: s.active_days,
        });
    }
    Ok(page)
}

/// The leaderboard's events as feed lines. A model's overtakes on one day
/// fold into one group line when there is more than one of them.
fn feed(events: Vec<aggregate::LeaderboardEvent>) -> Vec<FeedItem> {
    let events: Vec<FeedEvent> = events
        .into_iter()
        .filter_map(|e| {
            let kind = match e.kind.as_str() {
                "overtake" => FeedKind::Overtake,
                "promotion" => FeedKind::Promotion,
                "demotion" => FeedKind::Demotion,
                "debut" => FeedKind::Debut,
                "record" => FeedKind::Record,
                "first_seen" => FeedKind::FirstSeen,
                _ => return None,
            };
            Some(FeedEvent {
                kind,
                model: e.model,
                other: e.other_model,
                rank: e.rank,
                date: e.date,
                tokens: e.tokens,
                tenure_days: e.tenure_days,
            })
        })
        .collect();
    let mut out: Vec<FeedItem> = Vec::with_capacity(events.len());
    let mut used = vec![false; events.len()];
    for i in 0..events.len() {
        if used[i] {
            continue;
        }
        let e = &events[i];
        if e.kind == FeedKind::Overtake {
            let same: Vec<usize> = (i..events.len())
                .filter(|&j| {
                    !used[j]
                        && events[j].kind == FeedKind::Overtake
                        && events[j].date == e.date
                        && events[j].model == e.model
                })
                .collect();
            if same.len() > 1 {
                for &j in &same {
                    used[j] = true;
                }
                out.push(FeedItem::Group {
                    model: e.model.clone(),
                    date: e.date.clone(),
                    passes: same.iter().map(|&j| events[j].clone()).collect(),
                });
                continue;
            }
        }
        used[i] = true;
        out.push(FeedItem::One(e.clone()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    const DAY: i64 = 86_400_000;

    fn event(id: &str, source: Source, model: &str, ts: i64, input: i64) -> UsageEvent {
        UsageEvent {
            source,
            source_event_id: id.into(),
            ts,
            session_id: Some(format!("s-{id}")),
            project: Some("/tmp/p".into()),
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: input,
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

    fn store() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event("a1", Source::ClaudeCode, "claude-opus-4-6", now - DAY, 700),
                event("a2", Source::Opencode, "claude-opus-4-6", now - 2 * DAY, 300),
                event("a3", Source::ClaudeCode, "claude-opus-4-6", now - 40 * DAY, 100),
                event("b1", Source::Codex, "gpt-5", now - DAY, 400),
                event("old", Source::Codex, "gpt-5", now - 200 * DAY, 50),
                event("h1", Source::Codex, "secret-model", now - DAY, 9_000),
            ])
            .unwrap();
        store.hide_models(&["secret-model".to_string()]).unwrap();
        store
    }

    #[test]
    fn rows_carry_harness_shares_and_a_daily_trend() {
        let store = store();
        let page = models_page(&store, Range::All).unwrap();
        let names: Vec<&str> = page.rows.iter().map(|r| r.model.as_str()).collect();
        assert_eq!(names, ["claude-opus-4-6", "gpt-5"], "hidden models are left out");
        let opus = &page.rows[0];
        assert_eq!(opus.tokens, 1100);
        assert_eq!(opus.harnesses, [("claude_code".to_string(), 800), ("opencode".to_string(), 300)]);
        assert_eq!(opus.harnesses.iter().map(|h| h.1).sum::<i64>(), opus.tokens);
        // The trend covers the last 90 days only, a slot a day: yesterday's
        // calls are second from the end, the 40-day-old one 41 from it, and
        // gpt-5's 200-day-old call is in none.
        assert_eq!(opus.trend.iter().sum::<i64>(), 1100);
        assert_eq!((opus.trend[TREND_DAYS - 2], opus.trend[TREND_DAYS - 3], opus.trend[TREND_DAYS - 41]), (700, 300, 100));
        assert_eq!(opus.trend[TREND_DAYS - 1], 0, "nothing today");
        assert_eq!(page.rows[1].trend.iter().sum::<i64>(), 400);
        assert_eq!((page.tokens, page.calls), (1550, 5));
        assert_eq!(page.rows[0].family, "Claude");
        assert_eq!((page.rows[0].logo, page.rows[1].logo), (Some(Brand::Claude), Some(Brand::Openai)));
    }

    /// Names as harnesses write them, vendors, tags and all.
    #[test]
    fn a_row_carries_its_makers_logo_or_none() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let cases = [
            ("devin/swe-2-max", Some(Brand::Cognition)),
            ("hy4:cloud", Some(Brand::Hunyuan)),
            ("ergo:cloud", Some(Brand::Nova)),
            ("beam:cloud", Some(Brand::Reflection)),
            ("longcat-2.5-preview-free", Some(Brand::Longcat)),
            ("meta/muse-ember-1.1:free", Some(Brand::Meta)),
            ("deepseek-v4.1-flash:1017-cloud", Some(Brand::Deepseek)),
            ("stealth/ox-alpha", None),
            ("subq-savant-1.4", None),
        ];
        let now = aggregate::now_ms();
        let events: Vec<_> = cases.iter().map(|(m, _)| event(m, Source::Opencode, m, now - DAY, 100)).collect();
        store.insert_events(&events).unwrap();
        let page = models_page(&store, Range::All).unwrap();
        for (model, logo) in cases {
            let row = page.rows.iter().find(|r| r.model == model).unwrap_or_else(|| panic!("no row for {model}"));
            assert_eq!(row.logo, logo, "{model}");
        }
    }

    #[test]
    fn a_range_narrows_every_figure() {
        let store = store();
        let page = models_page(&store, Range::D7).unwrap();
        assert_eq!(page.tokens, 1400);
        assert_eq!(page.rows[0].harnesses.iter().map(|h| h.1).sum::<i64>(), 1000);
        for range in Range::ALL {
            models_page(&store, range).unwrap();
        }
    }

    #[test]
    fn same_day_overtakes_by_one_model_group() {
        let e = |kind: &str, model: &str, other: &str, date: &str| aggregate::LeaderboardEvent {
            kind: kind.into(),
            model: model.into(),
            other_model: Some(other.into()),
            rank: Some(2),
            date: date.into(),
            tokens: 10,
            tenure_days: None,
        };
        let items = feed(vec![
            e("overtake", "a", "b", "2026-12-02"),
            e("overtake", "c", "d", "2026-12-02"),
            e("overtake", "a", "e", "2026-12-02"),
            e("overtake", "a", "f", "2026-12-01"),
            e("promotion", "g", "h", "2026-12-01"),
        ]);
        assert_eq!(items.len(), 4);
        match &items[0] {
            FeedItem::Group { model, passes, .. } => {
                assert_eq!(model, "a");
                let others: Vec<_> = passes.iter().map(|p| p.other.as_deref().unwrap()).collect();
                assert_eq!(others, ["b", "e"]);
            }
            other => panic!("expected a group, got {other:?}"),
        }
        assert!(matches!(&items[1], FeedItem::One(e) if e.model == "c"));
        assert!(matches!(&items[2], FeedItem::One(e) if e.model == "a" && e.date == "2026-12-01"));
        assert!(matches!(&items[3], FeedItem::One(e) if e.kind == FeedKind::Promotion));
    }
}
