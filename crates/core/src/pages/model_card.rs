//! One model's card: its range's numbers and record, a gap-free run of days
//! for the chart, harnesses, projects and achievements.

use std::collections::HashMap;

use crate::aggregate::{self, Achievement, DbResult};
use crate::families;
use crate::pages::overview::Range;
use crate::pages::{Column, fold_quiet, next_date, utc_date};
use crate::store::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelCard {
    /// The display name.
    pub model: String,
    pub family: &'static str,
    pub range: Range,
    pub tokens: i64,
    pub input_tokens: i64,
    /// Includes reasoning, as every output count does.
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub calls: i64,
    pub sessions: i64,
    /// API-equivalent estimate; `None` when nothing in the range is priced.
    pub cost_usd: Option<f64>,
    pub active_days: i64,
    pub current_streak: i64,
    pub longest_streak: i64,
    /// Of every visible token in the range, 0..=1.
    pub share: f64,
    /// First and last visible call, all time (epoch ms).
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    /// One point per UTC day: the range's days up to today, or for all time
    /// from the model's first day. Gaps are zero.
    pub days: Vec<CardDay>,
    /// Index into `days` of the day with the most tokens.
    pub peak: Option<usize>,
    /// Days in the all-time Big 6, and whether it holds a seat now.
    pub big6_days: i64,
    pub in_big6: bool,
    /// Most tokens first.
    pub harnesses: Vec<CardHarness>,
    /// Most tokens first.
    pub projects: Vec<CardProject>,
    pub achievements: Vec<Achievement>,
}

