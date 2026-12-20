//! The WackCode page: the WackCode ledger measured by purpose, mode, model,
//! provider, project and chat. One snapshot holds a range's figures and chat
//! rows; a chat's complete call timeline is loaded separately when it opens.

use std::collections::HashMap;

use rusqlite::OptionalExtension;

use crate::aggregate::{self, DbResult, TOKENS};
use crate::pages::overview::Range;
use crate::pages::{
    fold_quiet, project_names, project_palette, Column, ProjectPaint,
};
use crate::rollup::{format_day, ts_to_day, RollupCache};
use crate::store::Store;
use crate::wackcode::PURPOSE_KEY_DIRECT;

/// The order known purposes hold in the chart stack, legend and breakdowns.
/// Unknown additive purposes follow, largest first.
pub const PURPOSE_ORDER: [&str; 9] = [
    "code",
    "chat",
    "subagent",
    "compaction",
    "title",
    "branch_summary",
    "goal_verification",
    "commit_message",
    "step_summary",
];

const HOUSEKEEPING: [&str; 6] = [
    "compaction",
    "title",
    "branch_summary",
    "goal_verification",
    "commit_message",
    "step_summary",
];

/// Shared direct-event reads (the `usage_event` view joins ten dictionaries
/// per row; WackCode and WackChatter need only the model and its aliases).
const EVENT: &str = super::EVENT_ROW;
const MODEL_ALIAS: &str = super::EVENT_MODEL_ALIAS;
const HIDDEN: &str = super::EVENT_NOT_HIDDEN;

#[derive(Debug, Clone, PartialEq)]
pub struct WackCodeShare {
    pub name: String,
    pub tokens: i64,
    pub calls: i64,
}

