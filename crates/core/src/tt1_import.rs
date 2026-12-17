//! Taking over TokenTrail 1's history.
//!
//! TT1 keeps everything in `<data dir>/TokenTrail/usage.db`, and that file is
//! the only record of usage the harnesses have since deleted (Claude Code
//! prunes old transcripts, Vibe keeps two journal segments). TT2 keeps its own
//! database beside it and never writes to TT1's: the legacy app stays usable,
//! and its file stays a backup of everything TT2 was built from.
//!
//! Two ways in:
//! - [`import_tt1`] on first launch: SQLite's online backup API copies TT1's
//!   database page by page into a temporary file, a consistent snapshot even
//!   while TT1 is running and with its WAL folded in. The copy then goes through
//!   `Store::open` (TT2's migrations) and is renamed into place. Everything
//!   comes along: events, read cursors, aliases, hidden models, project
//!   colours, stacks, identities and ignore rules, WackChatter provenance.
//! - [`merge_from_tt1`] any time after: adds the events TT2 does not have yet.
//!   It never overwrites a row TT2 already holds (TT2's own collectors are the
//!   authority for what they have read) and never copies TT1's read cursors (a
//!   cursor ahead of TT2's own data would skip files TT2 never stored).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use crate::store::{Store, ACCOUNTING_VERSION};

/// TokenTrail's folder in the platform data directory (`~/Library/Application
/// Support/TokenTrail` on macOS, `%APPDATA%\TokenTrail` on Windows), shared by
/// TT1 and TT2.
pub fn data_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("TokenTrail"))
}

/// TT2's database in `dir`. Development builds keep their own file so they can
/// never damage the history a release build collected.
pub fn tt2_db_path(dir: &Path, dev: bool) -> PathBuf {
    dir.join(if dev { "tokentrail2-dev.db" } else { "tokentrail2.db" })
}

/// TT1's database, if this machine has one. TT1 moved its folder once (from the
/// bundle identifier to `TokenTrail`), so the older spelling is checked too.
pub fn find_tt1() -> Option<PathBuf> {
    let base = dirs::data_dir()?;
    [base.join("TokenTrail/usage.db"), base.join("com.tokentrail.app/usage.db")]
        .into_iter()
        .find(|p| p.is_file())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub events: i64,
}

/// Copy TT1's database at `tt1` into a new TT2 database at `tt2`, which must
/// not exist yet. On any error nothing is left at `tt2`.
pub fn import_tt1(tt1: &Path, tt2: &Path) -> Result<ImportReport, String> {
    if tt2.exists() {
        return Err(format!("{} already exists", tt2.display()));
    }
    let tmp = tt2.with_extension("db.importing");
    remove_db_files(&tmp);
    let result = copy_and_migrate(tt1, &tmp);
    match result {
        Ok(report) => {
            std::fs::rename(&tmp, tt2).map_err(|e| format!("move import into place: {e}"))?;
            Ok(report)
        }
        Err(e) => {
            remove_db_files(&tmp);
            Err(e)
        }
    }
}

fn copy_and_migrate(tt1: &Path, tmp: &Path) -> Result<ImportReport, String> {
    if let Some(parent) = tmp.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create data folder: {e}"))?;
    }
    {
        let src = open_tt1(tt1)?;
        src.backup(rusqlite::MAIN_DB, tmp, None)
            .map_err(|e| format!("copy TokenTrail 1 database: {e}"))?;
    }
    // TT2's migrations on the copy; then its WAL is folded back in so the
    // single file can be renamed into place on its own.
    let store = Store::open(tmp).map_err(|e| format!("open imported database: {e}"))?;
    let events: i64 = store.with_writer(|c| {
        c.query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
    })
    .map_err(|e| e.to_string())?;
    store.set_watermark("tt1_imported_at", now_ms());
    store.set_watermark("tt1_imported_events", events);
    store.checkpoint();
    drop(store);
    // Closing the last connection normally deletes the WAL; a leftover one is
    // empty after the TRUNCATE checkpoint, and the -shm is only an index.
    let _ = std::fs::remove_file(sidecar(tmp, "-wal"));
    let _ = std::fs::remove_file(sidecar(tmp, "-shm"));
    Ok(ImportReport { events })
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MergeReport {
    /// Events TT1 had that TT2 did not.
    pub events: usize,
}

