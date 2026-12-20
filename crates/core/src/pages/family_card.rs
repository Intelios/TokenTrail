//! One family's card: its range numbers, record, daily history, model line,
//! handovers, harnesses, projects and achievements.

use std::collections::{HashMap, HashSet};

use crate::aggregate::{self, Achievement, DbResult};
use crate::families;
use crate::pages::family::{
    family_series, in_range, leadership, page_dates, range_start, FamilyDay, FamilyHarness,
    FamilyModel, Handover, History, ModelSpan,
};
use crate::pages::overview::Range;
use crate::pages::{fold_quiet, range_palette, Column, ProjectPaint};
use crate::store::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct FamilyCard {
    pub family: String,
    pub is_other: bool,
    pub color_rank: usize,
    pub range: Range,
    pub tokens: i64,
    pub calls: i64,
    pub sessions: i64,
    pub cost_usd: Option<f64>,
    pub active_days: i64,
    pub current_streak: i64,
    pub longest_streak: i64,
    pub share: f64,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub peak_day: Option<String>,
    pub peak_day_tokens: i64,
    pub handovers: Vec<Handover>,
    pub models: Vec<FamilyModel>,
    pub days: Vec<FamilyDay>,
    pub harnesses: Vec<FamilyHarness>,
    pub projects: Vec<FamilyProject>,
    pub project_pins: Vec<String>,
    pub achievements: Vec<Achievement>,
}