/// One UTC day in the range, its purpose totals aligned with
/// [`WackCodePage::purposes`].
#[derive(Debug, Clone, PartialEq)]
pub struct WackCodeDay {
    pub date: String,
    pub tokens: i64,
    pub calls: i64,
    pub by_purpose: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackCodeProject {
    pub project: String,
    pub label: String,
    pub tokens: i64,
    pub calls: i64,
    pub paint: ProjectPaint,
}

/// One chat's visible calls inside the range. Its project and mode come from
/// the latest visible call; `models` covers work purposes only, most tokens
/// first, while the expanded timeline keeps housekeeping too.
#[derive(Debug, Clone, PartialEq)]
pub struct WackCodeChat {
    pub session_id: String,
    pub project: String,
    pub project_label: String,
    pub project_paint: ProjectPaint,
    pub models: Vec<String>,
    pub calls: i64,
    pub subagents: i64,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
    pub completed: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub first_ts: i64,
    pub last_ts: i64,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackCodeCall {
    pub ts: i64,
    pub purpose: String,
    pub subagent_id: Option<String>,
    pub model: String,
    pub outcome: String,
    pub tokens: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackCodePage {
    pub range: Range,
    /// Whether WackCode has any visible history at all, so an empty range and
    /// a source that has never recorded read differently.
    pub has_history: bool,
    pub total_tokens: i64,
    /// `None` when no visible call in the range was priced.
    pub cost_usd: Option<f64>,
    pub calls: i64,
    pub chats: i64,
    pub active_days: i64,
    pub completed: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub subagent_tokens: i64,
    pub subagent_calls: i64,
    /// Known purposes in chart order, then unknown purposes by tokens.
    pub purposes: Vec<WackCodeShare>,
    /// Every UTC day the range covers, gaps zero; empty with no calls.
    pub days: Vec<WackCodeDay>,
    /// Every model used, most tokens first.
    pub models: Vec<WackCodeShare>,
    pub modes: Vec<WackCodeShare>,
    pub providers: Vec<WackCodeShare>,
    /// Every project, most tokens first, with its range-wide paint.
    pub projects: Vec<WackCodeProject>,
    /// Pinned colours in the range, so auto slots keep clear of them.
    pub project_pins: Vec<String>,
    /// Every chat in the range, newest activity first.
    pub chat_rows: Vec<WackCodeChat>,
}

impl WackCodePage {
    /// The chart's columns: first active day to last, quiet runs folded.
    pub fn columns(&self) -> Vec<Column> {
        fold_quiet(&self.days.iter().map(|d| d.calls > 0 || d.tokens > 0).collect::<Vec<_>>())
    }
}

fn empty_page(range: Range, has_history: bool) -> WackCodePage {
    WackCodePage {
        range,
        has_history,
        total_tokens: 0,
        cost_usd: None,
        calls: 0,
        chats: 0,
        active_days: 0,
        completed: 0,
        failed: 0,
        cancelled: 0,
        subagent_tokens: 0,
        subagent_calls: 0,
        purposes: Vec::new(),
        days: Vec::new(),
        models: Vec::new(),
        modes: Vec::new(),
        providers: Vec::new(),
        projects: Vec::new(),
        project_pins: Vec::new(),
        chat_rows: Vec::new(),
    }
}

fn source_id(conn: &rusqlite::Connection) -> DbResult<Option<i64>> {
    conn.prepare_cached("SELECT id FROM dict_source WHERE text = 'wackcode'")?
        .query_row([], |r| r.get(0))
        .optional()
}

fn purpose_rank(name: &str) -> usize {
    PURPOSE_ORDER.iter().position(|p| *p == name).unwrap_or(PURPOSE_ORDER.len())
}

fn sort_shares(rows: &mut [WackCodeShare]) {
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
}

/// Dense precomputed lookup tables for `dict_label`, so the per-event WackCode
/// scan resolves purpose, mode, outcome and provider by array index with zero
/// string comparisons or allocations.
struct LabelTables {
    /// Direct map for small `dict_label.id` (almost always < 256); 0 means none/empty.
    fast_idx: Vec<u16>,
    slow_idx: HashMap<i64, u16>,
    mode_names: Vec<String>,
    mode_for_label: Vec<u16>,
    purpose_names: Vec<String>,
    purpose_when_code: Vec<u16>,
    purpose_when_other: Vec<u16>,
    purpose_housekeeping: Vec<bool>,
    /// 0 = completed, 1 = failed, 2 = cancelled, 3 = other
    outcome_kind: Vec<u8>,
    provider_names: Vec<String>,
    provider_nonempty: Vec<Option<u16>>,
}

impl LabelTables {
    fn load(conn: &rusqlite::Connection) -> DbResult<Self> {
        let mut raw_labels: Vec<(i64, String)> = Vec::new();
        let mut max_id = 0i64;
        {
            let mut stmt = conn.prepare_cached("SELECT id, text FROM dict_label")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let text: String = r.get(1)?;
                if id > 0 && id <= 4096 {
                    max_id = max_id.max(id);
                }
                raw_labels.push((id, text));
            }
        }

        let mut texts = vec![String::new()]; // dense index 0 = empty / NULL
        let mut fast_idx = vec![0u16; (max_id as usize) + 1];
        let mut slow_idx = HashMap::new();
        for (id, text) in raw_labels {
            let dense = texts.len() as u16;
            texts.push(text);
            if id > 0 && (id as usize) < fast_idx.len() {
                fast_idx[id as usize] = dense;
            } else if id != 0 {
                slow_idx.insert(id, dense);
            }
        }

        let intern = |name: &str, list: &mut Vec<String>, map: &mut HashMap<String, u16>| -> u16 {
            if let Some(&id) = map.get(name) {
                id
            } else {
                let id = list.len() as u16;
                list.push(name.to_string());
                map.insert(name.to_string(), id);
                id
            }
        };

        let mut mode_names = Vec::new();
        let mut mode_map = HashMap::new();
        let code_mode = intern("code", &mut mode_names, &mut mode_map);
        let _chat_mode = intern("chat", &mut mode_names, &mut mode_map);

        let mut purpose_names = Vec::new();
        let mut purpose_map = HashMap::new();
        let code_purpose = intern("code", &mut purpose_names, &mut purpose_map);
        let chat_purpose = intern("chat", &mut purpose_names, &mut purpose_map);

        let mut provider_names = Vec::new();
        let mut provider_map = HashMap::new();
        let _unknown_prov = intern("unknown", &mut provider_names, &mut provider_map);

        let n = texts.len();
        let mut mode_for_label = Vec::with_capacity(n);
        let mut purpose_when_code = Vec::with_capacity(n);
        let mut purpose_when_other = Vec::with_capacity(n);
        let mut outcome_kind = Vec::with_capacity(n);
        let mut provider_nonempty = Vec::with_capacity(n);

        for text in &texts {
            let t = text.as_str();
            let mid = if t.is_empty() {
                code_mode
            } else {
                intern(t, &mut mode_names, &mut mode_map)
            };
            mode_for_label.push(mid);

            let (pc, po) = if t.is_empty() || t == "chat" {
                (code_purpose, chat_purpose)
            } else {
                let pid = intern(t, &mut purpose_names, &mut purpose_map);
                (pid, pid)
            };
            purpose_when_code.push(pc);
            purpose_when_other.push(po);

            let ok = match t {
                "" | "completed" => 0,
                "failed" => 1,
                "cancelled" => 2,
                _ => 3,
            };
            outcome_kind.push(ok);

            let pv = if t.is_empty() {
                None
            } else {
                Some(intern(t, &mut provider_names, &mut provider_map))
            };
            provider_nonempty.push(pv);
        }

        let purpose_housekeeping = purpose_names
            .iter()
            .map(|p| HOUSEKEEPING.contains(&p.as_str()))
            .collect();

        Ok(Self {
            fast_idx,
            slow_idx,
            mode_names,
            mode_for_label,
            purpose_names,
            purpose_when_code,
            purpose_when_other,
            purpose_housekeeping,
            outcome_kind,
            provider_names,
            provider_nonempty,
        })
    }

    #[inline]
    fn idx(&self, label_ref: i64) -> usize {
        if label_ref <= 0 {
            return 0;
        }
        let u = label_ref as usize;
        if u < self.fast_idx.len() {
            self.fast_idx[u] as usize
        } else {
            self.slow_idx.get(&label_ref).copied().unwrap_or(0) as usize
        }
    }
}

pub fn wackcode_page(store: &Store, range: Range) -> DbResult<WackCodePage> {
    let cache = RollupCache::get(store)?;
    let cut = aggregate::cutoff(range.days());
    let conn = store.read_conn();
    let Some(source) = source_id(&conn)? else {
        return Ok(empty_page(range, false));
    };

    let labels = LabelTables::load(&conn)?;
    let empty_session_ref: Option<i64> = conn
        .prepare_cached("SELECT id FROM dict_session WHERE text = ''")?
        .query_row([], |r| r.get(0))
        .optional()?;

    struct ChatAcc {
        session_ref: i64,
        project: u16,
        mode: u16,
        has_chat: bool,
        models: Vec<(u16, i64)>,
        calls: i64,
        subagents: Vec<i64>,
        tokens: i64,
        cost_usd: Option<f64>,
        completed: i64,
        failed: i64,
        cancelled: i64,
        first_ts: i64,
        last_ts: i64,
        last_event_id: Vec<u8>,
    }

    let n_purposes = labels.purpose_names.len();
    let mut total_tokens = 0i64;
    let mut cost_usd: Option<f64> = None;
    let mut calls = 0i64;
    let mut completed = 0i64;
    let mut failed = 0i64;
    let mut cancelled = 0i64;
    let mut subagent_tokens = 0i64;
    let mut subagent_calls = 0i64;
    let mut purpose_totals = vec![(0i64, 0i64); n_purposes];
    // Rows stream in `ORDER BY u.ts` (monotonically non-decreasing `day`), so
    // accumulate the current day in a tiny dense Vec and flush only on day change.
    let mut daily: HashMap<i32, Vec<(i64, i64)>> = HashMap::new();
    let mut cur_day = i32::MIN;
    let mut cur_day_purposes = vec![(0i64, 0i64); n_purposes];
    let mut min_day: Option<i32> = None;
    let mut model_totals = vec![(0i64, 0i64); cache.models.len()];
    let mut mode_totals = vec![(0i64, 0i64); labels.mode_names.len()];
    let mut provider_totals = vec![(0i64, 0i64); labels.provider_names.len()];
    let mut project_totals = vec![(0i64, 0i64); cache.projects.len()];
    let mut chat_vec: Vec<ChatAcc> = Vec::new();
    let mut chat_map: HashMap<i64, usize> = HashMap::new();
    let mut last_sess_ref = 0i64;
    let mut last_chat_idx = 0usize;

    {
        // Walks `idx_event_source_ts` `(source_ref, ts)` directly in `ts` order
        // with zero joins, zero temp B-tree sort and zero per-row `date()` calls.
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT u.ts, u.session_ref, u.project_ref, u.model_ref, u.provider_ref,
                    u.provider_name_ref, u.purpose_ref, u.mode_ref, u.outcome_ref,
                    u.subagent_ref, {TOKENS}, u.cost_usd, u.source_event_id
             FROM event u
             WHERE u.source_ref = ?1 AND u.ts >= ?2
             ORDER BY u.ts"
        ))?;
        let mut rows = stmt.query(rusqlite::params![source, cut])?;
        while let Some(row) = rows.next()? {
            let ts: i64 = row.get(0)?;
            let model_ref: i64 = row.get(3)?;
            let Some((model_id, hidden)) = cache.resolve_raw_model_ref(model_ref, ts) else {
                continue;
            };
            if hidden {
                continue;
            }
            let session_ref: i64 = row.get(1)?;
            let project_ref: i64 = row.get(2)?;
            let provider_ref: i64 = row.get(4)?;
            let provider_name_ref: i64 = row.get(5)?;
            let purpose_ref: i64 = row.get(6)?;
            let mode_ref: i64 = row.get(7)?;
            let outcome_ref: i64 = row.get(8)?;
            let subagent_ref: i64 = row.get(9)?;
            let tokens: i64 = row.get(10)?;
            let cost: Option<f64> = row.get(11)?;

            let mode_id = labels.mode_for_label[labels.idx(mode_ref)];
            let pur_l = labels.idx(purpose_ref);
            let purpose_id = if mode_id == 0 {
                labels.purpose_when_code[pur_l]
            } else {
                labels.purpose_when_other[pur_l]
            };
            let outcome = labels.outcome_kind[labels.idx(outcome_ref)];
            let provider_id = labels.provider_nonempty[labels.idx(provider_name_ref)]
                .or(labels.provider_nonempty[labels.idx(provider_ref)])
                .unwrap_or(0);
            let project_id = cache.project_id_for_raw_ref_nonempty(project_ref);
            let day = ts_to_day(ts);

            total_tokens += tokens;
            calls += 1;
            if let Some(c) = cost {
                cost_usd = Some(cost_usd.unwrap_or(0.0) + c);
            }
            let is_subagent = subagent_ref != 0 && Some(subagent_ref) != empty_session_ref;
            if is_subagent {
                subagent_calls += 1;
                subagent_tokens += tokens;
            }
            match outcome {
                0 => completed += 1,
                1 => failed += 1,
                2 => cancelled += 1,
                _ => {}
            }

            let pt = &mut purpose_totals[purpose_id as usize];
            pt.0 += 1;
            pt.1 += tokens;

            if day != cur_day {
                if cur_day != i32::MIN {
                    let prev = std::mem::replace(&mut cur_day_purposes, vec![(0, 0); n_purposes]);
                    daily
                        .entry(cur_day)
                        .and_modify(|e| {
                            for (a, b) in e.iter_mut().zip(&prev) {
                                a.0 += b.0;
                                a.1 += b.1;
                            }
                        })
                        .or_insert(prev);
                }
                cur_day = day;
                min_day = Some(min_day.map_or(day, |m| m.min(day)));
            }
            let dp = &mut cur_day_purposes[purpose_id as usize];
            dp.0 += 1;
            dp.1 += tokens;

            let mt = &mut model_totals[model_id as usize];
            mt.0 += 1;
            mt.1 += tokens;
            let md = &mut mode_totals[mode_id as usize];
            md.0 += 1;
            md.1 += tokens;
            let pv = &mut provider_totals[provider_id as usize];
            pv.0 += 1;
            pv.1 += tokens;
            let pj = &mut project_totals[project_id as usize];
            pj.0 += 1;
            pj.1 += tokens;

            if session_ref != 0 {
                let cidx = if session_ref == last_sess_ref {
                    last_chat_idx
                } else {
                    let idx = *chat_map.entry(session_ref).or_insert_with(|| {
                        let i = chat_vec.len();
                        chat_vec.push(ChatAcc {
                            session_ref,
                            project: project_id,
                            mode: mode_id,
                            has_chat: false,
                            models: Vec::new(),
                            calls: 0,
                            subagents: Vec::new(),
                            tokens: 0,
                            cost_usd: None,
                            completed: 0,
                            failed: 0,
                            cancelled: 0,
                            first_ts: ts,
                            last_ts: ts,
                            last_event_id: Vec::new(),
                        });
                        i
                    });
                    last_sess_ref = session_ref;
                    last_chat_idx = idx;
                    idx
                };
                let chat = &mut chat_vec[cidx];
                let eid = row.get_ref(12)?.as_bytes().unwrap_or(&[]);
                if ts > chat.last_ts || (ts == chat.last_ts && eid >= chat.last_event_id.as_slice()) {
                    chat.last_ts = ts;
                    chat.project = project_id;
                    chat.mode = mode_id;
                    chat.last_event_id.clear();
                    chat.last_event_id.extend_from_slice(eid);
                }
                chat.has_chat |= mode_id == 1;
                chat.calls += 1;
                if is_subagent && !chat.subagents.contains(&subagent_ref) {
                    chat.subagents.push(subagent_ref);
                }
                chat.tokens += tokens;
                if let Some(c) = cost {
                    chat.cost_usd = Some(chat.cost_usd.unwrap_or(0.0) + c);
                }
                match outcome {
                    0 => chat.completed += 1,
                    1 => chat.failed += 1,
                    2 => chat.cancelled += 1,
                    _ => {}
                }
                if !labels.purpose_housekeeping[purpose_id as usize] {
                    if let Some(m) = chat.models.iter_mut().find(|(m, _)| *m == model_id) {
                        m.1 += tokens;
                    } else {
                        chat.models.push((model_id, tokens));
                    }
                }
            }
        }
    }
    if cur_day != i32::MIN {
        daily
            .entry(cur_day)
            .and_modify(|e| {
                for (a, b) in e.iter_mut().zip(&cur_day_purposes) {
                    a.0 += b.0;
                    a.1 += b.1;
                }
            })
            .or_insert(cur_day_purposes);
    }
    drop(conn);

