//! Storage v2's one-time migration: TokenTrail 1's `usage_event` table (the
//! layout TT2 imported it in) into interned `event` rows behind the
//! `usage_event` view. See `schema.rs` for the layout itself.
//!
//! No backup file is written. The whole move is one transaction, and before
//! it commits it proves the new view holds exactly the old table: every row,
//! every column, compared both ways. Any difference rolls everything back and
//! the old table stays as it was.

use rusqlite::{ffi, Connection};

use crate::schema;
use crate::store;

/// Move a legacy `usage_event` table into storage v2. The caller has already
/// added any columns an older TokenTrail 1 lacked.
pub(crate) fn migrate_v2(conn: &Connection) -> rusqlite::Result<()> {
    migrate_v2_checked(conn, &|_| Ok(()))
}

/// `migrate_v2` with a step between the copy and its check (tests use it to
/// make the check fail).
fn migrate_v2_checked(
    conn: &Connection,
    before_check: &dyn Fn(&Connection) -> rusqlite::Result<()>,
) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    // The old rollup and its triggers name the old columns; v2's is rebuilt below.
    store::drop_rollup_triggers(&tx)?;
    tx.execute_batch(
        "DROP TABLE IF EXISTS usage_rollup;
         ALTER TABLE usage_event RENAME TO usage_event_v1;",
    )?;
    schema::create_tables(&tx)?;
    tx.execute_batch(&schema::intern_table("usage_event_v1"))?;
    let (cols, values) = schema::stored_row("v");
    // Ids are kept, so every rowid means the same event it did before.
    tx.execute(
        &format!("INSERT INTO event (id, {cols}) SELECT v.id, {values} FROM usage_event_v1 v ORDER BY v.id"),
        [],
    )?;
    tx.execute_batch(schema::INDEXES)?;
    schema::create_view(&tx)?;
    before_check(&tx)?;
    check_same_events(&tx, "usage_event_v1")?;
    tx.execute("DROP TABLE usage_event_v1", [])?;
    store::rebuild_rollup(&tx)?;
    tx.pragma_update(None, "user_version", schema::STORAGE_VERSION)?;
    tx.commit()
}

/// Prove the `usage_event` view holds exactly `table`'s rows: equal counts and
/// nothing in either that the other lacks, on every column. Ids are unique, so
/// this is equality of the two tables, not just of their distinct rows.
fn check_same_events(conn: &Connection, table: &str) -> rusqlite::Result<()> {
    let cols = schema::view_columns();
    let (before, after, missing, extra): (i64, i64, i64, i64) = conn.query_row(
        &format!(
            "SELECT (SELECT COUNT(*) FROM {table}),
                    (SELECT COUNT(*) FROM event),
                    (SELECT COUNT(*) FROM (SELECT {cols} FROM {table} EXCEPT SELECT {cols} FROM usage_event)),
                    (SELECT COUNT(*) FROM (SELECT {cols} FROM usage_event EXCEPT SELECT {cols} FROM {table}))"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if before == after && missing == 0 && extra == 0 {
        return Ok(());
    }
    Err(rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_ABORT),
        Some(format!(
            "storage upgrade stopped, nothing changed: {before} events before, {after} after, \
             {missing} missing, {extra} unexpected"
        )),
    ))
}

/// Shrink the file once its layout is v2: a migration frees the old table's
/// pages, and SQLite only gives them back to the disk in a `VACUUM`. The same
/// `VACUUM` switches on incremental vacuum, which `Store::checkpoint` uses from
/// then on, so this runs once per database (a new one starts incremental). A
/// failure, such as a full disk, leaves an intact database that is simply not
/// smaller yet; the next launch tries again.
pub(crate) fn compact(conn: &Connection) {
    let mode: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0)).unwrap_or(2);
    if mode == 2 {
        return;
    }
    let truncate = |conn: &Connection| conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    let _ = truncate(conn);
    let result = conn
        .pragma_update(None, "auto_vacuum", "INCREMENTAL")
        .and_then(|_| conn.execute_batch("VACUUM"));
    if let Err(e) = result {
        eprintln!("tokentrail: compacting the database failed (it is intact; retrying next launch): {e}");
    }
    // In WAL mode the vacuumed pages pass through the WAL; fold them back.
    let _ = truncate(conn);
}

/// TokenTrail 1 databases for tests, built from TT1's real schema.
#[cfg(test)]
pub(crate) mod tt1 {
    use rusqlite::{params, Connection};
    use std::path::Path;

    /// TT1's schema, exactly as a real `usage.db` has it.
    pub const SCHEMA: &str = include_str!("../fixtures/tt1_schema.sql");

