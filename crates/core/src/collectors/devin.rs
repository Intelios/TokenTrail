use crate::collectors::jsonl::{Int, Obj, Text};
use crate::collectors::{clean_model, mtime_ns, parse_ts_ms};
use crate::models::{Source, UsageEvent};
use crate::store::{open_readonly, Batch, Store};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::Path;

/// Devin CLI (Cognition) keeps one SQLite store at ~/.local/share/devin/cli/
/// sessions.db. Every chat message is a message_nodes row whose chat_message
/// column is a JSON blob; assistant rows carry the generation's token counts
/// in metadata.metrics. The node forest stores each assistant message twice
/// (two nodes, one message_id), so event identity is (session_id, message_id)
/// and the twin must not be counted as a second generation. transcripts/*.json
/// are exports of the same conversations and are deliberately not read.
///
/// While the CLI runs, everything lives in sessions.db's WAL (the main file
/// can be near-empty). A readonly connection reads the WAL fine while the CLI
/// holds the database open; after a crash the WAL is unrecoverable without
/// write access, the immutable fallback sees no tables, and the sync quietly
/// reports 0 until the CLI next opens and checkpoints its database.
///
/// A row can be readable before its generation finishes, so an active sync
/// re-reads an overlap window of recent rows and relies on upserts.
/// Kept small (20 rows) because each generation is at most twin nodes plus a few
/// tool calls; an idle database is skipped entirely via the mtime watermark.
const OVERLAP_ROWS: i64 = 20;

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let db = home.join(".local/share/devin/cli/sessions.db");
    if !db.exists() {
        return Ok(0);
    }

    let mt_key = "devin:mtime";
    let last_mtime = store.get_watermark(mt_key);
    let wal_path = {
        let mut p = db.as_os_str().to_os_string();
        p.push("-wal");
        std::path::PathBuf::from(p)
    };
    let file_mtime_ns = mtime_ns(&db).max(mtime_ns(&wal_path));
    if file_mtime_ns > 0 && file_mtime_ns <= last_mtime {
        return Ok(0);
    }
    store.ingest(|b| collect_db(b, &db, file_mtime_ns))
}