impl ModelCard {
    /// The daily chart's columns: `days` from the first active one to the
    /// last, idle runs of three days or more folded (`pages::fold_quiet`).
    pub fn columns(&self) -> Vec<Column> {
        fold_quiet(&self.days.iter().map(|d| d.tokens > 0 || d.calls > 0).collect::<Vec<_>>())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardDay {
    /// `YYYY-MM-DD`, UTC.
    pub date: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardHarness {
    pub source: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardProject {
    /// The project's canonical folder ('unknown' for none).
    pub project: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    pub last_ts: Option<i64>,
    /// A colour the user pinned (`#rrggbb`); the view colours the rest.
    pub color: Option<String>,
}

/// `None` when the model has no visible usage at all.
pub fn model_card(store: &Store, model: &str, range: Range) -> DbResult<Option<ModelCard>> {
    let Some(d) = aggregate::model_detail(store, model, range.days())? else {
        return Ok(None);
    };
    let (first_ts, last_ts) = aggregate::model_span(store, &d.model)?;
    let big6 = aggregate::model_big6(store, &d.model)?;
    let achievements = aggregate::model_achievements(store, &d.model)?;
    let pinned: HashMap<String, String> =
        store.get_project_colors()?.into_iter().map(|c| (c.project, c.color)).collect();

    // A gap-free run of days for the chart.
    let today = utc_date(aggregate::now_ms());
    let start = match range {
        Range::All => d.daily.first().map(|x| x.date.clone()).unwrap_or_else(|| today.clone()),
        _ => utc_date(aggregate::cutoff(range.days())),
    };
    let by_date: HashMap<&str, &aggregate::ModelDay> = d.daily.iter().map(|x| (x.date.as_str(), x)).collect();
    let mut days = Vec::new();
    let mut date = start;
    loop {
        let x = by_date.get(date.as_str());
        days.push(CardDay {
            date: date.clone(),
            tokens: x.map_or(0, |x| x.tokens),
            calls: x.map_or(0, |x| x.events),
            cost_usd: x.and_then(|x| x.cost_usd),
        });
        if date >= today {
            break;
        }
        date = next_date(&date);
    }
    let peak = days
        .iter()
        .enumerate()
        .filter(|(_, x)| x.tokens > 0)
        .max_by_key(|(i, x)| (x.tokens, std::cmp::Reverse(*i)))
        .map(|(i, _)| i);

    Ok(Some(ModelCard {
        family: families::family_for(&d.model),
        range,
        tokens: d.tokens,
        input_tokens: d.input_tokens,
        output_tokens: d.output_tokens,
        reasoning_tokens: d.reasoning_tokens,
        cache_read_tokens: d.cache_read_tokens,
        cache_write_tokens: d.cache_write_tokens,
        calls: d.events,
        sessions: d.sessions,
        cost_usd: d.cost_usd,
        active_days: d.active_days,
        current_streak: d.current_streak,
        longest_streak: d.longest_streak,
        share: if d.total_window_tokens > 0 { d.tokens as f64 / d.total_window_tokens as f64 } else { 0.0 },
        first_ts,
        last_ts,
        days,
        peak,
        big6_days: big6.as_ref().map_or(0, |b| b.total_days),
        in_big6: big6.as_ref().and_then(|b| b.stints.last()).is_some_and(|s| s.exited.is_none()),
        harnesses: d
            .by_source
            .into_iter()
            .map(|s| CardHarness { source: s.source, tokens: s.tokens, calls: s.events, cost_usd: s.cost_usd })
            .collect(),
        projects: d
            .by_project
            .into_iter()
            .map(|p| CardProject {
                color: pinned.get(&p.project).cloned(),
                project: p.project,
                tokens: p.tokens,
                calls: p.events,
                cost_usd: p.cost_usd,
                last_ts: p.last_ts,
            })
            .collect(),
        achievements,
        model: d.model,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    const DAY: i64 = 86_400_000;

    fn event(id: &str, model: &str, project: &str, ts: i64, input: i64) -> UsageEvent {
        UsageEvent {
            source: Source::ClaudeCode,
            source_event_id: id.into(),
            ts,
            session_id: Some(format!("s-{id}")),
            project: Some(project.into()),
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: input,
            output_tokens: 10,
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
                event("a", "claude-opus-4-6", "/tmp/one", now - 3 * DAY, 100),
                event("b", "claude-opus-4-6", "/tmp/one", now - 3 * DAY, 50),
                event("c", "claude-opus-4-6", "/tmp/two", now - DAY, 200),
                event("d", "claude-opus-4-6-20260101", "/tmp/two", now - 20 * DAY, 30),
                event("e", "gpt-5", "/tmp/one", now - DAY, 1000),
            ])
            .unwrap();
        store
            .merge_models(&["claude-opus-4-6".to_string(), "claude-opus-4-6-20260101".to_string()], "claude-opus-4-6")
            .unwrap();
        store.set_project_color("/tmp/two", "#ff1f6f").unwrap();
        store
    }

    #[test]
    fn a_card_fills_every_day_and_matches_its_detail() {
        let store = store();
        let card = model_card(&store, "claude-opus-4-6", Range::All).unwrap().unwrap();
        // The alias's day counts under the display name, and the run starts there.
        assert_eq!(card.days.len(), 21);
        assert_eq!(card.days.iter().map(|d| d.tokens).sum::<i64>(), card.tokens);
        assert_eq!(card.days.iter().map(|d| d.calls).sum::<i64>(), card.calls);
        assert_eq!(card.calls, 4);
        let detail = aggregate::model_detail(&store, "claude-opus-4-6", 0).unwrap().unwrap();
        for day in &detail.daily {
            let ours = card.days.iter().find(|d| d.date == day.date).unwrap();
            assert_eq!((ours.tokens, ours.calls), (day.tokens, day.events));
        }
        let peak = &card.days[card.peak.unwrap()];
        assert_eq!(peak.tokens, 210);
        // The chart folds the sixteen idle days after the alias's day, keeps
        // the one-day gap, and stops at the last active day.
        assert_eq!(
            card.columns(),
            vec![Column::Day(0), Column::Quiet { first: 1, days: 16 }, Column::Day(17), Column::Day(18), Column::Day(19)]
        );
        assert!((card.share - card.tokens as f64 / (card.tokens + 1010) as f64).abs() < 1e-9);
        assert_eq!(card.projects.len(), 2);
        assert_eq!(card.projects.iter().find(|p| p.project == "/tmp/two").unwrap().color.as_deref(), Some("#ff1f6f"));
        assert!(card.first_ts.unwrap() < card.last_ts.unwrap());
    }

    #[test]
    fn a_short_range_keeps_its_window_and_the_all_time_span() {
        let store = store();
        let card = model_card(&store, "claude-opus-4-6", Range::D7).unwrap().unwrap();
        assert!((8..=9).contains(&card.days.len()), "{}", card.days.len());
        assert_eq!(card.tokens, 380);
        // "since" stays the model's first call ever, outside the window.
        let all = model_card(&store, "claude-opus-4-6", Range::All).unwrap().unwrap();
        assert_eq!(card.first_ts, all.first_ts);
    }

    #[test]
    fn an_alias_opens_its_display_models_card_and_unknown_names_none() {
        let store = store();
        assert!(model_card(&store, "nope", Range::All).unwrap().is_none());
        for range in Range::ALL {
            assert!(model_card(&store, "gpt-5", range).unwrap().is_some());
        }
    }
}