    /// A new TT1 database at `path` (`:memory:` works), with its accounting
    /// already at v1 as any current TT1 leaves it.
    pub fn database(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO ingest_state(source, path, watermark) VALUES ('accounting_version', '', 1)",
            [],
        )
        .unwrap();
        conn
    }

    /// One event the way TT1 stored it.
    #[allow(clippy::too_many_arguments)]
    pub fn event(
        conn: &Connection,
        source: &str,
        id: &str,
        ts: i64,
        model: Option<&str>,
        project: Option<&str>,
        session: Option<&str>,
        input: i64,
        cost: Option<f64>,
    ) {
        conn.execute(
            "INSERT INTO usage_event (source, source_event_id, ts, model, project, session_id, input_tokens,
                                      output_tokens, cache_read_tokens, cost_usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7 / 2, ?7 * 3, ?8)",
            params![source, id, ts, model, project, session, input, cost],
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::Layout;
    use crate::store::Store;
    use rusqlite::types::Value;

    fn rows(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
        let cols = schema::view_columns();
        let mut st = conn.prepare(&format!("SELECT {cols} FROM {table} ORDER BY id")).unwrap();
        let n = st.column_count();
        st.query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect::<Result<Vec<_>, _>>())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every shape a TT1 row comes in: NULL and empty strings, every optional
    /// column, an event before 1970, one string in several columns.
    fn fill(conn: &Connection) {
        let h = 1_700_000_000_000;
        tt1::event(conn, "claude_code", "msg_1:req_1", h, Some("claude-opus-5"), Some("/w/a"), Some("s1"), 100, Some(0.5));
        tt1::event(conn, "claude_code", "msg_2:req_2", h + 60_000, Some("claude-opus-5"), Some("/w/a"), Some("s1"), 7, None);
        tt1::event(conn, "codex", "c:1", h + 3_600_000, Some("gpt-5"), Some(""), None, 3, Some(0.0));
        tt1::event(conn, "codex", "c:2", -5, None, None, Some(""), 0, None);
        conn.execute(
            "INSERT INTO usage_event (source, source_event_id, ts, session_id, project, provider, provider_name, model,
                 input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens,
                 cache_write_1h_tokens, duration_ms, ttft_ms, is_subagent, cost_usd, estimated, purpose, outcome,
                 workspace, subagent_id, mode)
             VALUES ('wackcode', 'w-1', 1700000100000, 'chat-1', '/w/b', 'openrouter', 'OpenRouter', 'gpt-5',
                 1, 2, 3, 4, 5, 6, 700, 80, 1, 0.125, 0, 'title', 'completed', '/w/a', 'chat-1/a1', 'code')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO usage_event (source, source_event_id, ts, model, output_tokens, estimated)
             VALUES ('wackchatter', 'gen-1', 1700000200000, 'deepseek-flash', 40, 1)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn a_tt1_database_migrates_row_for_row() {
        let dir = std::env::temp_dir().join(format!("tt-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.db");
        let before = {
            let conn = tt1::database(&path);
            fill(&conn);
            conn.execute("INSERT INTO model_alias (alias, canonical) VALUES ('gpt-5', 'GPT Five')", []).unwrap();
            rows(&conn, "usage_event")
        };
        assert_eq!(before.len(), 6);

        let store = Store::open(&path).unwrap();
        store.with_writer(|conn| {
            assert_eq!(schema::layout(conn).unwrap(), Layout::V2);
            let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
            assert_eq!(version, schema::STORAGE_VERSION);
            assert_eq!(rows(conn, "usage_event"), before, "every row, every column");
            let leftovers: i64 = conn
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%\\_v1' ESCAPE '\\'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(leftovers, 0);
            let incremental: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0)).unwrap();
            assert_eq!(incremental, 2, "compacted, and incremental from now on");
            let alias: String = conn
                .query_row("SELECT canonical FROM model_alias WHERE alias = 'gpt-5'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(alias, "GPT Five", "user tables are untouched");
        });
        crate::store::assert_rollup_exact(&store);
        drop(store);

        // Opening again changes nothing.
        let store = Store::open(&path).unwrap();
        store.with_writer(|conn| assert_eq!(rows(conn, "usage_event"), before));
        crate::store::assert_rollup_exact(&store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_check_changes_nothing() {
        let conn = tt1::database(std::path::Path::new(":memory:"));
        fill(&conn);
        let before = rows(&conn, "usage_event");
        let schema_before: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();

        let err = migrate_v2_checked(&conn, &|c| {
            c.execute("UPDATE event SET input_tokens = input_tokens + 1 WHERE id = (SELECT MIN(id) FROM event)", [])
                .map(|_| ())
        })
        .unwrap_err();
        assert!(err.to_string().contains("1 missing, 1 unexpected"), "{err}");

        assert_eq!(schema::layout(&conn).unwrap(), Layout::Legacy);
        assert_eq!(rows(&conn, "usage_event"), before);
        let schema_after: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(schema_after, schema_before, "TT1's tables, indexes and rollup triggers all back");
    }

    #[test]
    fn a_tt1_database_shrinks() {
        let dir = std::env::temp_dir().join(format!("tt-shrink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.db");
        {
            let conn = tt1::database(&path);
            let tx = conn.unchecked_transaction().unwrap();
            for i in 0..4000 {
                tt1::event(
                    &tx,
                    "claude_code",
                    &format!("msg_{i:06}:req_011CdHGMUs6n1cxYkccG5ePf"),
                    1_700_000_000_000 + i * 60_000,
                    Some("claude-opus-5"),
                    Some("/Users/someone/Documents/GitHub/some-project"),
                    Some(&format!("0f3a9c2e-1b7d-4e55-9a10-{:012}", i / 50)),
                    1000 + i,
                    Some(0.01),
                );
            }
            tx.commit().unwrap();
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        }
        let size = |p: &std::path::Path| std::fs::metadata(p).unwrap().len();
        let before = size(&path);
        drop(Store::open(&path).unwrap());
        let after = size(&path);
        assert!(after * 10 < before * 6, "at least 40% smaller: {before} bytes before, {after} after");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
