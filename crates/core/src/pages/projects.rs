//! Projects: every project with usage in the range, the days they shared,
//! and how each is coloured, tagged and named. Sorting, the stack filter,
//! search and hover are the view's: none of them asks for a new snapshot.

use std::collections::{HashMap, HashSet};

use crate::aggregate::{self, DbResult};
use crate::pages::overview::Range;
use crate::pages::{Column, ProjectPaint, fold_quiet, project_names, project_palette};
use crate::rollup::{add_cost, format_day, RollupCache};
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
    let cache = RollupCache::get(store)?;
    let days_back = range.days();

    // All-time first_seen per project.
    let mut first_seen: Vec<Option<i64>> = vec![None; cache.projects.len()];
    cache.window(store, None)?.for_each_visible(|r| {
        let f = &mut first_seen[r.project as usize];
        *f = Some(f.map_or(r.min_ts, |v| v.min(r.min_ts)));
    });

    #[derive(Default)]
    struct ProjAgg {
        tokens: i64,
        calls: i64,
        sessions: HashSet<u32>,
        cost: Option<f64>,
        last_ts: Option<i64>,
        models: HashMap<u16, i64>,
    }
    let mut acc: Vec<ProjAgg> = (0..cache.projects.len()).map(|_| ProjAgg::default()).collect();
    let mut day_proj: HashMap<(i32, u16), i64> = HashMap::new();
    let mut min_day: Option<i32> = None;

    let since = aggregate::cutoff(days_back);
    cache.window(store, Some(since))?.for_each_visible(|r| {
        let tok = r.tokens();
        let p = &mut acc[r.project as usize];
        p.tokens += tok;
        p.calls += r.n as i64;
        if r.session_ref != 0 {
            p.sessions.insert(r.session_ref);
        }
        add_cost(&mut p.cost, r);
        p.last_ts = Some(p.last_ts.map_or(r.max_ts, |v| v.max(r.max_ts)));
        *p.models.entry(r.model).or_insert(0) += tok;

        *day_proj.entry((r.day, r.project)).or_insert(0) += tok;
    });

    let mut proj_order: Vec<usize> = (0..cache.projects.len()).filter(|&i| acc[i].calls > 0).collect();
    proj_order.sort_by_key(|&i| std::cmp::Reverse(acc[i].tokens));

    let ranked: Vec<String> = proj_order.iter().map(|&i| cache.projects[i].clone()).collect();
    let (paints, pins) = project_palette(store, &ranked)?;
    let stacks: HashMap<String, Vec<String>> =
        store.get_project_stacks()?.into_iter().map(|p| (p.project, p.stack)).collect();
    let names = project_names(&ranked);

    let mut row_of = vec![u32::MAX; cache.projects.len()];
    for (row_idx, &pid) in proj_order.iter().enumerate() {
        row_of[pid] = row_idx as u32;
    }

    let mut by_day: HashMap<i32, Vec<(u32, i64)>> = HashMap::new();
    for ((day, pid), tok) in day_proj {
        if tok > 0 {
            let row = row_of[pid as usize];
            if row != u32::MAX {
                min_day = Some(min_day.map_or(day, |m| m.min(day)));
                by_day.entry(day).or_default().push((row, tok));
            }
        }
    }
    let today_day = aggregate::now_ms().div_euclid(86_400_000) as i32;
    let first_day = match range {
        Range::All => min_day.unwrap_or(today_day),
        _ => since.div_euclid(86_400_000) as i32,
    };
    let last_day = first_day.max(today_day);
    let mut days = Vec::with_capacity((last_day - first_day + 1) as usize);
    for day in first_day..=last_day {
        let mut parts = by_day.remove(&day).unwrap_or_default();
        parts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let total = parts.iter().map(|p| p.1).sum();
        days.push(ProjectDay { date: format_day(day), total, parts });
    }

    let rows = proj_order
        .into_iter()
        .zip(names)
        .map(|(pid, name)| {
            let p = std::mem::take(&mut acc[pid]);
            let mut models: Vec<(String, i64)> = p
                .models
                .into_iter()
                .filter(|&(_, tok)| tok > 0)
                .map(|(mid, tok)| (cache.models[mid as usize].clone(), tok))
                .collect();
            models.sort_by_key(|m| std::cmp::Reverse(m.1));
            let project = cache.projects[pid].clone();
            ProjectRow {
                name,
                tokens: p.tokens,
                calls: p.calls,
                sessions: p.sessions.len() as i64,
                cost_usd: p.cost,
                first_seen: first_seen[pid],
                last_ts: p.last_ts,
                paint: paints.get(&project).cloned().unwrap_or_default(),
                stack: stacks.get(&project).cloned().unwrap_or_default(),
                models,
                project,
            }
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
