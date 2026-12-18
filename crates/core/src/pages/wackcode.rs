//! The WackCode page: the WackCode ledger measured by purpose, mode, model,
//! provider, project and chat. One snapshot holds a range's figures and chat
//! rows; a chat's complete call timeline is loaded separately when it opens.

use std::collections::{HashMap, HashSet};

use rusqlite::OptionalExtension;

use crate::aggregate::{self, DbResult, TOKENS};
use crate::pages::overview::Range;
use crate::pages::{
    day_run, fold_quiet, project_names, project_palette, Column, ProjectPaint,
};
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

/// The event row with its raw model and hidden-model check. Querying `event`
/// directly joins only the dictionaries a read needs; the `usage_event` view
/// would join ten per row for every aggregate.
const EVENT: &str = "event u LEFT JOIN dict_model jm ON jm.id = u.model_ref";
const MODEL_ALIAS: &str =
    "LEFT JOIN model_alias a ON a.alias = jm.text AND u.ts >= a.from_ts AND u.ts < a.until_ts";
const HIDDEN: &str = "(COALESCE(jm.text,'unknown') NOT IN (SELECT name FROM hidden_model)
    AND (jm.text NOT IN (
            SELECT x.alias FROM model_alias x JOIN hidden_model h ON h.name = x.canonical
        )
        OR NOT EXISTS (
            SELECT 1 FROM model_alias x JOIN hidden_model h ON h.name = x.canonical
            WHERE x.alias = jm.text AND u.ts >= x.from_ts AND u.ts < x.until_ts
        )))";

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
    conn.query_row("SELECT id FROM dict_source WHERE text = 'wackcode'", [], |r| r.get(0)).optional()
}

fn purpose_rank(name: &str) -> usize {
    PURPOSE_ORDER.iter().position(|p| *p == name).unwrap_or(PURPOSE_ORDER.len())
}

fn sort_shares(rows: &mut [WackCodeShare]) {
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
}