    if calls == 0 {
        let mut has_history = false;
        let wc_src = cache.resolve_source_ref(source);
        if let Some(src_idx) = wc_src {
            cache.window(store, None)?.for_each_visible(|r| {
                if r.source == src_idx {
                    has_history = true;
                }
            });
        }
        return Ok(empty_page(range, has_history));
    }

    let mut active_purposes: Vec<(u16, WackCodeShare)> = purpose_totals
        .into_iter()
        .enumerate()
        .filter(|(_, (n, _))| *n > 0)
        .map(|(i, (n, tokens))| {
            (i as u16, WackCodeShare { name: labels.purpose_names[i].clone(), tokens, calls: n })
        })
        .collect();
    active_purposes.sort_by(|(_, a), (_, b)| {
        purpose_rank(&a.name)
            .cmp(&purpose_rank(&b.name))
            .then_with(|| b.tokens.cmp(&a.tokens))
            .then_with(|| a.name.cmp(&b.name))
    });
    let purpose_ids: Vec<u16> = active_purposes.iter().map(|(id, _)| *id).collect();
    let purposes: Vec<WackCodeShare> = active_purposes.into_iter().map(|(_, s)| s).collect();

    let today_day = aggregate::now_ms().div_euclid(86_400_000) as i32;
    let first_day = match range {
        Range::All => min_day.unwrap_or(today_day),
        _ => cut.div_euclid(86_400_000) as i32,
    };
    let last_day = first_day.max(today_day);
    let mut days = Vec::with_capacity((last_day - first_day + 1) as usize);
    for day in first_day..=last_day {
        let row_vec = daily.get(&day);
        let mut tokens = 0;
        let mut day_calls = 0;
        let by_purpose = purpose_ids
            .iter()
            .map(|&pid| {
                let (n, t) = row_vec.map_or((0, 0), |v| v[pid as usize]);
                tokens += t;
                day_calls += n;
                t
            })
            .collect();
        days.push(WackCodeDay { date: format_day(day), tokens, calls: day_calls, by_purpose });
    }
    let active_days = daily.len() as i64;

