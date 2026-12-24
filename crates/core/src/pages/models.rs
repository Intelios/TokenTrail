//! The Models page: every display model in the range with its harness shares
//! and 90-day trend, the range's totals, and the leaderboard feed.
//!
//! Ordering by a measure, the top six, the top and costliest model and search
//! are left to the view, which derives them from `rows`: switching measure or
//! typing never asks the database anything. Neither does narrowing the page to
//! open or closed models: the snapshot has a `Group` for each.

use std::collections::{HashMap, HashSet};

use crate::aggregate::{self, DbResult};
use crate::logos::{self, Brand};
use crate::pages::overview::Range;
use crate::rollup::{add_cost, RollupCache};
use crate::store::Store;
use crate::weights::{Answers, Weights};

/// Days in a row's trend: the last 90, today included, oldest first.
pub const TREND_DAYS: usize = 90;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelsPage {
    pub range: Range,
    /// Most tokens first.
    pub rows: Vec<ModelRow>,
    pub all: Group,
    pub open: Group,
    pub closed: Group,
}

impl ModelsPage {
    /// The figures of the models with these weights, or of every model.
    pub fn group(&self, weights: Option<Weights>) -> &Group {
        match weights {
            None => &self.all,
            Some(Weights::Open) => &self.open,
            Some(Weights::Closed) => &self.closed,
        }
    }

    /// Those models, most tokens first.
    pub fn rows_in(&self, weights: Option<Weights>) -> impl Iterator<Item = &ModelRow> {
        self.rows.iter().filter(move |r| weights.is_none() || r.weights == weights)
    }
}