pub fn wackcode_page(store: &Store, range: Range) -> DbResult<WackCodePage> {
    let cut = aggregate::cutoff(range.days());
    let conn = store.read_conn();
    let Some(source) = source_id(&conn)? else {
        return Ok(empty_page(range, false));
    };

    let labels: HashMap<i64, String> = {
        let mut stmt = conn.prepare("SELECT id, text FROM dict_label")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let folders: HashMap<i64, String> = {
        let mut stmt = conn.prepare("SELECT id, text FROM dict_folder")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let sessions: HashMap<i64, String> = {
        let mut stmt = conn.prepare("SELECT id, text FROM dict_session")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let project_aliases: HashMap<String, String> = {
        let mut stmt = conn.prepare("SELECT alias, canonical FROM project_alias")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let label_of = |id: i64| labels.get(&id).map(String::as_str).unwrap_or("");
    let project_of = |id: i64| -> String {
        let raw = folders.get(&id).map(String::as_str).unwrap_or("");
        if raw.is_empty() {
            "unknown".into()
        } else {
            project_aliases.get(raw).cloned().unwrap_or_else(|| raw.to_string())
        }
    };

    struct ChatAcc {
        session_ref: i64,
        project: String,
        mode: String,
        has_chat: bool,
        models: HashMap<String, i64>,
        calls: i64,
        subagents: HashSet<i64>,
        tokens: i64,
        cost_usd: Option<f64>,
        completed: i64,
        failed: i64,
        cancelled: i64,
        first_ts: i64,
        last_ts: i64,
    }

    let mut total_tokens = 0i64;
    let mut cost_usd: Option<f64> = None;
    let mut calls = 0i64;
    let mut completed = 0i64;
    let mut failed = 0i64;
    let mut cancelled = 0i64;
    let mut subagent_tokens = 0i64;
    let mut subagent_calls = 0i64;
    let mut purpose_totals: HashMap<String, (i64, i64)> = HashMap::new();
    let mut daily: HashMap<String, HashMap<String, (i64, i64)>> = HashMap::new();
    let mut model_totals: HashMap<String, (i64, i64)> = HashMap::new();
    let mut mode_totals: HashMap<String, (i64, i64)> = HashMap::new();
    let mut provider_totals: HashMap<String, (i64, i64)> = HashMap::new();
    let mut project_totals: HashMap<String, (i64, i64)> = HashMap::new();
    let mut chats: HashMap<i64, ChatAcc> = HashMap::new();

    {
        let mut stmt = conn.prepare(&format!(
            "SELECT u.ts, date(u.ts/1000,'unixepoch'), u.session_ref, u.project_ref,
                    COALESCE(a.canonical,jm.text,'unknown'), u.provider_ref, u.provider_name_ref,
                    u.purpose_ref, u.mode_ref, u.outcome_ref, u.subagent_ref,
                    {T}, u.cost_usd
             FROM {E} {A}
             WHERE u.source_ref = ?1 AND u.ts >= ?2 AND {H}
             ORDER BY u.ts, u.source_event_id",
            T = TOKENS,
            E = EVENT,
            A = MODEL_ALIAS,
            H = HIDDEN
        ))?;
        let mut rows = stmt.query(rusqlite::params![source, cut])?;
        while let Some(row) = rows.next()? {
            let ts: i64 = row.get(0)?;
            let date: String = row.get(1)?;
            let session_ref: i64 = row.get(2)?;
            let project_ref: i64 = row.get(3)?;
            let model: String = row.get(4)?;
            let provider_ref: i64 = row.get(5)?;
            let provider_name_ref: i64 = row.get(6)?;
            let purpose_ref: i64 = row.get(7)?;
            let mode_ref: i64 = row.get(8)?;
            let outcome_ref: i64 = row.get(9)?;
            let subagent_ref: i64 = row.get(10)?;
            let tokens: i64 = row.get(11)?;
            let cost: Option<f64> = row.get(12)?;

            let raw_purpose = match label_of(purpose_ref) {
                "" => "chat",
                x => x,
            };
            let mode = match label_of(mode_ref) {
                "" => "code",
                x => x,
            };
            let purpose = if raw_purpose == "chat" && mode == "code" { "code" } else { raw_purpose };
            let outcome = match label_of(outcome_ref) {
                "" => "completed",
                x => x,
            };
            let provider = {
                let name = label_of(provider_name_ref);
                if !name.is_empty() {
                    name
                } else {
                    let raw = label_of(provider_ref);
                    if raw.is_empty() { "unknown" } else { raw }
                }
            };
            let project = project_of(project_ref);

            total_tokens += tokens;
            calls += 1;
            if let Some(c) = cost {
                cost_usd = Some(cost_usd.unwrap_or(0.0) + c);
            }
            let is_subagent = subagent_ref != 0
                && sessions.get(&subagent_ref).is_some_and(|s| !s.is_empty());
            if is_subagent {
                subagent_calls += 1;
                subagent_tokens += tokens;
            }
            match outcome {
                "failed" => failed += 1,
                "cancelled" => cancelled += 1,
                "completed" => completed += 1,
                _ => {}
            }

            let pt = purpose_totals.entry(purpose.to_string()).or_default();
            pt.0 += 1;
            pt.1 += tokens;
            let cell = daily.entry(date).or_default().entry(purpose.to_string()).or_default();
            cell.0 += 1;
            cell.1 += tokens;
            let mt = model_totals.entry(model.clone()).or_default();
            mt.0 += 1;
            mt.1 += tokens;
            let md = mode_totals.entry(mode.to_string()).or_default();
            md.0 += 1;
            md.1 += tokens;
            let pv = provider_totals.entry(provider.to_string()).or_default();
            pv.0 += 1;
            pv.1 += tokens;
            let pj = project_totals.entry(project.clone()).or_default();
            pj.0 += 1;
            pj.1 += tokens;

            if session_ref != 0 {
                let chat = chats.entry(session_ref).or_insert_with(|| ChatAcc {
                    session_ref,
                    project: project.clone(),
                    mode: mode.to_string(),
                    has_chat: false,
                    models: HashMap::new(),
                    calls: 0,
                    subagents: HashSet::new(),
                    tokens: 0,
                    cost_usd: None,
                    completed: 0,
                    failed: 0,
                    cancelled: 0,
                    first_ts: ts,
                    last_ts: ts,
                });
                chat.project = project;
                chat.mode = mode.to_string();
                chat.has_chat |= mode == "chat";
                chat.calls += 1;
                if is_subagent {
                    chat.subagents.insert(subagent_ref);
                }
                chat.tokens += tokens;
                if let Some(c) = cost {
                    chat.cost_usd = Some(chat.cost_usd.unwrap_or(0.0) + c);
                }
                match outcome {
                    "failed" => chat.failed += 1,
                    "cancelled" => chat.cancelled += 1,
                    "completed" => chat.completed += 1,
                    _ => {}
                }
                chat.last_ts = ts;
                if !HOUSEKEEPING.contains(&purpose) {
                    *chat.models.entry(model).or_insert(0) += tokens;
                }
            }
        }
    }

    if calls == 0 {
        let has_history = conn.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {E} WHERE u.source_ref = ?1 AND {H})",
                E = EVENT,
                H = HIDDEN
            ),
            [source],
            |r| r.get::<_, i64>(0),
        )? > 0;
        return Ok(empty_page(range, has_history));
    }

    let mut purposes: Vec<WackCodeShare> = purpose_totals
        .into_iter()
        .map(|(name, (n, tokens))| WackCodeShare { name, tokens, calls: n })
        .collect();
    purposes.sort_by(|a, b| {
        purpose_rank(&a.name)
            .cmp(&purpose_rank(&b.name))
            .then_with(|| b.tokens.cmp(&a.tokens))
            .then_with(|| a.name.cmp(&b.name))
    });

    let first_active = daily.keys().min().cloned();
    let days = day_run(range, first_active.as_deref())
        .into_iter()
        .map(|date| {
            let cells = daily.get(&date);
            let mut tokens = 0;
            let mut day_calls = 0;
            let by_purpose = purposes
                .iter()
                .map(|p| {
                    let (n, t) = cells.and_then(|d| d.get(&p.name)).copied().unwrap_or((0, 0));
                    tokens += t;
                    day_calls += n;
                    t
                })
                .collect();
            WackCodeDay { date, tokens, calls: day_calls, by_purpose }
        })
        .collect();
    let active_days = daily.len() as i64;

    let shares = |map: HashMap<String, (i64, i64)>| -> Vec<WackCodeShare> {
        map.into_iter().map(|(name, (calls, tokens))| WackCodeShare { name, tokens, calls }).collect()
    };
    let mut models = shares(model_totals);
    sort_shares(&mut models);
    let mut modes = shares(mode_totals);
    modes.sort_by(|a, b| {
        let rank = |m: &str| match m {
            "code" => 0,
            "chat" => 1,
            _ => 2,
        };
        rank(&a.name).cmp(&rank(&b.name)).then_with(|| b.tokens.cmp(&a.tokens)).then_with(|| a.name.cmp(&b.name))
    });
    let mut providers = shares(provider_totals);
    sort_shares(&mut providers);
    let mut raw_projects: Vec<(String, i64, i64)> =
        project_totals.into_iter().map(|(name, (calls, tokens))| (name, calls, tokens)).collect();
    raw_projects.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    let chat_count = chats.len() as i64;
    drop(conn);

    // The range-wide ranking and palette keep WackCode's project names and
    // dots identical to the Projects page for the same range.
    let ranked_projects: Vec<String> = aggregate::project_tokens(store, range.days())?
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let labels = project_names(&ranked_projects);
    let label_of: HashMap<String, String> = ranked_projects.iter().cloned().zip(labels).collect();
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

    let mut chat_rows: Vec<WackCodeChat> = chats
        .into_values()
        .map(|c| {
            let mut models: Vec<(String, i64)> = c.models.into_iter().collect();
            models.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let session_id = sessions.get(&c.session_ref).cloned().unwrap_or_default();
            let project_label = label_of.get(&c.project).cloned().unwrap_or_else(|| c.project.clone());
            let project_paint = paint_of(&c.project);
            WackCodeChat {
                session_id,
                project: c.project,
                project_label,
                project_paint,
                models: models.into_iter().map(|(m, _)| m).collect(),
                calls: c.calls,
                subagents: c.subagents.len() as i64,
                tokens: c.tokens,
                cost_usd: c.cost_usd,
                completed: c.completed,
                failed: c.failed,
                cancelled: c.cancelled,
                first_ts: c.first_ts,
                last_ts: c.last_ts,
                mode: if c.has_chat { "chat".to_string() } else { c.mode },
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
        .query_row("SELECT id FROM dict_session WHERE text = ?1", [session_id], |r| r.get::<_, i64>(0))
        .optional()?
    else {
        return Ok(Vec::new());
    };
    let mut stmt = conn.prepare(&format!(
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