/// Add every event in TT1's database at `tt1` that `store` lacks. Safe to run
/// any number of times: a second run adds nothing.
pub fn merge_from_tt1(store: &Store, tt1: &Path) -> Result<MergeReport, String> {
    // Refuse a database from before TT1's accounting normalisation: its token
    // buckets are shaped differently, and merging would mix the two shapes.
    {
        let src = open_tt1(tt1)?;
        let version: i64 = src
            .query_row(
                "SELECT watermark FROM ingest_state WHERE source='accounting_version' AND path=''",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let has_rows: bool = src
            .query_row("SELECT EXISTS(SELECT 1 FROM usage_event)", [], |r| r.get(0))
            .unwrap_or(false);
        if has_rows && version < ACCOUNTING_VERSION {
            return Err("Open TokenTrail 1 once so it can update its database, then merge again.".into());
        }
    }
    let uri = format!("file:{}?mode=ro", uri_path(tt1));
    let events = store
        .with_writer(|conn| -> rusqlite::Result<usize> {
            conn.execute("ATTACH DATABASE ?1 AS tt1", [&uri])?;
            let result = merge_attached(conn);
            let _ = conn.execute("DETACH DATABASE tt1", []);
            result
        })
        .map_err(|e| format!("merge from TokenTrail 1: {e}"))?;
    if events > 0 {
        // New folders join their projects, as they would on ingest.
        store.ensure_project_aliases().map_err(|e| e.to_string())?;
        store.bump_generation();
    }
    Ok(MergeReport { events })
}

const EVENT_COLUMNS: &str = "source, source_event_id, ts, session_id, project, provider, provider_name, \
     model, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens, \
     cache_write_1h_tokens, duration_ms, ttft_ms, is_subagent, cost_usd, estimated, purpose, outcome, \
     workspace, subagent_id, mode";

fn merge_attached(conn: &Connection) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    // DO NOTHING on conflict: a row TT2 holds came from its own collectors.
    let events = tx.execute(
        &format!(
            "INSERT INTO main.usage_event ({EVENT_COLUMNS})
             SELECT {EVENT_COLUMNS} FROM tt1.usage_event WHERE true
             ON CONFLICT(source, source_event_id) DO NOTHING"
        ),
        [],
    )?;
    // WackChatter's delivery records travel with its events.
    tx.execute(
        "INSERT INTO main.wackchatter_provenance (event_id, rank)
         SELECT event_id, rank FROM tt1.wackchatter_provenance WHERE true
         ON CONFLICT(event_id) DO NOTHING",
        [],
    )?;
    tx.execute(
        "INSERT INTO main.wackchatter_membership (event_id, library_id, session_id, character_id, rank)
         SELECT event_id, library_id, session_id, character_id, rank FROM tt1.wackchatter_membership WHERE true
         ON CONFLICT DO NOTHING",
        [],
    )?;
    tx.execute(
        "INSERT INTO main.wackchatter_library (path, library_id)
         SELECT path, library_id FROM tt1.wackchatter_library WHERE true
         ON CONFLICT(path) DO NOTHING",
        [],
    )?;
    tx.commit()?;
    Ok(events)
}

/// TT1's database, strictly read-only. No `immutable=1` fallback (which
/// `store::open_readonly` uses for harness files): it ignores the WAL, and
/// TT1's WAL can hold weeks of recent history.
fn open_tt1(path: &Path) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("open TokenTrail 1 database: {e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    // Fail now, not halfway through a copy, if it is not a TT1 database.
    conn.query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get::<_, i64>(0))
        .map_err(|e| format!("read TokenTrail 1 database: {e}"))?;
    Ok(conn)
}