/// What some of the range's models add up to, and the race among them alone.
/// A model nobody can place is in `all` only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Group {
    pub tokens: i64,
    /// API-equivalent estimate; `None` when nothing in the range is priced.
    pub cost_usd: Option<f64>,
    pub calls: i64,
    /// Days in the range any of them was used.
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
    /// Open or closed; `None` when nobody knows.
    pub weights: Option<Weights>,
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
    let cache = RollupCache::get(store)?;
    let (pricing, aliases) = (store.pricing(), store.get_model_aliases()?);
    let answers = Answers::new(pricing.list(), &aliases);

    let now = aggregate::now_ms();
    let today_day = now.div_euclid(86_400_000) as i32;
    let since = aggregate::cutoff(days);
    let trend_since = aggregate::cutoff(TREND_DAYS as i64 + 1);

    // Pre-resolve weights once per display model index.
    let model_weights: Vec<Option<Weights>> = cache.models.iter().map(|m| answers.of(m)).collect();

    #[derive(Default)]
    struct ModelAgg {
        tokens: i64,
        calls: i64,
        cost: Option<f64>,
        days: HashSet<i32>,
        harnesses: HashMap<u16, i64>,
    }
    let mut acc: Vec<ModelAgg> = (0..cache.models.len()).map(|_| ModelAgg::default()).collect();
    let mut all_days: HashSet<i32> = HashSet::new();
    let mut open_days: HashSet<i32> = HashSet::new();
    let mut closed_days: HashSet<i32> = HashSet::new();
    let mut trends: HashMap<u16, [i64; TREND_DAYS]> = HashMap::new();

    // If the range already covers the 90-day trend window (e.g. 90d, 1y, All),
    // compute trends in the same single pass.
    let covers_trend = since <= trend_since;
    cache.window(store, Some(since))?.for_each_visible(|r| {
        let tok = r.tokens();
        let m = &mut acc[r.model as usize];
        m.tokens += tok;
        m.calls += r.n as i64;
        add_cost(&mut m.cost, r);
        m.days.insert(r.day);
        *m.harnesses.entry(r.source).or_insert(0) += tok;

        all_days.insert(r.day);
        match model_weights[r.model as usize] {
            Some(Weights::Open) => {
                open_days.insert(r.day);
            }
            Some(Weights::Closed) => {
                closed_days.insert(r.day);
            }
            None => {}
        }

        if covers_trend && r.min_ts >= trend_since {
            let back = today_day - r.day;
            if (0..TREND_DAYS as i32).contains(&back) {
                trends.entry(r.model).or_insert([0; TREND_DAYS])[TREND_DAYS - 1 - back as usize] += tok;
            }
        }
    });

    if !covers_trend {
        cache.window(store, Some(trend_since))?.for_each_visible(|r| {
            let back = today_day - r.day;
            if (0..TREND_DAYS as i32).contains(&back) {
                trends.entry(r.model).or_insert([0; TREND_DAYS])[TREND_DAYS - 1 - back as usize] += r.tokens();
            }
        });
    }

    let mut rows: Vec<ModelRow> = acc
        .into_iter()
        .enumerate()
        .filter(|(_, m)| m.calls > 0)
        .map(|(i, m)| {
            let mut harnesses: Vec<(String, i64)> = m
                .harnesses
                .into_iter()
                .filter(|&(_, tok)| tok > 0)
                .map(|(src, tok)| (cache.sources[src as usize].clone(), tok))
                .collect();
            harnesses.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let model = cache.models[i].clone();
            ModelRow {
                family: cache.model_families[i],
                logo: logos::for_model(&model),
                weights: model_weights[i],
                harnesses,
                trend: trends.remove(&(i as u16)).unwrap_or([0; TREND_DAYS]),
                model,
                tokens: m.tokens,
                calls: m.calls,
                cost_usd: m.cost,
                active_days: m.days.len() as i64,
            }
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.tokens));

    let group = |weights: Option<Weights>, active: i64| -> DbResult<Group> {
        let takes = |of: Option<Weights>| weights.is_none() || of == weights;
        let events = match weights {
            None => aggregate::leaderboard_events(store, days)?,
            Some(_) => aggregate::leaderboard_events_among(store, days, |model| takes(answers.of(model)))?,
        };
        let mut group = Group { active_days: active, feed: feed(events), ..Group::default() };
        for r in rows.iter().filter(|r| takes(r.weights)) {
            group.tokens += r.tokens;
            group.calls += r.calls;
            if let Some(c) = r.cost_usd {
                group.cost_usd = Some(group.cost_usd.unwrap_or(0.0) + c);
            }
        }
        Ok(group)
    };
    let (all, open, closed) = (
        group(None, all_days.len() as i64)?,
        group(Some(Weights::Open), open_days.len() as i64)?,
        group(Some(Weights::Closed), closed_days.len() as i64)?,
    );
    Ok(ModelsPage { range, rows, all, open, closed })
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
        assert_eq!((page.all.tokens, page.all.calls), (1550, 5));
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
            ("ergo:cloud", Some(Brand::Ergo)),
            ("Amazon-FMR/Ergo", Some(Brand::Ergo)),
            ("bedrock/us.amazon.ergo-1.0", Some(Brand::Ergo)),
            ("beam:cloud", Some(Brand::Reflection)),
            ("longcat-2.5-preview-free", Some(Brand::Longcat)),
            ("meta/muse-ember-1.1:free", Some(Brand::Meta)),
            ("deepseek-v4.1-flash:1017-cloud", Some(Brand::Deepseek)),
            ("stealth/ox-alpha", None),
            ("subq-savant-1.4", Some(Brand::Subquadratic)),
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
        assert_eq!(page.all.tokens, 1400);
        assert_eq!(page.rows[0].harnesses.iter().map(|h| h.1).sum::<i64>(), 1000);
        for range in Range::ALL {
            models_page(&store, range).unwrap();
        }
    }

    /// Open and closed are each the page as if only those models existed.
    #[test]
    fn open_and_closed_models_race_among_themselves() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event("a1", Source::ClaudeCode, "claude-opus-5-5", now - 3 * DAY, 9_000),
                event("a2", Source::ClaudeCode, "claude-opus-5-5", now - DAY, 9_000),
                event("b1", Source::Opencode, "glm-5.3", now - 2 * DAY, 500),
                event("c1", Source::Opencode, "deepseek-v4.1-flash", now - 2 * DAY, 400),
                event("c2", Source::Opencode, "deepseek-v4.1-flash", now - DAY, 300),
                event("d1", Source::Opencode, "glm-5.4", now - DAY, 50),
                event("e1", Source::Opencode, "stealth/union-alpha", now - 5 * DAY, 10),
            ])
            .unwrap();
        let page = models_page(&store, Range::All).unwrap();
        let names = |w| page.rows_in(w).map(|r| r.model.as_str()).collect::<Vec<_>>();
        assert_eq!(names(None).len(), 5);
        assert_eq!(names(Some(Weights::Open)), ["deepseek-v4.1-flash", "glm-5.3"]);
        assert_eq!(names(Some(Weights::Closed)), ["claude-opus-5-5", "glm-5.4"]);

        let of = |g: &Group| (g.tokens, g.calls, g.active_days);
        assert_eq!(of(&page.open), (1_200, 3, 2));
        assert_eq!(of(&page.closed), (18_050, 3, 2));
        assert_eq!(of(&page.all), (19_260, 7, 4), "the one nobody can place is in all only");
        assert_eq!(page.all.active_days, aggregate::active_days_for_range(&store, 0).unwrap());

        let passes = |g: &Group| -> Vec<(String, Option<i64>)> {
            g.feed
                .iter()
                .filter_map(|i| match i {
                    FeedItem::One(e) if e.kind == FeedKind::Overtake => Some((e.model.clone(), e.rank)),
                    _ => None,
                })
                .collect()
        };
        let pass = "deepseek-v4.1-flash".to_string();
        assert_eq!(passes(&page.all), [(pass.clone(), Some(2))]);
        assert_eq!(passes(&page.open), [(pass, Some(1))], "first among the open ones");
        assert!(passes(&page.closed).is_empty());
        let empty = models_page(&Store::open(std::path::Path::new(":memory:")).unwrap(), Range::D7).unwrap();
        assert_eq!((&empty.all, &empty.open), (&Group::default(), &Group::default()));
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
