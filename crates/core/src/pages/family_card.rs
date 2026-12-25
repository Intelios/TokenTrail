//! One family's card: its range numbers, record, daily history, model line,
//! handovers, harnesses, projects and achievements.

use std::collections::{HashMap, HashSet};

use crate::aggregate::{self, Achievement, DbResult};
use crate::families;
use crate::pages::family::{
    family_series, in_range, leadership, page_dates, range_start, FamilyDay, FamilyHarness,
    FamilyModel, FamilyModelStart, Handover, History, ModelSpan,
};
use crate::pages::overview::Range;
use crate::pages::{fold_quiet_between, range_palette, Column, ProjectPaint};
use crate::rollup::parse_day;
use crate::store::{Store, StoredHandover};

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
    /// Effective handovers in the selected range (what the chart draws).
    pub handovers: Vec<Handover>,
    /// Automatic leadership handovers, all time, for the editor.
    pub auto_handovers: Vec<Handover>,
    /// The user's manual handovers, all time; empty when automatic.
    pub manual_handovers: Vec<Handover>,
    /// Whether the manual list replaces the automatic one.
    pub handovers_manual: bool,
    /// Every all-time model in the family with its first recorded day.
    pub model_starts: Vec<FamilyModelStart>,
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
        self.columns_for(&self.handovers)
    }

    /// Columns for a particular handover list. A manual date outside the
    /// usage span extends the folded window so its marker has somewhere to
    /// stand; dates inside quiet runs keep the normal folded column.
    pub fn columns_for(&self, handovers: &[Handover]) -> Vec<Column> {
        let active: Vec<bool> = self
            .days
            .iter()
            .map(|d| d.tokens > 0 || d.calls > 0)
            .collect();
        let (Some(mut first), Some(mut last)) = (
            active.iter().position(|&a| a),
            active.iter().rposition(|&a| a),
        ) else {
            return Vec::new();
        };
        for h in handovers {
            if let Some(i) = self.days.iter().position(|d| d.date == h.date) {
                first = first.min(i);
                last = last.max(i);
            }
        }
        fold_quiet_between(&active, first, last)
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

/// Stored manual rows resolved through the user's naming decisions at each
/// marker's date, so a rename or merge cannot orphan one. Two rows that
/// resolve to the same model keep the earliest date.
fn resolve_manual(store: &Store, family: &str, rows: &[StoredHandover]) -> DbResult<Vec<Handover>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let names = store.model_names()?;
    let mut by_model: HashMap<String, String> = HashMap::new();
    for row in rows {
        let Some(day) = parse_day(&row.date) else {
            continue;
        };
        // Noon UTC keeps the date clear of a local-day split boundary.
        let ts = day as i64 * 86_400_000 + 43_200_000;
        let model = names.shown_as(&row.model, ts).to_string();
        if families::family_for(&model) != family {
            continue;
        }
        by_model
            .entry(model)
            .and_modify(|date| {
                if row.date.as_str() < date.as_str() {
                    *date = row.date.clone();
                }
            })
            .or_insert_with(|| row.date.clone());
    }
    let mut out: Vec<Handover> = by_model
        .into_iter()
        .map(|(model, date)| Handover { date, model })
        .collect();
    out.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.model.cmp(&b.model)));
    Ok(out)
}