/// A path as a `file:` URI path: percent-encode what a URI would misread.
fn uri_path(path: &Path) -> String {
    let mut out = String::new();
    for b in path.to_string_lossy().bytes() {
        match b {
            b'%' | b'?' | b'#' | b' ' => out.push_str(&format!("%{b:02X}")),
            b'\\' => out.push('/'),
            _ => out.push(b as char),
        }
    }
    // Windows drive paths need a leading slash: file:/C:/…
    if !out.starts_with('/') {
        out.insert(0, '/');
    }
    out
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut s = db.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn remove_db_files(db: &Path) {
    let _ = std::fs::remove_file(db);
    let _ = std::fs::remove_file(sidecar(db, "-wal"));
    let _ = std::fs::remove_file(sidecar(db, "-shm"));
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::test_home;
    use crate::models::{Source, UsageEvent};

    fn event(id: &str, ts: i64, model: &str, project: &str, tokens: i64) -> UsageEvent {
        UsageEvent {
            source: Source::ClaudeCode,
            source_event_id: id.into(),
            ts,
            session_id: Some("s1".into()),
            project: Some(project.into()),
            provider: Some("anthropic".into()),
            provider_name: None,
            model: Some(model.into()),
            input_tokens: tokens,
            output_tokens: tokens / 2,
            reasoning_tokens: None,
            cache_read_tokens: tokens * 3,
            cache_write_tokens: 7,
            cache_write_1h_tokens: Some(3),
            duration_ms: Some(1200),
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

    /// Everything a reader could tell two stores apart by.
    fn fingerprint(c: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        for sql in [
            "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens),
                    SUM(cache_write_tokens), printf('%.9f', SUM(cost_usd)) FROM usage_event",
            "SELECT group_concat(source_event_id || ':' || ts || ':' || model, ',') FROM
                (SELECT * FROM usage_event ORDER BY source, source_event_id)",
            "SELECT group_concat(alias || '>' || canonical, ',') FROM model_alias",
            "SELECT group_concat(name, ',') FROM hidden_model",
            "SELECT group_concat(project || '=' || color, ',') FROM project_color",
            "SELECT COUNT(*), SUM(n), SUM(input_tokens) FROM usage_rollup",
        ] {
            let row: String = c
                .query_row(sql, [], |r| {
                    let n = r.as_ref().column_count();
                    let mut parts = Vec::new();
                    for i in 0..n {
                        let v: rusqlite::types::Value = r.get(i)?;
                        parts.push(format!("{v:?}"));
                    }
                    Ok(parts.join("|"))
                })
                .unwrap();
            out.push(row);
        }
        out
    }

    fn tt1_fixture(home: &Path) -> PathBuf {
        // TT1's store is this same code before TT2 touched it, so a store
        // opened here is a TT1-shaped database.
        let path = home.join("TokenTrail/usage.db");
        let tt1 = Store::open(&path).unwrap();
        tt1.insert_events(&[
            event("a", 1_700_000_000_000, "claude-opus-5", "/tmp/tt-proj-a", 100),
            event("b", 1_700_000_360_000, "claude-sonnet-5", "/tmp/tt-proj-a", 50),
            event("c", 1_700_086_400_000, "claude-opus-5", "/tmp/tt-proj-b", 10),
        ])
        .unwrap();
        tt1.rename_model("claude-sonnet-5", "Sonnet Five").unwrap();
        tt1.hide_models(&["claude-opus-5".into()]).unwrap();
        tt1.set_project_color("/tmp/tt-proj-a", "#ff00aa").unwrap();
        tt1.set_watermark("pricing_fingerprint", 42);
        // Left open on purpose: the import must copy a live database, WAL and all.
        std::mem::forget(tt1);
        path
    }

    #[test]
    fn import_copies_everything_and_never_touches_tt1() {
        let home = test_home("tt1-import");
        let tt1 = tt1_fixture(&home);
        let before = std::fs::read(&tt1).unwrap();
        let tt2 = tt2_db_path(&home.join("TokenTrail"), true);

        let report = import_tt1(&tt1, &tt2).unwrap();
        assert_eq!(report.events, 3);
        assert!(tt2.is_file());
        assert!(!tt2.with_extension("db.importing").exists());

        let a = open_tt1(&tt1).unwrap();
        let b = Store::open(&tt2).unwrap();
        b.with_writer(|c| assert_eq!(fingerprint(&a), fingerprint(c)));
        assert_eq!(b.get_watermark("tt1_imported_events"), 3);
        assert_eq!(b.get_watermark("pricing_fingerprint"), 42);
        assert_eq!(std::fs::read(&tt1).unwrap(), before, "TT1's file is never written");
        // A second import refuses rather than clobbering TT2's own history.
        assert!(import_tt1(&tt1, &tt2).is_err());
    }

    #[test]
    fn merge_adds_only_what_is_missing_and_is_idempotent() {
        let home = test_home("tt1-merge");
        let tt1_path = tt1_fixture(&home);
        let tt2 = Store::open(&home.join("TokenTrail/tokentrail2-dev.db")).unwrap();
        // TT2 already holds "a" from its own collector, with different counts.
        let mut own = event("a", 1_700_000_000_000, "claude-opus-5", "/tmp/tt-proj-a", 999);
        own.output_tokens = 1;
        tt2.insert_events(&[own]).unwrap();
        let generation = tt2.generation();

        let first = merge_from_tt1(&tt2, &tt1_path).unwrap();
        assert_eq!(first.events, 2, "b and c are new; a is TT2's own");
        assert_ne!(tt2.generation(), generation, "the UI hears about the merge");
        let kept: i64 = tt2.with_writer(|c| {
            c.query_row("SELECT input_tokens FROM usage_event WHERE source_event_id='a'", [], |r| r.get(0))
        })
        .unwrap();
        assert_eq!(kept, 999, "a row TT2 holds is never overwritten");

        let after_first = tt2.with_writer(fingerprint);
        let second = merge_from_tt1(&tt2, &tt1_path).unwrap();
        assert_eq!(second, MergeReport { events: 0 });
        assert_eq!(tt2.with_writer(fingerprint), after_first);
        // Cursors stay TT2's own.
        assert_eq!(tt2.get_watermark("pricing_fingerprint"), 0);
    }

    #[test]
    fn uri_paths_escape_what_a_uri_would_misread() {
        assert_eq!(uri_path(Path::new("/a b/c?#%.db")), "/a%20b/c%3F%23%25.db");
        assert_eq!(uri_path(Path::new(r"C:\Users\x\usage.db")), "/C:/Users/x/usage.db");
    }
}
