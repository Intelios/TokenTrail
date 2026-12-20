//! One project's card: its range's numbers and record, a gap-free run of
//! days with each day's models, its models, harnesses and sessions, and the
//! folder's own facts (where it is, what else it counts, its stack).

use std::collections::HashMap;

use crate::aggregate::{self, DbResult};
use crate::families;
use crate::pages::overview::Range;
use crate::pages::{CardDay, Column, ProjectPaint, card_columns, card_days, peak_day, project_names, project_palette};
use crate::project_id::trim_end;
use crate::store::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectCard {
    /// The canonical folder ('unknown' for calls with none).
    pub project: String,
    /// As the list names it.
    pub name: String,
    pub range: Range,
    pub tokens: i64,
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
    /// One per UTC day: the range's days up to today, or for all time from
    /// the project's first day in it. Gaps are zero.
    pub days: Vec<CardDay>,
    /// Beside `days`: each day's display models and their tokens, most first.
    pub day_models: Vec<Vec<(String, i64)>>,
    /// Index into `days` of the day with the most tokens.
    pub peak: Option<usize>,
    /// Most tokens first.
    pub models: Vec<CardModel>,
    /// Most tokens first.
    pub harnesses: Vec<CardHarness>,
    /// Most recent first.
    pub session_list: Vec<CardSession>,
    /// Whether the folder is on disk now (it can be revealed).
    pub exists: bool,
    /// Other folders whose calls count here, sorted.
    pub also: Vec<String>,
    pub paint: ProjectPaint,
    /// Every pinned colour in use, as `ProjectsPage::pins`.
    pub pins: Vec<String>,
    pub stack: Vec<String>,
    /// Every tag in use on any project, most used first: suggestions.
    pub known_tags: Vec<(String, usize)>,
}