fn collect_db(b: &mut Batch<'_>, db: &Path, file_mtime_ns: i64) -> Result<(), String> {
    let mt_key = "devin:mtime";
    let stored = |e: rusqlite::Error| format!("devin cursor: {e}");

    let conn = open_readonly(db).map_err(|e| format!("open devin db: {e}"))?;
    let has_messages: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='message_nodes'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false);
    if !has_messages {
        return Ok(());
    }
    // row_id is AUTOINCREMENT, so within one database it only ever grows — but
    // a wiped-and-reinstalled Devin starts over at 1, below any watermark this
    // store already holds, and would be invisible forever. The same reset
    // the log reader detects for files (length < offset): start over.
    let max_row_id: i64 = conn
        .query_row("SELECT COALESCE(MAX(row_id), 0) FROM message_nodes", [], |r| r.get(0))
        .map_err(|e| format!("devin max row: {e}"))?;
    let mut last = b.watermark("devin");
    if max_row_id < last {
        b.set_watermark("devin", 0).map_err(stored)?;
        b.set_watermark(mt_key, 0).map_err(stored)?;
        last = 0;
    }
    let watermark = last.saturating_sub(OVERLAP_ROWS);

    let mut stmt = conn
        .prepare(
            "SELECT n.row_id, n.session_id, n.chat_message, n.created_at, s.working_directory, s.model
             FROM message_nodes n LEFT JOIN sessions s ON s.id = n.session_id
             WHERE n.row_id > ?1
             ORDER BY n.row_id",
        )
        .map_err(|e| format!("devin prepare: {e}"))?;
    let mut rows = stmt
        .query([watermark])
        .map_err(|e| format!("devin query: {e}"))?;

    let metrics_finder = memchr::memmem::Finder::new(b"\"metrics\"");
    let mut seen: HashSet<String> = HashSet::new();
    let mut max_seen_row_id = 0i64;
    while let Some(row) = rows.next().map_err(|e| format!("devin row: {e}"))? {
        let row_id: i64 = row.get(0).map_err(|e| format!("devin row: {e}"))?;
        max_seen_row_id = max_seen_row_id.max(row_id);
        // Only assistant rows with inference metrics are calls; tool results and
        // user turns can be large, so borrow straight from SQLite and skip before
        // allocating any strings or parsing JSON.
        let chat_message = row
            .get_ref(2)
            .and_then(|v| Ok(v.as_str()?))
            .map_err(|e| format!("devin row: {e}"))?;
        if metrics_finder.find(chat_message.as_bytes()).is_none() {
            continue;
        }
        let session_id = row
            .get_ref(1)
            .and_then(|v| Ok(v.as_str()?))
            .map_err(|e| format!("devin row: {e}"))?;
        let row_created_at: i64 = row.get(3).map_err(|e| format!("devin row: {e}"))?;
        let cwd: Option<String> = row.get(4).map_err(|e| format!("devin row: {e}"))?;
        let session_model: Option<String> = row.get(5).map_err(|e| format!("devin row: {e}"))?;
        let Some(ev) = from_message(
            session_id,
            chat_message,
            row_created_at,
            cwd,
            session_model,
        ) else {
            continue;
        };
        // The twin node shares the message_id: one generation, one event.
        if seen.insert(ev.source_event_id.clone()) {
            b.push(ev);
            b.flush_if_full()
                .map_err(|e| format!("devin insert: {e}"))?;
        }
    }
    let new_watermark = max_row_id.max(max_seen_row_id);
    if new_watermark > 0 && new_watermark != last {
        b.set_watermark("devin", new_watermark).map_err(stored)?;
    }
    if file_mtime_ns > 0 {
        b.set_watermark(mt_key, file_mtime_ns).map_err(stored)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct DevinMessage {
    #[serde(default)]
    role: Text,
    #[serde(default)]
    message_id: Text,
    #[serde(default)]
    metadata: Obj<DevinMeta>,
}

#[derive(Deserialize)]
struct DevinMeta {
    #[serde(default)]
    created_at: Text,
    #[serde(default)]
    generation_model: Text,
    #[serde(default)]
    metrics: Obj<DevinMetrics>,
}

#[derive(Deserialize)]
struct DevinMetrics {
    #[serde(default)]
    input_tokens: Int,
    #[serde(default)]
    output_tokens: Int,
    #[serde(default)]
    cache_read_tokens: Int,
    #[serde(default)]
    cache_creation_tokens: Int,
    #[serde(default)]
    total_time_ms: Int,
    #[serde(default)]
    ttft_ms: Int,
}

/// One assistant message -> one usage event. Only rows with an inference
/// metrics object count; anything else in the forest (system prompts, user
/// turns, tool results, interrupted generations) is skipped.
fn from_message(
    session_id: &str,
    chat_message: &str,
    row_created_at: i64,
    cwd: Option<String>,
    session_model: Option<String>,
) -> Option<UsageEvent> {
    let v: DevinMessage = serde_json::from_str(chat_message).ok()?;
    if v.role.0.as_deref() != Some("assistant") {
        return None;
    }
    let message_id = v.message_id.0?;
    let meta = v.metadata.0?;
    let metrics = meta.metrics.0?;
    // input_tokens excludes the cache: 683 + 12064 read back as the 12747
    // tokens the CLI reports preceding the next turn.
    let input = metrics.input_tokens.0.unwrap_or(0);
    let output = metrics.output_tokens.0.unwrap_or(0);
    let cache_read = metrics.cache_read_tokens.0.unwrap_or(0);
    let cache_write = metrics.cache_creation_tokens.0.unwrap_or(0);
    if input + output + cache_read + cache_write == 0 {
        return None;
    }
    // metadata.created_at is the generation clock; the row's own created_at is
    // the DB flush time, so it is only a last-resort approximation.
    let ts = meta
        .created_at
        .0
        .as_deref()
        .and_then(parse_ts_ms)
        .unwrap_or_else(|| row_created_at.saturating_mul(1000));
    if ts <= 0 {
        return None;
    }
    let model = meta
        .generation_model
        .0
        .as_deref()
        .map(clean_model)
        .or_else(|| session_model.as_deref().map(clean_model));
    // Subagent chains would be distinguishable here once Devin records them
    // in message_nodes; today subagent_heads stays empty for CLI sessions.
    Some(UsageEvent {
        source: Source::Devin,
        source_event_id: format!("{session_id}:{message_id}"),
        ts,
        session_id: Some(session_id.to_string()),
        project: cwd,
        provider: None,
        provider_name: None,
        model,
        input_tokens: input,
        output_tokens: output,
        reasoning_tokens: None, // output_tokens already includes thinking
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        cache_write_1h_tokens: None,
        duration_ms: metrics.total_time_ms.0,
        ttft_ms: metrics.ttft_ms.0,
        is_subagent: false,
        estimated: false,
        purpose: None, outcome: None, workspace: None, subagent_id: None, mode: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{test_home, test_store};

    fn assistant(message_id: &str) -> String {
        format!(
            concat!(
                r#"{{"message_id":"{message_id}","role":"assistant","content":"Hello!","tool_calls":[],"#,
                r#""thinking":{{"thinking":"...","signature":""}},"#,
                r#""metadata":{{"num_tokens":95,"request_id":"d064fd16-5dff-47eb-a4cd-02f4ed6a3cc3","#,
                r#""metrics":{{"ttft_ms":1438,"total_time_ms":1885,"input_tokens":683,"output_tokens":95,"#,
                r#""cache_read_tokens":12064,"cache_creation_tokens":null}},"finish_reason":"stop","#,
                r#""created_at":"2026-09-16T12:53:14.012948Z","generation_model":"swe-1-6-slow","#,
                r#""telemetry":{{"source":"assistant","operation":"inference"}}}}}}"#
            ),
            message_id = message_id,
        )
    }

    fn seed(home: &Path) {
        let db = home.join(".local/share/devin/cli/sessions.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE sessions (
               id TEXT PRIMARY KEY, working_directory TEXT NOT NULL, backend_type TEXT NOT NULL,
               model TEXT NOT NULL, agent_mode TEXT NOT NULL, created_at INTEGER NOT NULL,
               last_activity_at INTEGER NOT NULL, title TEXT, main_chain_id INTEGER,
               shell_last_seen_index INTEGER DEFAULT 0, cogs_json TEXT, workspace_dirs TEXT,
               hidden INTEGER NOT NULL DEFAULT 0, metadata TEXT);
             CREATE TABLE message_nodes (
               row_id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
               node_id INTEGER NOT NULL, parent_node_id INTEGER, chat_message TEXT NOT NULL,
               created_at INTEGER NOT NULL, metadata TEXT, UNIQUE(session_id, node_id));
             INSERT INTO sessions VALUES ('fossil-echium', '/Users/jack', 'windsurf',
               'swe-1-6-slow', 'normal', 1789563192, 1789563194, 'Hi', 23, 0, NULL, NULL, 0, NULL);",
        )
        .unwrap();
        let insert = |c: &rusqlite::Connection, sid: &str, node: i64, parent: Option<i64>, json: &str| {
            c.execute(
                "INSERT INTO message_nodes (session_id, node_id, parent_node_id, chat_message, created_at) VALUES (?1,?2,?3,?4,1789563194)",
                rusqlite::params![sid, node, parent, json],
            )
            .unwrap();
        };
        insert(&c, "fossil-echium", 0, None, r#"{"message_id":"m0","role":"system","content":"sysprompt"}"#);
        insert(&c, "fossil-echium", 1, Some(0), r#"{"message_id":"m1","role":"user","content":"Hi"}"#);
        // The forest stores every assistant message twice under one message_id.
        let msg = assistant("fef25c5a-c81a-4c37-99c8-91662adca801");
        insert(&c, "fossil-echium", 22, Some(1), &msg);
        insert(&c, "fossil-echium", 23, Some(1), &msg);
        // Interrupted generation: an assistant row the provider never reported.
        insert(
            &c,
            "fossil-echium",
            24,
            Some(1),
            r#"{"message_id":"m24","role":"assistant","content":"...","metadata":{"metrics":{"input_tokens":0,"output_tokens":0,"cache_read_tokens":0,"cache_creation_tokens":null},"created_at":"2026-09-16T12:54:00Z","generation_model":"swe-1-6-slow"}}"#,
        );
    }

    #[test]
    fn counts_each_generation_once() {
        let home = test_home("devin");
        let store = test_store("devin");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 1);
        type Row = (String, String, i64, i64, i64, i64, i64, Option<i64>, Option<i64>, String);
        let row: Row = store
            .read_conn()
            .query_row(
                "SELECT source_event_id, COALESCE(project,''), input_tokens, output_tokens,
                        cache_read_tokens, cache_write_tokens, ts, ttft_ms, duration_ms, COALESCE(model,'')
                 FROM usage_event",
                [],
                |r| {
                    Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, "fossil-echium:fef25c5a-c81a-4c37-99c8-91662adca801");
        assert_eq!(row.1, "/Users/jack");
        assert_eq!((row.2, row.3, row.4, row.5), (683, 95, 12064, 0));
        assert_eq!(row.6, 1_789_563_194_012); // metadata.created_at, not the flush-time row clock
        assert_eq!(row.7, Some(1438));
        assert_eq!(row.8, Some(1885));
        assert_eq!(row.9, "swe-1-6-slow");

        // An unchanged database skips via the mtime gate.
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let n: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);

        // Touching the database (simulating active session writes) triggers re-scan
        // through the overlap window; upsert ensures twin/re-read never duplicates.
        std::thread::sleep(std::time::Duration::from_millis(10));
        let c = rusqlite::Connection::open(home.join(".local/share/devin/cli/sessions.db")).unwrap();
        c.execute("UPDATE sessions SET last_activity_at = 1789563200 WHERE id = 'fossil-echium'", []).unwrap();
        drop(c);
        collect(&store, &home).unwrap();
        let n2: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n2, 1);
    }

    #[test]
    fn skips_unchanged_db_and_records_mtime_watermark() {
        let home = test_home("devin-mtime-skip");
        let store = test_store("devin-mtime-skip");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 1);

        let mtime = store.get_watermark("devin:mtime");
        assert!(mtime > 0, "devin:mtime watermark must be recorded after collect");

        // Second collect skips without querying
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    #[test]
    fn missing_table_is_quietly_skipped() {
        let home = test_home("devin-empty");
        let store = test_store("devin-empty");
        let db = home.join(".local/share/devin/cli/sessions.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        std::fs::write(&db, b"").unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// Wiping ~/.local/share/devin and starting over must not leave the
    /// row-id cursor above the fresh database forever: the reinstall's
    /// low row ids are re-read, and the surviving history keeps both eras.
    #[test]
    fn wiped_and_reinstalled_db_is_reread() {
        let home = test_home("devin-wipe");
        let store = test_store("devin-wipe");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 1);

        // Fresh install: brand-new database whose row ids restart at 1.
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::remove_file(home.join(".local/share/devin/cli/sessions.db")).unwrap();
        let db = home.join(".local/share/devin/cli/sessions.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE sessions (
               id TEXT PRIMARY KEY, working_directory TEXT NOT NULL, backend_type TEXT NOT NULL,
               model TEXT NOT NULL, agent_mode TEXT NOT NULL, created_at INTEGER NOT NULL,
               last_activity_at INTEGER NOT NULL);
             CREATE TABLE message_nodes (
               row_id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
               node_id INTEGER NOT NULL, parent_node_id INTEGER, chat_message TEXT NOT NULL,
               created_at INTEGER NOT NULL);
             INSERT INTO sessions VALUES ('delta-fjord', '/Users/jack/new', 'windsurf',
               'swe-1-6-slow', 'normal', 1789651200, 1789651210);",
        )
        .unwrap();
        let mut fresh = assistant("11111111-2222-3333-4444-555555555555");
        fresh = fresh.replace("2026-09-16T12:53:14.012948Z", "2026-09-17T09:20:00.000000Z");
        c.execute(
            "INSERT INTO message_nodes (session_id, node_id, parent_node_id, chat_message, created_at)
             VALUES ('delta-fjord', 0, NULL, ?1, 1789651210)",
            rusqlite::params![fresh],
        )
        .unwrap();

        // The pre-wipe event is still there (history lives here), and the new
        // one landed despite its row id being far below the old watermark.
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let count = |sql: &str| -> i64 {
            store.read_conn().query_row(sql, [], |r| r.get(0)).unwrap()
        };
        // 2 stored events total, 1 of them from the reinstalled database.
        assert_eq!(count("SELECT COUNT(*) FROM usage_event"), 2);
        assert_eq!(count("SELECT COUNT(*) FROM usage_event WHERE session_id='delta-fjord'"), 1);
    }
}