    let mut models: Vec<WackCodeShare> = model_totals
        .into_iter()
        .enumerate()
        .filter(|(_, (n, _))| *n > 0)
        .map(|(i, (n, tokens))| WackCodeShare { name: cache.models[i].clone(), tokens, calls: n })
        .collect();
    sort_shares(&mut models);
    let mut modes: Vec<WackCodeShare> = mode_totals
        .into_iter()
        .enumerate()
        .filter(|(_, (n, _))| *n > 0)
        .map(|(i, (n, tokens))| WackCodeShare { name: labels.mode_names[i].clone(), tokens, calls: n })
        .collect();
    modes.sort_by(|a, b| {
        let rank = |m: &str| match m {
            "code" => 0,
            "chat" => 1,
            _ => 2,
        };
        rank(&a.name).cmp(&rank(&b.name)).then_with(|| b.tokens.cmp(&a.tokens)).then_with(|| a.name.cmp(&b.name))
    });
    let mut providers: Vec<WackCodeShare> = provider_totals
        .into_iter()
        .enumerate()
        .filter(|(_, (n, _))| *n > 0)
        .map(|(i, (n, tokens))| WackCodeShare { name: labels.provider_names[i].clone(), tokens, calls: n })
        .collect();
    sort_shares(&mut providers);
    let mut raw_projects: Vec<(String, i64, i64)> = project_totals
        .into_iter()
        .enumerate()
        .filter(|(_, (n, _))| *n > 0)
        .map(|(i, (n, tokens))| (cache.projects[i].clone(), n, tokens))
        .collect();
    raw_projects.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    let chat_count = chat_vec.len() as i64;
    let sessions = cache.sessions(store)?;