impl ProjectCard {
    /// The daily chart's columns (`pages::card_columns`).
    pub fn columns(&self) -> Vec<Column> {
        card_columns(&self.days)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardModel {
    pub model: String,
    pub family: &'static str,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardHarness {
    pub source: String,
    pub tokens: i64,
    pub calls: i64,
    pub sessions: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardSession {
    pub id: String,
    pub source: String,
    /// Display models, sorted.
    pub models: Vec<String>,
    pub calls: i64,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub first_ts: i64,
    pub last_ts: i64,
}

/// `None` when the project has no visible usage at all. `project` may be any
/// folder that counts under it: the card answers for its project.
pub fn project_card(store: &Store, project: &str, range: Range) -> DbResult<Option<ProjectCard>> {
    let Some(d) = aggregate::project_detail(store, project, range.days())? else {
        return Ok(None);
    };
    let project = d.project.clone();
    let (first_ts, last_ts) = aggregate::project_span(store, &project)?;

    // The list's ranking colours and names it, so both agree.
    let mut ranked: Vec<String> =
        aggregate::project_tokens(store, range.days())?.into_iter().map(|(p, _)| p).collect();
    if !ranked.contains(&project) {
        ranked.push(project.clone());
    }
    let (paints, pins) = project_palette(store, &ranked)?;
    let names = project_names(&ranked);
    let name = ranked.iter().position(|p| *p == project).map(|i| names[i].clone()).unwrap_or_else(|| project.clone());

    let mut known: HashMap<String, (i64, i64, Option<f64>)> = HashMap::new();
    let mut by_day: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for m in aggregate::project_daily_models(store, &project, range.days())? {
        let day = known.entry(m.date.clone()).or_insert((0, 0, None));
        day.0 += m.tokens;
        day.1 += m.calls;
        if let Some(c) = m.cost_usd {
            day.2 = Some(day.2.unwrap_or(0.0) + c);
        }
        if m.tokens > 0 {
            by_day.entry(m.date).or_default().push((m.model, m.tokens));
        }
    }
    let days = card_days(range, &known);
    let day_models = days.iter().map(|x| by_day.remove(&x.date).unwrap_or_default()).collect();
    let peak = peak_day(&days);

    let stacks = store.get_project_stacks()?;
    let mut tags: HashMap<String, usize> = HashMap::new();
    for t in stacks.iter().flat_map(|p| &p.stack) {
        *tags.entry(t.clone()).or_default() += 1;
    }
    let mut known_tags: Vec<(String, usize)> = tags.into_iter().collect();
    known_tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let stack = stacks.into_iter().find(|p| p.project == project).map(|p| p.stack).unwrap_or_default();
    let mut also: Vec<String> = if project == "unknown" {
        Vec::new()
    } else {
        store
            .get_project_aliases()?
            .into_iter()
            .filter(|a| a.canonical == project && a.alias != project && trim_end(&a.alias) != trim_end(&project))
            .map(|a| a.alias)
            .collect()
    };
    also.sort();
    also.dedup();

    Ok(Some(ProjectCard {
        name,
        range,
        tokens: d.tokens,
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
        day_models,
        peak,
        models: d
            .by_model
            .into_iter()
            .map(|m| CardModel {
                family: families::family_for(&m.model),
                model: m.model,
                tokens: m.tokens,
                calls: m.events,
                cost_usd: m.cost_usd,
                first_ts: m.first_ts,
                last_ts: m.last_ts,
            })
            .collect(),
        harnesses: d
            .by_source
            .into_iter()
            .map(|s| CardHarness { source: s.source, tokens: s.tokens, calls: s.events, sessions: s.sessions, cost_usd: s.cost_usd })
            .collect(),
        session_list: d
            .sessions_list
            .into_iter()
            .map(|s| CardSession {
                id: s.session_id,
                source: s.source,
                models: s.models,
                calls: s.events,
                tokens: s.tokens,
                cost_usd: s.cost_usd,
                first_ts: s.first_ts,
                last_ts: s.last_ts,
            })
            .collect(),
        exists: project != "unknown" && std::path::Path::new(&project).is_dir(),
        also,
        paint: paints.get(&project).cloned().unwrap_or_default(),
        pins,
        stack,
        known_tags,
        project,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    const DAY: i64 = 86_400_000;

    fn event(id: &str, model: &str, project: Option<&str>, ts: i64, input: i64) -> UsageEvent {
        UsageEvent {
            source: if id.starts_with('x') { Source::Codex } else { Source::ClaudeCode },
            source_event_id: id.into(),
            ts,
            session_id: Some(format!("s-{}", &id[..2])),
            project: project.map(String::from),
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
                event("a1", "claude-opus-4-6", Some("/w/app"), now - 30 * DAY, 500),
                event("a2", "gpt-5", Some("/w/app"), now - 2 * DAY, 300),
                event("a3", "claude-opus-4-6", Some("/w/app/sub"), now - 2 * DAY, 100),
                event("x1", "gpt-5", Some("/w/app"), now - DAY, 1000),
                event("b1", "gpt-5", Some("/w/other"), now - DAY, 50),
                event("c1", "gpt-5", None, now - DAY, 70),
                event("d1", "gpt-5", Some("/tmp/scratch"), now - DAY, 30),
            ])
            .unwrap();
        store.merge_projects(&["/w/app".into(), "/w/app/sub".into()], "/w/app").unwrap();
        store.add_project_ignore("/tmp/scratch").unwrap();
        store.set_project_stack("/w/app", &["rust".into()]).unwrap();
        store.set_project_stack("/w/other", &["rust".into(), "go".into()]).unwrap();
        store.set_project_color("/w/other", "#00c2c2").unwrap();
        store
    }

    #[test]
    fn a_card_adds_up_day_by_day_and_model_by_model() {
        let store = store();
        let card = project_card(&store, "/w/app", Range::All).unwrap().unwrap();
        assert_eq!((card.tokens, card.calls), (1900, 4));
        assert_eq!(card.days.iter().map(|d| d.tokens).sum::<i64>(), card.tokens);
        assert_eq!(card.days.iter().map(|d| d.calls).sum::<i64>(), card.calls);
        for (day, models) in card.days.iter().zip(&card.day_models) {
            assert_eq!(models.iter().map(|m| m.1).sum::<i64>(), day.tokens, "{}", day.date);
        }
        let two_ago = card.day_models.iter().find(|m| m.len() == 2).unwrap();
        assert_eq!(two_ago, &vec![("gpt-5".to_string(), 300), ("claude-opus-4-6".to_string(), 100)]);
        assert_eq!(card.days[card.peak.unwrap()].tokens, 1000);
        assert!(matches!(card.columns()[1], Column::Quiet { .. }));
        assert_eq!(card.models.iter().map(|m| m.tokens).sum::<i64>(), card.tokens);
        assert_eq!(card.harnesses.len(), 2);
        assert_eq!(card.harnesses[0].source, "codex");
        assert_eq!(card.session_list.len(), 4);
        assert_eq!(card.sessions, 4);
        assert_eq!(card.also, ["/w/app/sub"]);
        assert_eq!(card.stack, ["rust"]);
        assert_eq!(card.known_tags, [("rust".to_string(), 2), ("go".to_string(), 1)]);
        assert_eq!(card.paint, ProjectPaint { pin: None, slot: Some(0) });
        assert_eq!(card.pins, ["#00c2c2"]);
        assert!(!card.exists);
        // A folded folder opens its project's card.
        assert_eq!(project_card(&store, "/w/app/sub", Range::All).unwrap().unwrap().project, "/w/app");
    }

    #[test]
    fn a_short_range_keeps_the_all_time_span() {
        let store = store();
        let card = project_card(&store, "/w/app", Range::D7).unwrap().unwrap();
        assert_eq!(card.tokens, 1400);
        let all = project_card(&store, "/w/app", Range::All).unwrap().unwrap();
        assert_eq!((card.first_ts, card.last_ts), (all.first_ts, all.last_ts));
        assert!((8..=9).contains(&card.days.len()));
    }

    #[test]
    fn unknown_counts_no_folder_and_ignored_folders_as_the_list_does() {
        let store = store();
        let card = project_card(&store, "unknown", Range::All).unwrap().unwrap();
        assert_eq!((card.tokens, card.calls), (100, 2));
        assert!(card.also.is_empty() && !card.exists && card.paint == ProjectPaint::default());
        let list = crate::pages::projects::projects_page(&store, Range::All).unwrap();
        assert_eq!(list.rows.iter().find(|r| r.project == "unknown").unwrap().tokens, card.tokens);
        assert!(project_card(&store, "/nope", Range::All).unwrap().is_none());
    }
}
