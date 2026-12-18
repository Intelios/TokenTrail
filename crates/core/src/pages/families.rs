//! The Families page: every family's measures in the range, its model line
//! and daily history. Ordering, shares and summaries are view-local.

use std::collections::HashMap;

use crate::aggregate::{self, DbResult};
use crate::pages::family::{
    self, add_cost, family_series, in_range, page_dates, range_start, FamilyDay, FamilyModel,
    History,
};
use crate::pages::overview::Range;
use crate::store::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct FamiliesPage {
    pub range: Range,
    /// In the order the store returned (most tokens first); the view sorts by
    /// its chosen measure, keeping `Other` last.
    pub rows: Vec<FamilyRow>,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    pub active_days: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FamilyRow {
    pub family: String,
    pub is_other: bool,
    /// All-time family order, for unbranded palette colours.
    pub color_rank: usize,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    /// First visible call ever, all time.
    pub first_date: Option<String>,
    pub models: Vec<FamilyModel>,
    /// Every day in the page's run, for trends and activity strips.
    pub days: Vec<FamilyDay>,
}

pub fn families_page(store: &Store, range: Range) -> DbResult<FamiliesPage> {
    let stats = aggregate::family_stats(store, range.days())?;
    let history = History::load(store)?;
    let source_measures = aggregate::model_source_measures(store, range.days())?;
    let order = history.colour_order();
    let color_rank: HashMap<String, usize> =
        order.into_iter().enumerate().map(|(i, f)| (f, i)).collect();
    let dates = page_dates(range, history.earliest.as_deref());
    let start = range_start(range);

    let mut rows = Vec::with_capacity(stats.len());
    let mut tokens = 0;
    let mut calls = 0;
    let mut cost = None;
    let mut active = vec![false; dates.len()];

    for stat in stats {
        let span_stats: Vec<_> = stat
            .models
            .iter()
            .map(|m| {
                (
                    m.model.clone(),
                    m.tokens,
                    m.events,
                    m.cost_usd,
                    m.active_days,
                    family::ModelSpan {
                        first_ts: m.first_ts,
                        last_ts: m.last_ts,
                    },
                )
            })
            .collect();
        let models: Vec<String> = stat.models.iter().map(|m| m.model.clone()).collect();
        let (days, model_rows) =
            family_series(&models, &history, &dates, &source_measures, &span_stats);
        for (i, day) in days.iter().enumerate() {
            if in_range(&day.date, start.as_deref()) && (day.tokens > 0 || day.calls > 0) {
                active[i] = true;
            }
        }
        tokens += stat.tokens;
        calls += stat.events;
        cost = add_cost(cost, stat.cost_usd);
        rows.push(FamilyRow {
            is_other: stat.family == "Other",
            color_rank: color_rank.get(&stat.family).copied().unwrap_or(0),
            first_date: history.first_date(&stat.family),
            family: stat.family,
            tokens: stat.tokens,
            calls: stat.events,
            cost_usd: stat.cost_usd,
            models: model_rows,
            days,
        });
    }

    Ok(FamiliesPage {
        range,
        rows,
        tokens,
        calls,
        cost_usd: cost,
        active_days: active.into_iter().filter(|a| *a).count() as i64,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::models::{Source, UsageEvent};
    use crate::pages::family::Measure;
    use crate::store::Store;

    use super::*;

    const DAY: i64 = 86_400_000;

    fn event(id: &str, model: &str, source: Source, ts: i64, input: i64) -> UsageEvent {
        UsageEvent {
            source,
            source_event_id: id.into(),
            ts,
            session_id: Some(format!("s-{id}")),
            project: Some("/tmp/one".into()),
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
        let store = Store::open(Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event(
                    "a",
                    "claude-opus-4-6",
                    Source::ClaudeCode,
                    now - 2 * DAY,
                    100,
                ),
                event("b", "gpt-5", Source::Codex, now - DAY, 200),
                event("c", "mystery-model", Source::Opencode, now - DAY, 50),
            ])
            .unwrap();
        store
    }

    #[test]
    fn family_rows_keep_their_models_days_and_other() {
        let store = store();
        let page = families_page(&store, Range::All).unwrap();
        assert_eq!(page.tokens, 380);
        let claude = page.rows.iter().find(|r| r.family == "Claude").unwrap();
        assert_eq!(claude.models.len(), 1);
        assert_eq!(claude.models[0].harnesses[0].source, "claude_code");
        let total: i64 = claude.days.iter().map(|d| d.tokens).sum();
        assert_eq!(total, 110);
        let other = page.rows.iter().find(|r| r.family == "Other").unwrap();
        assert_eq!(other.tokens, 60);
        assert!(other.is_other);
        let day = claude.days.iter().find(|d| d.tokens > 0).unwrap();
        assert_eq!(day.measure(Measure::Tokens), 110.0);
    }

    #[test]
    fn colours_use_all_time_order_not_the_range() {
        let store = store();
        let all = families_page(&store, Range::All).unwrap();
        let recent = families_page(&store, Range::D7).unwrap();
        let a = all
            .rows
            .iter()
            .find(|r| r.family == "Claude")
            .unwrap()
            .color_rank;
        let b = recent
            .rows
            .iter()
            .find(|r| r.family == "Claude")
            .unwrap()
            .color_rank;
        assert_eq!(a, b);
    }
    #[test]
    fn hidden_models_leave_the_family_page_and_ranges_filter_it() {
        let store = store();
        let now = aggregate::now_ms();
        store
            .insert_events(&[event(
                "old",
                "claude-opus-4-6",
                Source::ClaudeCode,
                now - 40 * DAY,
                1000,
            )])
            .unwrap();
        let recent = families_page(&store, Range::D7).unwrap();
        assert!(!recent
            .rows
            .iter()
            .any(|r| r.family == "Claude" && r.models.iter().any(|m| m.tokens == 1100)));
        store.hide_models(&["gpt-5".into()]).unwrap();
        let page = families_page(&store, Range::All).unwrap();
        assert!(!page.rows.iter().any(|r| r.family == "GPT"));
        assert_eq!(page.rows.iter().map(|r| r.tokens).sum::<i64>(), page.tokens);
    }

    #[test]
    fn an_alias_moves_a_models_history_into_its_new_family() {
        let store = store();
        let now = aggregate::now_ms();
        store
            .insert_events(&[event("x", "claude-old", Source::ClaudeCode, now - DAY, 40)])
            .unwrap();
        assert!(families_page(&store, Range::All)
            .unwrap()
            .rows
            .iter()
            .any(|r| r.family == "Claude"));
        store
            .merge_models(&["claude-old".into(), "gpt-5".into()], "gpt-5")
            .unwrap();
        let page = families_page(&store, Range::All).unwrap();
        assert_eq!(
            page.rows
                .iter()
                .find(|r| r.family == "Claude")
                .unwrap()
                .tokens,
            110
        );
        let gpt = page.rows.iter().find(|r| r.family == "GPT").unwrap();
        assert_eq!(gpt.tokens, 260);
    }
}
