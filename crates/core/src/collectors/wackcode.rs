//! Purpose-built, usage-only WackCode ledger. Never open conversation files.
//!
//! Both WackCode generations write the same v1 contract (`docs/wackcode-usage-v1.md`): 2.x
//! (Tauri and React) and 3.0 (the native Rust remake) share its record shape byte for byte.
//! The app's bundle decides where it writes: a release build of either generation writes
//! `com.wackcode.desktop`, and a dev build `com.wackcode.desktop.dev`, which is every 3.0
//! build so far. Both folders are read, each file on its own cursor, and every writer names
//! its own file, so a record lives in one folder only; identity is still `(wackcode, id)`.
use super::walk_depth_ext;
use crate::{
    models::{Source, UsageEvent},
    store::{Batch, Store},
};
use serde::Deserialize;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// The app folders that hold a ledger, with the name Settings shows for each.
const APPS: [(&str, &str); 2] = [
    ("com.wackcode.desktop", "WackCode"),
    ("com.wackcode.desktop.dev", "WackCode 3.0"),
];

/// Every ledger folder WackCode may write, release first, with its display name.
pub fn roots(home: &Path) -> Vec<(&'static str, PathBuf)> {
    APPS.iter()
        .map(|(bundle, name)| {
            let root = home.join("Library/Application Support").join(bundle).join("usage/v1");
            (*name, root)
        })
        .collect()
}
const MAX_BATCH: u64 = 4 * 1024 * 1024;
#[derive(Deserialize)]
struct Tokens {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
}
#[derive(Deserialize)]
struct Record {
    v: u32,
    id: String,
    ts: i64,
    duration_ms: i64,
    session_id: String,
    project: Option<String>,
    workspace: Option<String>,
    provider: String,
    #[serde(default)]
    provider_name: Option<String>,
    model: String,
    purpose: String,
    subagent_id: Option<String>,
    outcome: String,
    tokens: Option<Tokens>,
    /// Additive v1 field: the app mode that made the call. Absent on every
    /// record written before Chat mode shipped; those read as `code`.
    #[serde(default)]
    mode: Option<String>,
}
fn parse(line: &str) -> Result<Option<UsageEvent>, String> {
    let r: Record = serde_json::from_str(line).map_err(|_| "Malformed usage record.")?;
    if r.v != 1 {
        return Err(format!("Unsupported WackCode usage version {}.", r.v));
    }
    // Purposes and modes are additive in the contract: a value this build has
    // never heard of is stored as written, so a WackCode release that adds one
    // never stalls its ledger here. A record missing what makes it a call does.
    if r.id.is_empty()
        || r.session_id.is_empty()
        || r.model.is_empty()
        || r.provider.is_empty()
        || r.ts <= 0
        || r.duration_ms < 0
        || r.purpose.is_empty()
        || !["completed", "failed", "cancelled"].contains(&r.outcome.as_str())
        || r.mode.as_ref().is_some_and(|m| m.is_empty())
    {
        return Err("Invalid usage metadata.".into());
    }
    let Some(t) = r.tokens else { return Ok(None) };
    if [t.input, t.output, t.cache_read, t.cache_write]
        .iter()
        .any(|n| *n < 0 || *n > 9_007_199_254_740_991)
    {
        return Err("Invalid usage token counts.".into());
    }
    Ok(Some(UsageEvent {
        source: Source::WackCode,
        source_event_id: r.id,
        ts: r.ts,
        session_id: Some(r.session_id),
        project: r.project,
        provider: Some(r.provider),
        provider_name: r.provider_name,
        model: Some(r.model),
        input_tokens: t.input,
        output_tokens: t.output,
        reasoning_tokens: None,
        cache_read_tokens: t.cache_read,
        cache_write_tokens: t.cache_write,
        cache_write_1h_tokens: None,
        duration_ms: Some(r.duration_ms),
        ttft_ms: None,
        is_subagent: r.subagent_id.is_some(),
        estimated: false,
        purpose: Some(r.purpose),
        outcome: Some(r.outcome),
        workspace: r.workspace,
        subagent_id: r.subagent_id,
        mode: r.mode,
    }))
}

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let mut errors = Vec::new();
    let mut files = Vec::new();
    // A folder that is missing reads as empty: most machines have only one of them.
    for (name, root) in roots(home) {
        files.extend(walk_depth_ext(&root, 1, "jsonl").into_iter().map(|p| (name, p)));
    }
    if files.is_empty() {
        return Ok(0);
    }
    let processed = store.ingest(|b| {
        let offsets = b.offsets("wackcode");
        let boundaries = b.watermarks_prefix("wackcode:boundary:");
        let mut buf = Vec::new();
        for (name, path) in &files {
            if let Err(e) = collect_file(b, path, &offsets, &boundaries, &mut buf) {
                errors.push(format!("{name}: {e}"));
            }
        }
        Ok(())
    })?;
    if errors.is_empty() {
        Ok(processed)
    } else {
        Err(format!(
            "WackCode: {} segment(s) need attention. {}",
            errors.len(),
            errors[0]
        ))
    }
}
fn collect_file(
    b: &mut Batch<'_>,
    path: &Path,
    offsets: &HashMap<String, u64>,
    boundaries: &HashMap<String, i64>,
    bytes: &mut Vec<u8>,
) -> Result<(), String> {
    let mut file = File::open(path).map_err(|_| "Could not read usage segment.")?;
    let meta = file
        .metadata()
        .map_err(|_| "Could not inspect usage segment.")?;
    // File identity detects replacement even when the new file is longer than our cursor.
    #[cfg(unix)]
    let identity = format!("{}:{}", meta.dev(), meta.ino());
    #[cfg(not(unix))]
    let identity = format!("{:?}", meta.created().ok());
    let key = format!("{}:{identity}", path.display());
    let boundary_key = format!("wackcode:boundary:{key}");
    let stored_offset = offsets.get(&key).copied().unwrap_or(0);
    let stored_hash = boundaries.get(&boundary_key).copied().unwrap_or(0);
    let mut offset = stored_offset;
    let file_len = meta.len();
    if file_len < offset {
        offset = 0;
    }
    // Verify the bytes immediately before the cursor as well, for in-place rewrites.
    let mut hash_at_offset = None;
    if offset > 0 {
        let hash = boundary_hash(&mut file, offset)?;
        if stored_hash != hash {
            offset = 0;
        } else {
            hash_at_offset = Some(hash);
        }
    }
    let to_read = MAX_BATCH.min(file_len.saturating_sub(offset));
    if to_read == 0 {
        if offset != stored_offset {
            let stored = |e: rusqlite::Error| format!("Could not import WackCode usage: {e}");
            b.set_offset("wackcode", &key, offset).map_err(stored)?;
        }
        return Ok(());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| "Could not seek usage segment.")?;
    bytes.clear();
    bytes.reserve(to_read as usize);
    (&mut file)
        .take(to_read)
        .read_to_end(bytes)
        .map_err(|_| "Could not read usage segment.")?;
    let Some(end) = bytes.iter().rposition(|c| *c == b'\n') else {
        if bytes.len() as u64 == MAX_BATCH {
            return Err("Usage record exceeds the read limit.".into());
        }
        // Nothing complete past the cursor. A cursor reset by a rewrite still
        // has to be recorded, or the rewrite is detected again every pass.
        if offset != stored_offset {
            let stored = |e: rusqlite::Error| format!("Could not import WackCode usage: {e}");
            b.set_offset("wackcode", &key, offset).map_err(stored)?;
        }
        return Ok(());
    };
    let mut error = None;
    let mut consumed = 0;
    for line in bytes[..=end].split_inclusive(|c| *c == b'\n') {
        let parsed = std::str::from_utf8(line)
            .map_err(|_| "Invalid UTF-8 usage record.".to_string())
            .and_then(parse);
        match parsed {
            Ok(Some(event)) => b.push(event),
            Ok(None) => {}
            Err(e) => {
                error = Some(e);
                break;
            }
        }
        consumed += line.len() as u64;
    }
    let next = offset + consumed;
    // The cursor commits with the events it covers; a failed write replays safely,
    // since event IDs make ingestion idempotent.
    // Both are written only when they move, so an idle sync writes nothing.
    let stored = |e: rusqlite::Error| format!("Could not import WackCode usage: {e}");
    let hash = match hash_at_offset {
        Some(h) if next == offset => h,
        _ => boundary_hash(&mut file, next)?,
    };
    if hash != stored_hash {
        b.set_watermark(&boundary_key, hash).map_err(stored)?;
    }
    if next != stored_offset {
        b.set_offset("wackcode", &key, next).map_err(stored)?;
    }
    b.flush_if_full().map_err(stored)?;
    match error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
fn boundary_hash(file: &mut File, offset: u64) -> Result<i64, String> {
    let start = offset.saturating_sub(256);
    let len = (offset - start) as usize;
    file.seek(SeekFrom::Start(start))
        .map_err(|_| "Could not verify usage cursor.")?;
    let mut bytes = [0u8; 256];
    file.read_exact(&mut bytes[..len])
        .map_err(|_| "Could not verify usage cursor.")?;
    Ok(bytes[..len].iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    }) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{test_home, test_store};
    use std::{fs, io::Write};
    const FIXTURE: &str = include_str!("../../fixtures/wackcode_usage_v1.jsonl");
    /// Records as WackCode 3.0's writer lays them out: `connection-…` providers, `chat-…`
    /// sessions, `<chat>/<id>` sub-agents and a Chat-area call with no project.
    const V3_FIXTURE: &str = include_str!("../../fixtures/wackcode_usage_v1_v3.jsonl");
    /// One month folder in the release ledger (`dev: false`) or the dev ledger.
    fn month_dir(home: &Path, dev: bool) -> PathBuf {
        let dir = roots(home)[usize::from(dev)].1.join("2026-09");
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn setup(tag: &str) -> (PathBuf, Store, PathBuf) {
        let home = test_home(tag);
        let store = test_store(tag);
        let dir = month_dir(&home, false);
        (home, store, dir.join("a.jsonl"))
    }
    fn count(store: &Store) -> i64 {
        store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
            .unwrap()
    }
    #[test]
    fn producer_fixture_imports_once_and_breakdown_reconciles() {
        let (home, store, file) = setup("wackcode-fixture");
        fs::write(&file, FIXTURE).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 7);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(count(&store), 7);
        let rows = crate::aggregate::wackcode_detail(&store, 3650).unwrap().by_purpose;
        assert_eq!(rows.len(), 7);
        assert_eq!(rows.iter().map(|r| r.tokens).sum::<i64>(), 140);
        // The mode-stamped chat call keeps the 'chat' key; unmarked rows read as code.
        let detail = crate::aggregate::wackcode_detail(&store, 3650).unwrap();
        assert!(rows.iter().any(|r| r.purpose == "chat"));
        let mode = |n: &str| detail.by_mode.iter().find(|m| m.name == n).map(|m| (m.events, m.tokens));
        assert_eq!(mode("chat"), Some((1, 20)));
        assert_eq!(mode("code"), Some((6, 120)));
        // The provider split shows the display name from the ledger, not the raw id.
        assert_eq!(detail.by_provider.len(), 1);
        assert_eq!(detail.by_provider[0].name, "Fixture Provider");
        let children: i64 = store
            .read_conn()
            .query_row(
                "SELECT COUNT(*) FROM usage_event WHERE is_subagent=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(children, 2);
        store
            .read_conn()
            .execute("INSERT INTO hidden_model VALUES ('claude-sonnet-4-5')", [])
            .unwrap();
        assert!(crate::aggregate::wackcode_detail(&store, 3650).unwrap().by_purpose.is_empty());
    }
    /// A sync with nothing new writes nothing: neither cursor moves, so the WAL
    /// stays empty between real writes.
    #[test]
    fn an_idle_sync_writes_nothing() {
        let (home, store, file) = setup("wackcode-idle");
        fs::write(&file, FIXTURE).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 7);
        store.checkpoint();
        let wal = store.path().with_extension("db-wal");
        let wal_len = || fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len(), 0);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(wal_len(), 0, "an idle pass wrote to the database");
        // A half-written record past the cursor is still nothing to write.
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"{\"v\":1,")
            .unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(wal_len(), 0);
    }

    #[test]
    fn waits_for_tail_and_handles_replacement_truncation_and_many_writers() {
        let (home, store, file) = setup("wackcode-tail");
        let first = FIXTURE.lines().next().unwrap();
        fs::write(&file, &first[..first.len() / 2]).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        writeln!(f, "{}", &first[first.len() / 2..]).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        fs::write(&file, FIXTURE).unwrap();
        collect(&store, &home).unwrap();
        assert_eq!(count(&store), 7);
        fs::remove_file(&file).unwrap();
        fs::write(&file, FIXTURE).unwrap();
        fs::write(file.with_file_name("b.jsonl"), FIXTURE).unwrap();
        collect(&store, &home).unwrap();
        assert_eq!(count(&store), 7);
        fs::write(&file, format!("{first}\n")).unwrap();
        collect(&store, &home).unwrap();
        assert_eq!(count(&store), 7);
    }
    #[test]
    fn validates_versions_and_counts_and_excludes_unknown_usage() {
        let mut value: serde_json::Value =
            serde_json::from_str(FIXTURE.lines().next().unwrap()).unwrap();
        value["tokens"] = serde_json::Value::Null;
        assert!(parse(&value.to_string()).unwrap().is_none());
        value["v"] = 2.into();
        assert!(parse(&value.to_string()).unwrap_err().contains("version"));
        value["v"] = 1.into();
        value["tokens"] = serde_json::json!({"input":-1,"output":0,"cache_read":0,"cache_write":0});
        assert!(parse(&value.to_string()).is_err());
        value["tokens"] = serde_json::json!({"input":1,"output":0,"cache_read":0,"cache_write":0});
        // A record stamped chat mode parses. Modes are additive: one this build
        // has never heard of is stored as written, and only an empty one fails.
        value["mode"] = "chat".into();
        assert_eq!(parse(&value.to_string()).unwrap().unwrap().mode.as_deref(), Some("chat"));
        value["mode"] = "plan".into();
        assert_eq!(parse(&value.to_string()).unwrap().unwrap().mode.as_deref(), Some("plan"));
        value["mode"] = "".into();
        assert!(parse(&value.to_string()).is_err());
        // WackCode 3.0's step summaries are a purpose of their own; purposes are
        // additive too, so a newer one never stalls the ledger.
        value["mode"] = serde_json::Value::Null;
        value["purpose"] = "step_summary".into();
        assert_eq!(parse(&value.to_string()).unwrap().unwrap().purpose.as_deref(), Some("step_summary"));
        value["purpose"] = "plan_review".into();
        assert_eq!(parse(&value.to_string()).unwrap().unwrap().purpose.as_deref(), Some("plan_review"));
        value["purpose"] = "".into();
        assert!(parse(&value.to_string()).is_err());
        value["purpose"] = "chat".into();
        value["mode"] = serde_json::Value::Null;
        assert!(parse(&value.to_string()).unwrap().is_some());
        let (home, store, file) = setup("wackcode-invalid");
        fs::write(&file, "{broken}\n").unwrap();
        fs::write(file.with_file_name("b.jsonl"), FIXTURE).unwrap();
        assert!(collect(&store, &home).is_err());
        assert_eq!(count(&store), 7);
    }
    #[test]
    fn roots_are_the_release_and_dev_app_folders() {
        let home = Path::new("/Users/you");
        let support = home.join("Library/Application Support");
        assert_eq!(
            roots(home),
            [
                ("WackCode", support.join("com.wackcode.desktop/usage/v1")),
                ("WackCode 3.0", support.join("com.wackcode.desktop.dev/usage/v1")),
            ]
        );
    }
    #[test]
    fn reads_the_release_and_dev_ledgers_on_their_own_cursors() {
        let (home, store, release) = setup("wackcode-both");
        fs::write(&release, FIXTURE).unwrap();
        // 3.0 dev builds name their files by writer uuid like 2.x does.
        let dev = month_dir(&home, true).join("b.jsonl");
        fs::write(&dev, V3_FIXTURE).unwrap();
        // 7 from 2.x; 3 of the 4 3.0 records carry counts.
        assert_eq!(collect(&store, &home).unwrap(), 10);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(count(&store), 10);
        // A new 3.0 record is picked up alone; the release cursor stays where it was.
        let mut next: serde_json::Value =
            serde_json::from_str(V3_FIXTURE.lines().next().unwrap()).unwrap();
        next["id"] = "00000000-0000-4000-8000-000000000305".into();
        next["ts"] = (next["ts"].as_i64().unwrap() + 60_000).into();
        let mut f = fs::OpenOptions::new().append(true).open(&dev).unwrap();
        writeln!(f, "{next}").unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(count(&store), 11);
        // 3.0's sub-agent and Chat-area calls land like 2.x's.
        let detail = crate::aggregate::wackcode_detail(&store, 3650).unwrap();
        let chat_mode = detail.by_mode.iter().find(|m| m.name == "chat").unwrap();
        assert_eq!((chat_mode.events, chat_mode.tokens), (2, 56));
        let children: i64 = store
            .read_conn()
            .query_row(
                "SELECT COUNT(*) FROM usage_event WHERE subagent_id = 'chat-18ebfc16098b93e8/a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(children, 1);
        // Settings shows each folder as its own row under the one source.
        let rows: Vec<_> = crate::collectors::source_status(&home)
            .into_iter()
            .filter(|s| s.source == "wackcode")
            .map(|s| (s.display, s.found))
            .collect();
        assert_eq!(rows, [("WackCode".to_string(), true), ("WackCode 3.0".to_string(), true)]);
    }
    #[test]
    fn a_broken_dev_segment_holds_back_nothing_else_and_names_its_folder() {
        let (home, store, release) = setup("wackcode-dev-broken");
        fs::write(&release, FIXTURE).unwrap();
        let dev = month_dir(&home, true);
        fs::write(dev.join("a.jsonl"), "{broken}\n").unwrap();
        // The same record seen in both folders is still one call.
        fs::write(dev.join("b.jsonl"), FIXTURE.lines().next().unwrap().to_string() + "\n").unwrap();
        let err = collect(&store, &home).unwrap_err();
        assert!(err.contains("1 segment(s)"), "{err}");
        assert!(err.contains("WackCode 3.0: Malformed usage record."), "{err}");
        assert_eq!(count(&store), 7);
    }
    #[test]
    fn a_machine_with_only_the_dev_ledger_reads_it() {
        let home = test_home("wackcode-dev-only");
        let store = test_store("wackcode-dev-only");
        fs::write(month_dir(&home, true).join("a.jsonl"), V3_FIXTURE).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 3);
        let found: Vec<_> = crate::collectors::source_status(&home)
            .into_iter()
            .filter(|s| s.source == "wackcode")
            .map(|s| s.found)
            .collect();
        assert_eq!(found, [false, true]);
    }
    #[test]
    fn migration_is_idempotent_and_preserves_existing_rows() {
        // A database from before WackCode's columns existed: TokenTrail 1's
        // layout without them, holding one call.
        let home = test_home("wackcode-migration");
        let path = home.join("old.db");
        {
            let conn = crate::migrate::tt1::database(&path);
            for col in ["purpose", "outcome", "workspace", "subagent_id", "provider_name", "mode"] {
                conn.execute(&format!("ALTER TABLE usage_event DROP COLUMN {col}"), []).unwrap();
            }
            let e = parse(FIXTURE.lines().next().unwrap()).unwrap().unwrap();
            conn.execute(
                "INSERT INTO usage_event (source, source_event_id, ts, model, input_tokens, output_tokens)
                 VALUES ('wackcode', ?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![e.source_event_id, e.ts, e.model, e.input_tokens, e.output_tokens],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(count(&store), 1);
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(count(&store), 1);
        let purpose: Option<String> = store
            .read_conn()
            .query_row("SELECT purpose FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(purpose, None);
    }
}