impl FamilyCard {
    /// The daily chart's columns: from the first active day to the last,
    /// idle runs of three days or more folded (`pages::fold_quiet`).
    pub fn columns(&self) -> Vec<Column> {
        fold_quiet(&self.days.iter().map(|d| d.tokens > 0 || d.calls > 0).collect::<Vec<_>>())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FamilyProject {
    pub project: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    pub last_ts: Option<i64>,
    pub mostly: Option<String>,
    pub paint: ProjectPaint,
}

pub fn family_card(store: &Store, family: &str, range: Range) -> DbResult<Option<FamilyCard>> {
    let Some(canonical) = families::canonical_family_name(family) else {
        return Ok(None);
    };
    let Some(detail) = aggregate::family_detail(store, canonical, range.days())? else {
        return Ok(None);
    };
    let family = detail.family.clone();
    let history = History::load(store)?;
    let source_measures = aggregate::model_source_measures(store, range.days())?;
    let order = history.colour_order();
    let color_rank = order.iter().position(|f| f == &family).unwrap_or(0);
    let first_date = history.first_date(&family);
    let dates = page_dates(range, first_date.as_deref());
    let first_in_range = match range {
        Range::All => first_date.clone(),
        _ => range_start(range),
    };

    let stats: Vec<_> = detail
        .models
        .iter()
        .map(|m| {
            (
                m.model.clone(),
                m.tokens,
                m.events,
                m.cost_usd,
                m.active_days,
                ModelSpan {
                    first_ts: m.first_ts,
                    last_ts: m.last_ts,
                },
            )
        })
        .collect();
    let models: Vec<String> = detail.models.iter().map(|m| m.model.clone()).collect();
    let (days, model_rows) = family_series(&models, &history, &dates, &source_measures, &stats);
    let model_set: HashSet<&str> = models.iter().map(String::as_str).collect();

    let mut mostly: HashMap<String, (String, i64)> = HashMap::new();
    for row in aggregate::project_model_measures(store, range.days())? {
        if !model_set.contains(row.model.as_str()) || row.project == "unknown" {
            continue;
        }
        mostly
            .entry(row.project)
            .and_modify(|(name, best)| {
                if row.tokens > *best || (row.tokens == *best && row.model < *name) {
                    *name = row.model.clone();
                    *best = row.tokens;
                }
            })
            .or_insert((row.model, row.tokens));
    }

    let (paints, project_pins) = range_palette(store, range)?;
    let mut projects: Vec<FamilyProject> = detail
        .by_project
        .iter()
        .filter(|p| p.project != "unknown")
        .map(|p| FamilyProject {
            mostly: mostly.get(&p.project).map(|(m, _)| m.clone()),
            paint: paints.get(&p.project).cloned().unwrap_or_default(),
            project: p.project.clone(),
            tokens: p.tokens,
            calls: p.events,
            cost_usd: p.cost_usd,
            last_ts: p.last_ts,
        })
        .collect();
    projects.sort_by(|a, b| {
        b.tokens
            .cmp(&a.tokens)
            .then_with(|| a.project.cmp(&b.project))
    });

    let is_other = family == "Other";
    let achievements = if is_other {
        Vec::new()
    } else {
        aggregate::family_achievements(store, &family)?
    };
    let all_handovers = leadership(&history, &family, &crate::pages::utc_date(aggregate::now_ms()));
    let handovers: Vec<Handover> = if is_other {
        Vec::new()
    } else {
        all_handovers
            .into_iter()
            .filter(|h| in_range(&h.date, first_in_range.as_deref()))
            .collect()
    };

    Ok(Some(FamilyCard {
        family,
        is_other,
        color_rank,
        range,
        tokens: detail.tokens,
        calls: detail.events,
        sessions: detail.sessions,
        cost_usd: detail.cost_usd,
        active_days: detail.active_days,
        current_streak: detail.current_streak,
        longest_streak: detail.longest_streak,
        share: if detail.total_window_tokens > 0 {
            detail.tokens as f64 / detail.total_window_tokens as f64
        } else {
            0.0
        },
        first_ts: detail.first_ts,
        last_ts: detail.last_ts,
        peak_day: detail.peak_day,
        peak_day_tokens: detail.peak_day_tokens,
        handovers,
        models: model_rows,
        days,
        harnesses: detail
            .by_source
            .into_iter()
            .map(|s| FamilyHarness {
                source: s.source,
                tokens: s.tokens,
                calls: s.events,
                cost_usd: s.cost_usd,
            })
            .collect(),
        projects,
        project_pins,
        achievements,
    }))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::models::{Source, UsageEvent};

    use super::*;

    const DAY: i64 = 86_400_000;

    fn event(id: &str, model: &str, ts: i64, tokens: i64) -> UsageEvent {
        UsageEvent {
            source: Source::ClaudeCode,
            source_event_id: id.into(),
            ts,
            session_id: Some(format!("s-{id}")),
            project: Some("/tmp/one".into()),
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: tokens,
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

    #[test]
    fn a_family_card_totals_match_its_days_and_projects() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event("a", "claude-opus-4-6", now - 2 * DAY, 100),
                event("b", "claude-sonnet-4-5", now - DAY, 200),
                event("c", "gpt-5", now - DAY, 50),
            ])
            .unwrap();
        let card = family_card(&store, "claude", Range::All).unwrap().unwrap();
        assert_eq!(card.family, "Claude");
        assert_eq!(card.tokens, 320);
        assert_eq!(card.models.len(), 2);
        assert_eq!(card.days.iter().map(|d| d.tokens).sum::<i64>(), card.tokens);
        assert_eq!(card.projects.len(), 1);
        assert_eq!(
            card.projects[0].mostly.as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert!(card.handovers.is_empty());
    }

    #[test]
    fn unknown_family_names_do_not_make_cards() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        assert!(family_card(&store, "Not a family", Range::All)
            .unwrap()
            .is_none());
    }
    #[test]
    fn other_is_a_bucket_with_no_leadership_or_achievements() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event("a", "mystery-one", now - 2 * DAY, 100),
                event("b", "mystery-two", now - DAY, 200),
            ])
            .unwrap();
        let card = family_card(&store, "other", Range::All).unwrap().unwrap();
        assert!(card.is_other);
        assert!(card.handovers.is_empty());
        assert!(card.achievements.is_empty());
        assert_eq!(card.models.len(), 2);
    }
}
