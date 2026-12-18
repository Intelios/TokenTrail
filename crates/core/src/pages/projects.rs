//! Projects: every project with usage in the range, the days they shared,
//! and how each is coloured, tagged and named. Sorting, the stack filter,
//! search and hover are the view's: none of them asks for a new snapshot.

use std::collections::HashMap;

use crate::aggregate::{self, DbResult};
use crate::pages::overview::Range;
use crate::pages::{Column, ProjectPaint, day_run, fold_quiet, project_names, project_palette};
use crate::store::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsPage {
    pub range: Range,
    /// Every project with usage in the range, most tokens first. 'unknown'
    /// is one of them when calls had no folder.
    pub rows: Vec<ProjectRow>,
    /// One per UTC day, a gap-free run up to today: the range's days, or for
    /// all time from the first active one.
    pub days: Vec<ProjectDay>,
    /// Every pinned colour in use, lowercase: the view keeps auto colours
    /// clear of them.
    pub pins: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRow {
    /// The canonical folder ('unknown' for none): what opens its card.
    pub project: String,
    /// The folder's last part, or `parent/name` where two share one.
    pub name: String,
    pub tokens: i64,
    pub calls: i64,
    pub sessions: i64,
    /// API-equivalent estimate; `None` when nothing in the range is priced.
    pub cost_usd: Option<f64>,
    /// First call ever, whatever the range (epoch ms).
    pub first_seen: Option<i64>,
    /// Last call (epoch ms).
    pub last_ts: Option<i64>,
    pub paint: ProjectPaint,
    /// The user's stack tags, in their order.
    pub stack: Vec<String>,
    /// Display models in the range with their tokens, most first.
    pub models: Vec<(String, i64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectDay {
    /// `YYYY-MM-DD`, UTC.
    pub date: String,
    pub total: i64,
    /// `(row, tokens)` for each project that day, most first.
    pub parts: Vec<(u32, i64)>,
}

impl ProjectsPage {
    /// The chart's columns over the rows `shown` lets through (the stack
    /// filter): days from the first active one to the last, idle runs folded.
    pub fn columns_for(&self, shown: &dyn Fn(usize) -> bool) -> Vec<Column> {
        fold_quiet(&self.days.iter().map(|d| d.parts.iter().any(|&(r, v)| v > 0 && shown(r as usize))).collect::<Vec<_>>())
    }

    /// The columns with every project shown.
    pub fn columns(&self) -> Vec<Column> {
        self.columns_for(&|_| true)
    }
}

pub fn projects_page(store: &Store, range: Range) -> DbResult<ProjectsPage> {
    let days_back = range.days();
    let totals = aggregate::by_project(store, days_back)?;
    let ranked: Vec<String> = totals.iter().map(|p| p.project.clone()).collect();
    let (paints, pins) = project_palette(store, &ranked)?;
    let first_seen = aggregate::project_first_seen(store)?;
    let stacks: HashMap<String, Vec<String>> =
        store.get_project_stacks()?.into_iter().map(|p| (p.project, p.stack)).collect();
    let mut models: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for (project, model, tokens) in aggregate::project_models(store, days_back)? {
        models.entry(project).or_default().push((model, tokens));
    }
    let names = project_names(&ranked);
    let index: HashMap<&str, u32> = ranked.iter().enumerate().map(|(i, p)| (p.as_str(), i as u32)).collect();

    let mut by_day: HashMap<String, Vec<(u32, i64)>> = HashMap::new();
    for d in aggregate::project_days(store, days_back)? {
        if let Some(&row) = index.get(d.project.as_str()) {
            by_day.entry(d.date).or_default().push((row, d.tokens));
        }
    }
    let days = day_run(range, by_day.keys().min().map(String::as_str))
        .into_iter()
        .map(|date| {
            let mut parts = by_day.remove(&date).unwrap_or_default();
            parts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            ProjectDay { total: parts.iter().map(|p| p.1).sum(), parts, date }
        })
        .collect();

    let rows = totals
        .into_iter()
        .zip(names)
        .map(|(p, name)| ProjectRow {
            name,
            tokens: p.tokens,
            calls: p.events,
            sessions: p.sessions,
            cost_usd: p.cost_usd,
            first_seen: first_seen.get(&p.project).copied(),
            last_ts: p.last_ts,
            paint: paints.get(&p.project).cloned().unwrap_or_default(),
            stack: stacks.get(&p.project).cloned().unwrap_or_default(),
            models: models.remove(&p.project).unwrap_or_default(),
            project: p.project,
        })
        .collect();
    Ok(ProjectsPage { range, rows, days, pins })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    const DAY: i64 = 86_400_000;

    fn event(id: &str, model: &str, project: Option<&str>, ts: i64, input: i64) -> UsageEvent {
        UsageEvent {
            source: Source::ClaudeCode,
            source_event_id: id.into(),
            ts,
            session_id: Some(format!("s-{}", &id[..1])),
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
                event("a1", "claude-opus-4-6", Some("/w/web/app"), now - 40 * DAY, 500),
                event("a2", "gpt-5", Some("/w/web/app"), now - 2 * DAY, 300),
                event("a3", "claude-opus-4-6", Some("/w/web/app"), now - 2 * DAY, 100),
                event("b1", "gpt-5", Some("/w/api/app"), now - DAY, 1000),
                event("c1", "gpt-5", Some("/w/tool"), now - 9 * DAY, 50),
                event("d1", "gpt-5", None, now - DAY, 70),
            ])
            .unwrap();
        store.set_project_color("/w/tool", "#FF1F6F").unwrap();
        store.set_project_stack("/w/web/app", &["rust".into(), "tauri".into()]).unwrap();
        store
    }

    #[test]
    fn rows_days_and_models_add_up() {
        let store = store();
        let page = projects_page(&store, Range::All).unwrap();
        let names: Vec<&str> = page.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["api/app", "web/app", "unknown", "tool"]);
        let total: i64 = page.rows.iter().map(|r| r.tokens).sum();
        assert_eq!(total, 2020);
        // A day's parts sum to its total, and the days to the rows.
        assert!(page.days.iter().all(|d| d.total == d.parts.iter().map(|p| p.1).sum::<i64>()));
        assert_eq!(page.days.iter().map(|d| d.total).sum::<i64>(), total);
        for (i, r) in page.rows.iter().enumerate() {
            let in_days: i64 = page.days.iter().flat_map(|d| &d.parts).filter(|p| p.0 as usize == i).map(|p| p.1).sum();
            assert_eq!(in_days, r.tokens, "{}", r.name);
            assert_eq!(r.models.iter().map(|m| m.1).sum::<i64>(), r.tokens, "{}", r.name);
        }
        let web = &page.rows[1];
        assert_eq!(web.models, vec![("claude-opus-4-6".to_string(), 600), ("gpt-5".to_string(), 300)]);
        assert_eq!(web.stack, ["rust", "tauri"]);
        // Pins colour their own project; the rest take auto slots by rank,
        // and 'unknown' takes none.
        assert_eq!(page.pins, ["#ff1f6f"]);
        assert_eq!(page.rows[3].paint, ProjectPaint { pin: Some("#ff1f6f".into()), slot: None });
        assert_eq!(page.rows[0].paint.slot, Some(0));
        assert_eq!(page.rows[1].paint.slot, Some(1));
        assert_eq!(page.rows[2].paint, ProjectPaint::default());
        // The run starts at the first active day; the 30-day gap folds.
        assert_eq!(page.days.len(), 41);
        assert!(matches!(page.columns()[1], Column::Quiet { .. }));
    }

    #[test]
    fn a_short_range_keeps_first_seen_all_time() {
        let store = store();
        let page = projects_page(&store, Range::D7).unwrap();
        let web = page.rows.iter().find(|r| r.name == "web/app").unwrap();
        assert_eq!(web.tokens, 400);
        let all = projects_page(&store, Range::All).unwrap();
        assert_eq!(web.first_seen, all.rows.iter().find(|r| r.name == "web/app").unwrap().first_seen);
        assert!(web.first_seen < web.last_ts);
        // The tool's only day falls outside the week.
        assert!(page.rows.iter().all(|r| r.name != "tool"));
        assert!((8..=9).contains(&page.days.len()));
        // A filter that shows no project leaves no columns.
        assert!(page.columns_for(&|_| false).is_empty());
    }
}