pub fn family_card(store: &Store, family: &str, range: Range) -> DbResult<Option<FamilyCard>> {
    let Some(canonical) = families::canonical_family_name(family) else {
        return Ok(None);
    };
    let Some(detail) = aggregate::family_detail(store, canonical, range.days())? else {
        return Ok(None);
    };
    let family = detail.family.clone();
    let is_other = family == "Other";
    let today = crate::pages::utc_date(aggregate::now_ms());
    let history = History::load(store)?;
    let source_measures = aggregate::model_source_measures(store, range.days())?;
    let order = history.colour_order();
    let color_rank = order.iter().position(|f| f == &family).unwrap_or(0);
    let auto_handovers = if is_other {
        Vec::new()
    } else {
        leadership(&history, &family, &today)
    };
    let stored = if is_other {
        Default::default()
    } else {
        store.family_handovers(&family)?
    };
    let handovers_manual = !is_other && stored.custom;
    let manual_handovers = if is_other {
        Vec::new()
    } else {
        resolve_manual(store, &family, &stored.rows)?
    };
    let effective: &[Handover] = if handovers_manual {
        &manual_handovers
    } else {
        &auto_handovers
    };
    let first_date = history.first_date(&family);
    let first_effective = effective.iter().map(|h| h.date.as_str()).min();
    let chart_first = match (first_date.as_deref(), first_effective) {
        (Some(a), Some(b)) => Some(a.min(b).to_string()),
        (Some(a), None) => Some(a.to_string()),
        (None, Some(b)) => Some(b.to_string()),
        (None, None) => None,
    };
    let dates = page_dates(range, chart_first.as_deref());
    let first_in_range = match range {
        Range::All => chart_first.clone(),
        _ => range_start(range),
    };
    let handovers: Vec<Handover> = if is_other {
        Vec::new()
    } else {
        effective
            .iter()
            .filter(|h| h.date <= today && in_range(&h.date, first_in_range.as_deref()))
            .cloned()
            .collect()
    };
    let model_starts = if is_other {
        Vec::new()
    } else {
        history.model_starts(&family)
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

    let achievements = if is_other {
        Vec::new()
    } else {
        aggregate::family_achievements(store, &family)?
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
        auto_handovers,
        manual_handovers,
        handovers_manual,
        model_starts,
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
    use crate::names::NameChange;
    use crate::store::StoredHandover;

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

    fn date(ms: i64) -> String {
        crate::pages::utc_date(ms)
    }

    #[test]
    fn manual_handovers_replace_automatic_and_filter_by_range() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event("a", "claude-a", now - 40 * DAY, 100),
                event("b", "claude-b", now - 2 * DAY, 200),
                event("c", "claude-b", now - DAY, 200),
            ])
            .unwrap();
        let release = date(now - 50 * DAY);
        store
            .set_family_handovers(
                "Claude",
                true,
                &[
                    StoredHandover {
                        model: "claude-a".into(),
                        date: release.clone(),
                    },
                    StoredHandover {
                        model: "claude-b".into(),
                        date: date(now - 2 * DAY),
                    },
                ],
            )
            .unwrap();

        let all = family_card(&store, "claude", Range::All).unwrap().unwrap();
        assert!(all.handovers_manual);
        assert_eq!(all.handovers, all.manual_handovers);
        assert_eq!(all.days.first().unwrap().date, release);
        assert!(matches!(
            all.columns().first(),
            Some(Column::Quiet { first: 0, .. })
        ));
        assert_eq!(
            all.model_starts
                .iter()
                .find(|m| m.model == "claude-a")
                .and_then(|m| m.first_date.as_deref()),
            Some(date(now - 40 * DAY).as_str())
        );

        let week = family_card(&store, "claude", Range::D7).unwrap().unwrap();
        assert_eq!(week.handovers.len(), 1);
        assert_eq!(week.handovers[0].model, "claude-b");
    }

    #[test]
    fn an_empty_manual_list_still_replaces_automatic_handovers() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        let mut events = Vec::new();
        for d in 1..=20 {
            events.push(event(
                &format!("a{d}"),
                "claude-a",
                now - (60 - d) * DAY,
                100,
            ));
        }
        for d in 21..=50 {
            events.push(event(
                &format!("b{d}"),
                "claude-b",
                now - (60 - d) * DAY,
                500,
            ));
        }
        store.insert_events(&events).unwrap();
        let auto = family_card(&store, "claude", Range::All).unwrap().unwrap();
        assert!(!auto.handovers_manual);
        assert!(!auto.auto_handovers.is_empty());

        store.set_family_handovers("Claude", true, &[]).unwrap();
        let manual = family_card(&store, "claude", Range::All).unwrap().unwrap();
        assert!(manual.handovers_manual);
        assert!(manual.handovers.is_empty());
        assert_eq!(manual.auto_handovers, auto.auto_handovers);
    }

    #[test]
    fn manual_handovers_follow_model_renames() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        store
            .insert_events(&[
                event("a", "claude-a", now - 2 * DAY, 100),
                event("b", "claude-a", now - DAY, 100),
            ])
            .unwrap();
        store
            .set_family_handovers(
                "Claude",
                true,
                &[StoredHandover {
                    model: "claude-a".into(),
                    date: date(now - 2 * DAY),
                }],
            )
            .unwrap();
        store
            .change_names(&NameChange::Merge {
                names: vec!["claude-a".into()],
                into: "claude-b".into(),
            })
            .unwrap();
        let card = family_card(&store, "claude", Range::All).unwrap().unwrap();
        assert_eq!(card.manual_handovers[0].model, "claude-b");
        assert_eq!(card.handovers[0].model, "claude-b");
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