    // The range-wide ranking and palette keep WackCode's project names and
    // dots identical to the Projects page for the same range.
    let ranked_projects: Vec<String> = aggregate::project_tokens(store, range.days())?
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let proj_labels = project_names(&ranked_projects);
    let label_of: HashMap<String, String> = ranked_projects.iter().cloned().zip(proj_labels).collect();
    let (palette, project_pins) = project_palette(store, &ranked_projects)?;
    let paint_of = |project: &str| palette.get(project).cloned().unwrap_or_default();

    let projects: Vec<WackCodeProject> = raw_projects
        .into_iter()
        .map(|(project, calls, tokens)| {
            let label = label_of.get(&project).cloned().unwrap_or_else(|| project.clone());
            let paint = paint_of(&project);
            WackCodeProject { project, label, tokens, calls, paint }
        })
        .collect();

    let mut chat_rows: Vec<WackCodeChat> = chat_vec
        .into_iter()
        .map(|mut c| {
            c.models.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| cache.models[a.0 as usize].cmp(&cache.models[b.0 as usize])));
            let session_id = sessions.get(&(c.session_ref as u32)).cloned().unwrap_or_default();
            let project = cache.projects[c.project as usize].clone();
            let project_label = label_of.get(&project).cloned().unwrap_or_else(|| project.clone());
            let project_paint = paint_of(&project);
            WackCodeChat {
                session_id,
                project,
                project_label,
                project_paint,
                models: c.models.into_iter().map(|(m, _)| cache.models[m as usize].clone()).collect(),
                calls: c.calls,
                subagents: c.subagents.len() as i64,
                tokens: c.tokens,
                cost_usd: c.cost_usd,
                completed: c.completed,
                failed: c.failed,
                cancelled: c.cancelled,
                first_ts: c.first_ts,
                last_ts: c.last_ts,
                mode: if c.has_chat { "chat".to_string() } else { labels.mode_names[c.mode as usize].clone() },
            }
        })
        .collect();
    chat_rows.sort_by(|a, b| b.last_ts.cmp(&a.last_ts).then_with(|| a.session_id.cmp(&b.session_id)));

    Ok(WackCodePage {
        range,
        has_history: true,
        total_tokens,
        cost_usd,
        calls,
        chats: chat_count,
        active_days,
        completed,
        failed,
        cancelled,
        subagent_tokens,
        subagent_calls,
        purposes,
        days,
        models,
        modes,
        providers,
        projects,
        project_pins,
        chat_rows,
    })
}

/// A chat's complete visible call timeline, chronological. It ignores the
/// page's range: opening a chat shows the whole conversation.
pub fn wackcode_calls(store: &Store, session_id: &str) -> DbResult<Vec<WackCodeCall>> {
    let conn = store.read_conn();
    let Some(source) = source_id(&conn)? else {
        return Ok(Vec::new());
    };
    let Some(session) = conn
        .prepare_cached("SELECT id FROM dict_session WHERE text = ?1")?
        .query_row([session_id], |r| r.get::<_, i64>(0))
        .optional()?
    else {
        return Ok(Vec::new());
    };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT u.ts, {K}, NULLIF(dsub.text,''),
                COALESCE(a.canonical,jm.text,'unknown'),
                COALESCE(dout.text,'completed'),
                COALESCE({T},0), COALESCE(u.duration_ms,0)
         FROM {E} {A}
         LEFT JOIN dict_label jp ON jp.id = u.purpose_ref
         LEFT JOIN dict_label dm ON dm.id = u.mode_ref
         LEFT JOIN dict_session dsub ON dsub.id = u.subagent_ref
         LEFT JOIN dict_label dout ON dout.id = u.outcome_ref
         WHERE u.source_ref = ?1 AND u.session_ref = ?2 AND {H}
         ORDER BY u.ts, u.source_event_id",
        K = PURPOSE_KEY_DIRECT,
        T = TOKENS,
        E = EVENT,
        A = MODEL_ALIAS,
        H = HIDDEN
    ))?;
    let rows = stmt
        .query_map(rusqlite::params![source, session], |r| {
            Ok(WackCodeCall {
                ts: r.get(0)?,
                purpose: r.get(1)?,
                subagent_id: r.get(2)?,
                model: r.get(3)?,
                outcome: r.get(4)?,
                tokens: r.get(5)?,
                duration_ms: r.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};
    use std::path::Path;

    fn ev(id: &str, session: &str, ts: i64, purpose: &str, tokens: i64) -> UsageEvent {
        UsageEvent {
            source: Source::WackCode,
            source_event_id: id.into(),
            ts,
            session_id: Some(session.into()),
            project: Some("/repo".into()),
            provider: Some("anthropic".into()),
            provider_name: None,
            model: Some("claude-sonnet".into()),
            input_tokens: tokens,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: Some(1_000),
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: Some(purpose.into()),
            outcome: Some("completed".into()),
            workspace: None,
            subagent_id: None,
            mode: None,
        }
    }

    fn store(events: &[UsageEvent]) -> Store {
        let s = Store::open(Path::new(":memory:")).unwrap();
        s.insert_events(events).unwrap();
        s
    }

    #[test]
    fn page_measures_purposes_modes_outcomes_and_chats() {
        let now = aggregate::now_ms();
        let base = now - 86_400_000;
        let mut main = ev("a", "code-1", base, "chat", 100);
        main.model = Some("claude-sonnet".into());
        let mut title = ev("b", "code-1", base + 1_000, "title", 5);
        title.model = Some("claude-haiku".into());
        let mut chat = ev("c", "chat-1", base + 2_000, "chat", 50);
        chat.mode = Some("chat".into());
        chat.model = Some("gpt-x".into());
        chat.provider = Some("openai".into());
        chat.project = Some("/chatproj".into());
        let mut sub = ev("d", "code-1", base + 3_000, "subagent", 30);
        sub.is_subagent = true;
        sub.subagent_id = Some("child-1".into());
        let mut child_compact = ev("e", "code-1", base + 4_000, "compaction", 10);
        child_compact.is_subagent = true;
        child_compact.subagent_id = Some("child-1".into());
        child_compact.model = Some("claude-haiku".into());
        child_compact.outcome = Some("failed".into());
        let mut unknown = ev("f", "odd-1", base + 5_000, "vision", 20);
        unknown.mode = Some("fast".into());
        unknown.outcome = Some("cancelled".into());
        unknown.model = Some("vision-x".into());
        unknown.provider = Some("uuid-1".into());
        unknown.provider_name = Some("Local Box".into());
        unknown.project = None;
        let mut hidden = ev("g", "hidden-1", base + 6_000, "chat", 999);
        hidden.model = Some("secret-model".into());
        let s = store(&[main, title, chat, sub, child_compact, unknown, hidden]);
        s.hide_models(&["secret-model".into()]).unwrap();

        let p = wackcode_page(&s, Range::D7).unwrap();
        assert_eq!((p.total_tokens, p.calls, p.chats), (215, 6, 3));
        assert_eq!((p.completed, p.failed, p.cancelled), (4, 1, 1));
        assert_eq!((p.subagent_tokens, p.subagent_calls), (40, 2));
        assert!(p.has_history);

        let names: Vec<&str> = p.purposes.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["code", "chat", "subagent", "compaction", "title", "vision"]);
        assert_eq!(p.purposes[0].tokens, 100);

        let modes: Vec<(&str, i64)> = p.modes.iter().map(|m| (m.name.as_str(), m.tokens)).collect();
        assert_eq!(modes, [("code", 145), ("chat", 50), ("fast", 20)]);
        let providers: Vec<(&str, i64)> = p.providers.iter().map(|m| (m.name.as_str(), m.tokens)).collect();
        assert_eq!(providers, [("anthropic", 145), ("openai", 50), ("Local Box", 20)]);
        let projects: Vec<(&str, i64)> = p.projects.iter().map(|m| (m.project.as_str(), m.tokens)).collect();
        assert_eq!(projects, [("/repo", 145), ("/chatproj", 50), ("unknown", 20)]);
        assert_eq!(p.projects[2].label, "unknown");

        let models: Vec<(&str, i64)> = p.models.iter().map(|m| (m.name.as_str(), m.tokens)).collect();
        assert_eq!(models, [("claude-sonnet", 130), ("gpt-x", 50), ("vision-x", 20), ("claude-haiku", 15)]);

        assert!(p.days.len() >= 7, "the cutoff can span eight UTC dates");
        let day_tokens: i64 = p.days.iter().map(|d| d.tokens).sum();
        assert_eq!(day_tokens, 215);
        let active = p.days.iter().find(|d| d.calls > 0).unwrap();
        assert_eq!(active.by_purpose.len(), p.purposes.len());

        let code = p.chat_rows.iter().find(|c| c.session_id == "code-1").unwrap();
        assert_eq!(code.project, "/repo");
        assert_eq!(code.mode, "code");
        assert_eq!(code.calls, 4);
        assert_eq!(code.subagents, 1);
        assert_eq!(code.tokens, 145);
        assert_eq!((code.completed, code.failed, code.cancelled), (3, 1, 0));
        // Housekeeping models stay out of the chat's headline list.
        assert_eq!(code.models, ["claude-sonnet"]);
        assert!(p.chat_rows.iter().all(|c| c.session_id != "hidden-1"));
        let odd = p.chat_rows.iter().find(|c| c.session_id == "odd-1").unwrap();
        assert_eq!(odd.mode, "fast");
        assert_eq!(odd.project, "unknown");
        assert_eq!(odd.project_label, "unknown");

        let calls = wackcode_calls(&s, "code-1").unwrap();
        let kinds: Vec<&str> = calls.iter().map(|c| c.purpose.as_str()).collect();
        assert_eq!(kinds, ["code", "title", "subagent", "compaction"]);
        assert_eq!(calls[2].subagent_id.as_deref(), Some("child-1"));
        assert_eq!(calls[3].outcome, "failed");
        assert!(wackcode_calls(&s, "hidden-1").unwrap().is_empty());
    }

    #[test]
    fn chat_rows_follow_the_range_while_a_timeline_keeps_the_whole_chat() {
        let now = aggregate::now_ms();
        let old = ev("old", "long", now - 10 * 86_400_000, "chat", 100);
        let recent = ev("new", "long", now - 86_400_000, "chat", 40);
        let s = store(&[old, recent]);

        let d7 = wackcode_page(&s, Range::D7).unwrap();
        let row = &d7.chat_rows[0];
        assert_eq!((row.calls, row.tokens), (1, 40));
        assert_eq!(row.first_ts, row.last_ts);

        let all = wackcode_page(&s, Range::All).unwrap();
        assert_eq!((all.calls, all.total_tokens), (2, 140));
        let row = &all.chat_rows[0];
        assert_eq!((row.calls, row.tokens), (2, 140));

        let calls = wackcode_calls(&s, "long").unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls.windows(2).all(|w| w[0].ts <= w[1].ts));
    }

    #[test]
    fn model_aliases_reach_breakdowns_chats_and_timelines() {
        let now = aggregate::now_ms();
        let mut old = ev("a", "s", now - 60_000, "chat", 30);
        old.model = Some("raw-old".into());
        let mut new = ev("b", "s", now - 1_000, "chat", 50);
        new.model = Some("raw-new".into());
        let s = store(&[old, new]);
        s.merge_models(&["raw-old".into(), "raw-new".into()], "raw-new").unwrap();
        let p = wackcode_page(&s, Range::D7).unwrap();
        assert_eq!(p.models.len(), 1);
        assert_eq!((p.models[0].name.as_str(), p.models[0].tokens), ("raw-new", 80));
        assert_eq!(p.chat_rows[0].models, ["raw-new"]);
        let calls = wackcode_calls(&s, "s").unwrap();
        assert!(calls.iter().all(|c| c.model == "raw-new"));
    }

    #[test]
    fn an_empty_range_is_distinct_from_a_source_that_never_recorded() {
        let s = store(&[]);
        let p = wackcode_page(&s, Range::All).unwrap();
        assert!(!p.has_history);
        assert!(p.chat_rows.is_empty());
        assert!(p.days.is_empty());
    }

    #[test]
    fn wackcode_reads_walk_the_source_and_session_indexes() {
        let s = store(&[]);
        let conn = s.read_conn();
        let plan = |sql: &str| -> Vec<String> {
            let mut st = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let mut rows = st.raw_query();
            let mut out = Vec::new();
            while let Some(row) = rows.next().unwrap() {
                out.push(row.get::<_, String>(3).unwrap());
            }
            out
        };
        let totals = format!(
            "SELECT COUNT(*) FROM {E} WHERE u.source_ref = ?1 AND u.ts >= ?2 AND {H}",
            E = EVENT,
            H = HIDDEN
        );
        let calls = format!(
            "SELECT COUNT(*) FROM {E} {A} WHERE u.source_ref = ?1 AND u.session_ref = ?2 AND {H}",
            E = EVENT,
            A = MODEL_ALIAS,
            H = HIDDEN
        );
        let totals_plan = plan(&totals);
        assert!(
            totals_plan.iter().any(|s| s.contains("idx_event_source_ts")),
            "{totals_plan:#?}"
        );
        let calls_plan = plan(&calls);
        assert!(
            calls_plan.iter().any(|s| s.contains("idx_event_session")),
            "{calls_plan:#?}"
        );
    }
}
