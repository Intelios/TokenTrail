//! Grok Build (formerly Cursor) runs one agent-host daemon whose DEBUG log,
//! `<home>/.grok/agent-host-daemon/daemon.log`, is the only place a model
//! call's measured tokens are retained: one `Setting token details for client
//! token ring` line per call, with the call's model and its input, output and
//! cache counts. Legacy Cursor installs kept the same daemon under
//! `~/.cursor-agents`; both roots are read into the one source.
//!
//! The usage line names no session. The lines around it do: a turn's routing
//! line (`Selected Agent Host turn runtime`, strict JSON) maps its generation
//! uuid to a conversation id, and the harness logs
//! `RunInference invocation=<generation uuid>-<step>-<suffix>` as each call of
//! the turn completes, immediately before that call's token line. The daemon
//! is single-threaded, so a token line is attributed to the most recent
//! invocation line; when that invocation is missing (a tail that started
//! after it) or its generation never mapped, the usage is still imported with
//! the session unknown, never guessed. A session's workspace comes from
//! `sessions/<id>/meta.json` alone; transcripts, session databases, auth
//! state and the IDE's own state are never read.
//!
//! Each call is one `executeToolStream` step, so a tool-calling turn produces
//! several token lines — one event each, keyed by origin, timestamp, model
//! and the raw token tuple.
use crate::collectors::jsonl::for_each_line;
use crate::collectors::{parse_ts_ms, reread_once};
use crate::models::{Source, UsageEvent};
use crate::store::{Batch, Store};
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The daemon homes that may hold a log, with the name Settings shows for
/// each: Grok Build first, then legacy Cursor's.
const DAEMONS: [(&str, &str, &str); 2] = [
    ("grok", "grok build", ".grok/agent-host-daemon"),
    ("cursor", "cursor", ".cursor-agents"),
];

pub fn roots(home: &Path) -> Vec<(&'static str, PathBuf)> {
    DAEMONS.iter().map(|(_, name, rel)| (*name, home.join(rel))).collect()
}

/// Bump FORMAT whenever what this collector stores changes; see
/// `collectors::reread_once`.
const FORMAT: i64 = 1;

/// The lines a pass acts on: every line that carries routing, invocation or
/// usage. Everything else (steps, tool plumbing, storage chatter) is skipped
/// unparsed.
const WANTED: &[&str] = &[
    "Selected Agent Host turn runtime",
    "Turn terminal blob reads",
    "RunInference invocation=",
    "Setting token details for client token ring",
];

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let mut files = Vec::new();
    for (origin, _, rel) in DAEMONS {
        let log = home.join(rel).join("daemon.log");
        if log.is_file() {
            files.push((origin, home.join(rel), log));
        }
    }
    if files.is_empty() {
        return Ok(0);
    }
    let mut errors = Vec::new();
    let processed = store.ingest(|b| {
        reread_once(b, "grok_build", FORMAT, "grok_build")?;
        let offsets = b.offsets("grok_build");
        let boundaries = b.watermarks_prefix("grok_build:boundary:");
        for (origin, daemon_home, log) in &files {
            if let Err(e) = collect_file(b, origin, daemon_home, log, &offsets, &boundaries) {
                errors.push(e);
            }
        }
        Ok(())
    })?;
    if errors.is_empty() {
        Ok(processed)
    } else {
        Err(format!("Grok Build: {errors:?}"))
    }
}

/// One daemon's log, from its stored cursor. The correlation context the
/// cursor depends on is rebuilt by scanning the lines just before it.
fn collect_file(
    b: &mut Batch<'_>,
    origin: &str,
    daemon_home: &Path,
    path: &Path,
    offsets: &HashMap<String, u64>,
    boundaries: &HashMap<String, i64>,
) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    // File identity detects rotation even when the new log is longer than our cursor.
    #[cfg(unix)]
    let identity = format!("{}:{}", meta.dev(), meta.ino());
    #[cfg(not(unix))]
    let identity = format!("{:?}", meta.created().ok());
    let key = format!("{}:{identity}", path.display());
    let boundary_key = format!("grok_build:boundary:{key}");
    let stored_offset = offsets.get(&key).copied().unwrap_or(0);
    let stored_hash = boundaries.get(&boundary_key).copied().unwrap_or(0);
    let mut offset = stored_offset;
    if meta.len() < offset {
        offset = 0;
    }
    if offset > 0 && boundary_hash(path, offset)? != stored_hash {
        offset = 0;
    }

    // The context lines of a call in flight when the last sync ended were
    // consumed with it; scan the window just before the cursor for them once,
    // the same state machine without emitting.
    let mut corr = Correlation::default();
    if offset > 0 {
        let start = offset.saturating_sub(HEAD_SCAN_CAP);
        let mut first = start > 0;
        crate::collectors::jsonl::lines_between(path, start, offset, WANTED, |line, _| {
            if std::mem::take(&mut first) {
                return Ok(());
            }
            corr.feed(line);
            Ok(())
        })?;
    }

    let mut projects = Projects::new(daemon_home);
    let end = for_each_line(path, offset, WANTED, |line, _| {
        if let Some(event) = corr.feed(line).and_then(|usage| usage.event(origin, &mut projects)) {
            b.push(event);
        }
        b.flush_if_full().map_err(|e| format!("grok_build insert: {e}"))
    })?;
    let stored = |e: rusqlite::Error| format!("grok_build cursor: {e}");
    if end != offset {
        let hash = boundary_hash(path, end)?;
        if hash != stored_hash {
            b.set_watermark(&boundary_key, hash).map_err(stored)?;
        }
        b.set_offset("grok_build", &key, end).map_err(stored)?;
    } else if offset != stored_offset {
        // A rotation reset the cursor; record it or the rewrite is detected again every pass.
        b.set_offset("grok_build", &key, offset).map_err(stored)?;
    }
    Ok(())
}

/// How far before a cursor the correlation window reaches. A turn's routing
/// and invocation lines sit within a few kilobytes of its token lines, so 4
/// MiB covers turns of any length at a bounded cost.
const HEAD_SCAN_CAP: u64 = 4 * 1024 * 1024;

/// FNV-1a of the 256 bytes before `offset`, matching a replacement or
/// in-place rewrite of the log even when it only grows.
fn boundary_hash(path: &Path, offset: u64) -> Result<i64, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let start = offset.saturating_sub(256);
    let len = (offset - start) as usize;
    file.seek(SeekFrom::Start(start)).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut bytes = [0u8; 256];
    file.read_exact(&mut bytes[..len]).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(bytes[..len].iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    }) as i64)
}

/// What one pass knows about the calls in flight: which generation belongs to
/// which conversation, and the invocation whose usage the next token line
/// reports.
#[derive(Default)]
struct Correlation {
    generation_session: HashMap<String, String>,
    pending: Option<String>,
}

impl Correlation {
    /// Feed one log line; a token-details line comes back ready to become an
    /// event. One line consumed: the invocation it reports is spent. A token
    /// line with no invocation before it (rotated context, or a call the
    /// daemon never logged) is still imported, unattributed.
    fn feed(&mut self, line: &str) -> Option<UsageLine> {
        if let Some(at) = line.find("RunInference invocation=") {
            let rest = &line[at + "RunInference invocation=".len()..];
            if let Some(gen) = generation_of(rest) {
                self.pending = Some(gen);
            }
            return None;
        }
        if line.contains("Setting token details for client token ring") {
            let generation = self.pending.take();
            let mut usage = parse_usage_line(line)?;
            usage.session = generation.and_then(|g| self.generation_session.get(&g).cloned());
            return Some(usage);
        }
        if line.contains("Selected Agent Host turn runtime") || line.contains("Turn terminal blob reads") {
            let start = line.find('{').unwrap_or(line.len());
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line[start..]) {
                // The routing line writes conversationId/generationUUID; the
                // terminal blob line writes the same pair as sessionId/turnId.
                let session = v["conversationId"].as_str().or_else(|| v["sessionId"].as_str());
                let generation = v["generationUUID"].as_str().or_else(|| v["turnId"].as_str());
                if let (Some(gen), Some(sid)) = (generation, session) {
                    if !gen.is_empty() && !sid.is_empty() {
                        self.generation_session.insert(gen.to_string(), sid.to_string());
                    }
                }
            }
        }
        None
    }
}

/// `<generation uuid>-<step>-<suffix>` -> the generation uuid. The harness
/// suffixes a plain uuid with a step counter and a short random id, so the
/// first 36 chars of a uuid-looking start are the generation.
fn generation_of(invocation: &str) -> Option<String> {
    let end = invocation
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(invocation.len());
    let id = &invocation[..end];
    if id.len() > 36 && id.as_bytes()[8] == b'-' && id.as_bytes()[13] == b'-' {
        Some(id[..36].to_string())
    } else {
        None
    }
}

/// A `Setting token details` line's usage. The trailing `meta={...}` object
/// is JavaScript console notation — `key: value` with quoted strings — not
/// JSON, so it is scanned key by key rather than parsed.
struct UsageLine {
    ts: i64,
    model: Option<String>,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    session: Option<String>,
}

fn parse_usage_line(line: &str) -> Option<UsageLine> {
    let ts_end = line.find('Z').map(|i| i + 1)?;
    if ts_end > 64 {
        return None;
    }
    let ts = parse_ts_ms(&line[..ts_end])?;
    let meta = line[line.find("meta=").map(|i| i + 5)?..].trim();
    let count = |key: &str| js_meta_value(meta, key).and_then(|v| v.parse::<i64>().ok());
    let (input, output, cr, cw) = (
        count("inputTokens")?,
        count("outputTokens")?,
        count("cacheReadTokens")?,
        count("cacheWriteTokens")?,
    );
    // The gauges (usedTokens, maxTokens) describe the context window, not usage.
    if input < 0 || output < 0 || cr < 0 || cw < 0 || input + output + cr + cw == 0 {
        return None;
    }
    let model = js_meta_value(meta, "modelName").map(|v| v.trim_matches('"').to_string()).filter(|m| !m.is_empty());
    Some(UsageLine { ts, model, input, output, cache_read: cr, cache_write: cw, session: None })
}

/// The raw value text of `key` in the console-notation meta object: after
/// `key:` (or `"key":`) and before the next `,` at the same depth. Values the
/// usage record reads are scalars, so no nesting is involved.
fn js_meta_value<'a>(meta: &'a str, key: &str) -> Option<&'a str> {
    for needle in [format!("{key}: "), format!("\"{key}\": "), format!("{key}:")] {
        if let Some(at) = meta.find(&needle) {
            let rest = &meta[at + needle.len()..];
            if let Some(quoted) = rest.strip_prefix('"') {
                let end = quoted.find('"').map(|i| i + 2).unwrap_or(rest.len());
                return Some(&rest[..end]);
            }
            let end = rest.find([',', '}']).unwrap_or(rest.len());
            return Some(rest[..end].trim());
        }
    }
    None
}

impl UsageLine {
    fn event(self, origin: &str, projects: &mut Projects<'_>) -> Option<UsageEvent> {
        let session = self.session;
        let project = session.as_deref().and_then(|sid| projects.workspace(sid));
        // Identity keys on the raw provider tuple — never the normalized
        // counts — so re-reading the same history upserts in place, and it
        // does not change when session correlation improves later.
        let source_event_id = format!(
            "{}:{}:{}:{}:{}:{}:{}",
            origin,
            self.ts,
            self.model.as_deref().unwrap_or(""),
            self.input,
            self.output,
            self.cache_read,
            self.cache_write
        );
        Some(UsageEvent {
            source: Source::GrokBuild,
            source_event_id,
            ts: self.ts,
            session_id: session,
            project,
            provider: None,
            provider_name: None,
            model: self.model,
            // The harness's cache-read share divides cache reads by
            // inputTokens: the input total includes both cache buckets.
            input_tokens: (self.input - self.cache_read - self.cache_write).max(0),
            output_tokens: self.output,
            reasoning_tokens: None,
            cache_read_tokens: self.cache_read,
            cache_write_tokens: self.cache_write,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            // The harness reports the provider's counts; nothing is guessed.
            estimated: false,
            purpose: None, outcome: None, workspace: None, subagent_id: None, mode: None,
        })
    }
}

/// Session workspaces, looked up in `sessions/<id>/meta.json` the first time
/// a pass attributes a call to that session. Only `workspacePaths` is read;
/// the first path is the project's root.
struct Projects<'a> {
    daemon_home: &'a Path,
    cache: HashMap<String, Option<String>>,
}

impl<'a> Projects<'a> {
    fn new(daemon_home: &'a Path) -> Self {
        Projects { daemon_home, cache: HashMap::new() }
    }

    fn workspace(&mut self, session: &str) -> Option<String> {
        self.cache
            .entry(session.to_string())
            .or_insert_with(|| {
                // A session id is a uuid; the characters check is a guard, not parsing.
                if !session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                    return None;
                }
                let meta = self.daemon_home.join("sessions").join(session).join("meta.json");
                let text = std::fs::read_to_string(meta).ok()?;
                serde_json::from_str::<serde_json::Value>(&text).ok()?["workspacePaths"]
                    .as_array()?
                    .first()?
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
            })
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{fixture, test_home, test_store};
    use std::path::PathBuf;

    type Row = (i64, i64, i64, i64, i64, Option<String>, String);

    /// `(ts, input, output, cache_read, cache_write, model, source_event_id)`
    fn rows(store: &Store) -> Vec<Row> {
        store
            .read_conn()
            .prepare(
                "SELECT ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, model, source_event_id
                 FROM usage_event WHERE source = 'grok_build' ORDER BY ts",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn seed(home: &Path) -> PathBuf {
        seed_at(home, ".grok/agent-host-daemon")
    }

    fn seed_at(home: &Path, rel: &str) -> PathBuf {
        let dir = home.join(rel);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let src = std::fs::read_to_string(fixture("grok_build_sample.log")).unwrap();
        let path = dir.join("daemon.log");
        std::fs::write(&path, src).unwrap();
        for (session, workspace) in [
            ("aaaaaaaa-1111-2222-3333-444444444444", "/Users/jack/alpha"),
            ("bbbbbbbb-1111-2222-3333-444444444444", "/Users/jack/beta"),
        ] {
            let dir = dir.join("sessions").join(session);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("meta.json"),
                format!(r#"{{"schemaVersion":1,"sessionId":"{session}","workspacePaths":["{workspace}"]}}"#),
            )
            .unwrap();
        }
        path
    }

    const NOISE: &str = "2026-12-24T18:56:21.884Z INFO  Running step meta={loop: \"local_loop\", modelName: \"grok-4.7\"}\n";

    fn routing(session: &str, generation: &str) -> String {
        format!(
            "@anysphere/agent-host:turn-routing: Selected Agent Host turn runtime {{\"runtime\":\"managed-local\",\"conversationId\":\"{session}\",\"generationUUID\":\"{generation}\",\"actionCase\":\"userMessageAction\",\"modelId\":\"grok-4.7\"}}\n"
        )
    }

    fn invocation(generation: &str, step: u32) -> String {
        format!("[agent-harness] gen aaa (bbb from ccc): RunInference invocation={generation}-{step}-x1yz\n")
    }

    fn usage(ts: &str, model: &str, input: i64, output: i64, cr: i64, cw: i64) -> String {
        format!(
            "{ts} DEBUG Setting token details for client token ring meta={{module_version: \"v\", loop: \"local_loop\", action: \"userMessageAction\", modelName: \"{model}\", usedTokens: {}, maxTokens: 500000, inputTokens: {input}, outputTokens: {output}, cacheReadTokens: {cr}, cacheWriteTokens: {cw}}}\n",
            input + output
        )
    }

    /// The fixture's four calls: a two-step turn in alpha, then one call in
    /// beta, then one model-stream-only call in alpha. Sessions map through
    /// routing lines, so the beta call lands in beta's workspace.
    #[test]
    fn one_event_per_call_with_session_and_workspace() {
        let home = test_home("grok-build");
        let store = test_store("grok-build");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 4);
        let got = rows(&store);
        assert_eq!(got.len(), 4);
        // (ts, input, output, cache read, cache write): uncached input keeps
        // both cache buckets out of it.
        assert_eq!(got[0].1 + got[0].3 + got[0].4, 23508);
        assert_eq!(got[0].2, 91);
        assert_eq!(got[0].5.as_deref(), Some("grok-4.7"));
        // The two steps of one turn are two events with distinct identities.
        assert_ne!(got[0].6, got[1].6);
        // composer models keep their raw name.
        assert_eq!(got[2].5.as_deref(), Some("composer-2.5"));
        // Sessions and workspaces come through the routing lines and meta.json.
        let detail: Vec<(String, String)> = store
            .read_conn()
            .prepare("SELECT COALESCE(session_id,''), COALESCE(project,'') FROM usage_event WHERE source = 'grok_build' ORDER BY ts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(detail[0], ("aaaaaaaa-1111-2222-3333-444444444444".into(), "/Users/jack/alpha".into()));
        assert_eq!(detail[2], ("bbbbbbbb-1111-2222-3333-444444444444".into(), "/Users/jack/beta".into()));
        // Nothing is estimated, no reasoning is invented, no duration is known.
        let anomalies: i64 = store
            .read_conn()
            .query_row(
                "SELECT COUNT(*) FROM usage_event WHERE estimated <> 0 OR reasoning_tokens IS NOT NULL OR duration_ms IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(anomalies, 0);
        // A re-read counts nothing new and writes nothing.
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(rows(&store).len(), 4);
    }

    /// A turn's routing and invocation lines can be consumed by one sync while
    /// its usage line lands in the next: the tail starts with no context, and
    /// the head scan must rebuild it.
    #[test]
    fn a_usage_line_split_from_its_routing_keeps_its_session() {
        let home = test_home("grok-build-split");
        let store = test_store("grok-build-split");
        let path = seed(&home);
        let text = std::fs::read_to_string(&path).unwrap();
        let cut = text.find("Setting token details").unwrap();
        let cut = text[..cut].rfind('\n').unwrap() + 1;
        std::fs::write(&path, &text[..cut]).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        std::fs::write(&path, &text).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 4);
        let (session, project): (String, String) = store
            .read_conn()
            .query_row(
                "SELECT COALESCE(session_id,''), COALESCE(project,'') FROM usage_event WHERE source = 'grok_build' ORDER BY ts LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(session, "aaaaaaaa-1111-2222-3333-444444444444");
        assert_eq!(project, "/Users/jack/alpha");
    }

    /// A token line whose invocation was never logged is still imported; the
    /// session stays unknown rather than borrowed from a neighbouring turn.
    #[test]
    fn uncorrelated_usage_is_imported_unattributed() {
        let home = test_home("grok-build-orphan");
        let store = test_store("grok-build-orphan");
        let dir = home.join(".grok/agent-host-daemon");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("daemon.log"),
            usage("2026-12-24T18:56:23.629Z", "grok-4.7", 1000, 50, 200, 0),
        )
        .unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let n: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event WHERE session_id IS NULL AND project IS NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    /// A failed call never writes an invocation line, so it cannot poison the
    /// next call's attribution: invocations that do appear still pair with
    /// their own token lines in order.
    #[test]
    fn failed_turns_leave_no_stale_attribution() {
        let home = test_home("grok-build-failed");
        let store = test_store("grok-build-failed");
        let dir = home.join(".grok/agent-host-daemon");
        std::fs::create_dir_all(dir.join("sessions/aaaaaaaa-1111-2222-3333-444444444444")).unwrap();
        std::fs::write(
            dir.join("sessions/aaaaaaaa-1111-2222-3333-444444444444/meta.json"),
            r#"{"schemaVersion":1,"workspacePaths":["/Users/jack/alpha"]}"#,
        )
        .unwrap();
        let mut log = routing("aaaaaaaa-1111-2222-3333-444444444444", "11111111-0000-0000-0000-000000000001");
        log.push_str(NOISE);
        // The cancelled turn: routing lines, no invocation, no token line.
        log.push_str("2026-12-24T18:56:10.406Z INFO  RunInference prewarm admission did not complete meta={attemptRequestId: \"11111111-0000-0000-0000-000000000001\", error: \"[canceled]\"}\n");
        // The turn that actually ran.
        log.push_str(&routing("aaaaaaaa-1111-2222-3333-444444444444", "11111111-0000-0000-0000-000000000002"));
        log.push_str(&invocation("11111111-0000-0000-0000-000000000002", 0));
        log.push_str(&usage("2026-12-24T18:56:23.629Z", "grok-4.7", 1000, 50, 200, 0));
        std::fs::write(dir.join("daemon.log"), log).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let session: Option<String> = store
            .read_conn()
            .query_row("SELECT session_id FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(session.as_deref(), Some("aaaaaaaa-1111-2222-3333-444444444444"));
    }

    /// A sync with nothing new writes nothing: neither cursor moves, so the
    /// WAL stays empty between real writes.
    #[test]
    fn an_idle_sync_writes_nothing() {
        let home = test_home("grok-build-idle");
        let store = test_store("grok-build-idle");
        let path = seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 4);
        store.checkpoint();
        let wal = store.path().with_extension("db-wal");
        let wal_len = || std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len(), 0);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(wal_len(), 0, "an idle pass wrote to the database");
        // A half-written line past the cursor is still nothing to write.
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"2026-12-24T20:00:00.000Z DEBUG Setting token")
            .unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(wal_len(), 0);
    }

    #[test]
    fn waits_for_tail_and_survives_truncation_replacement_and_idle_syncs() {
        let home = test_home("grok-build-tail");
        let store = test_store("grok-build-tail");
        let path = seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 4);
        assert_eq!(collect(&store, &home).unwrap(), 0);

        // A half-written usage line waits whole for the next sync.
        let extra = usage("2026-12-24T19:00:00.000Z", "grok-4.7", 500, 20, 0, 0);
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&extra[..extra.len() / 2]);
        std::fs::write(&path, &body).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        body = format!("{body}{}", &extra[extra.len() / 2..]);
        std::fs::write(&path, &body).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);

        // Rotation: same path, new shorter file, new identity. The calls it
        // still holds upsert to themselves; nothing doubles.
        let original = std::fs::read_to_string(fixture("grok_build_sample.log")).unwrap();
        std::fs::write(&path, &original).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(rows(&store).len(), 5);

        // Truncation in place: the boundary hash no longer matches.
        let shorter: String = original.lines().take(4).map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, &shorter).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(rows(&store).len(), 5);
    }

    /// Both roots read into the one source; their identical calls do not
    /// collide because the event id carries the origin.
    #[test]
    fn legacy_cursor_and_grok_build_are_one_source() {
        let home = test_home("grok-build-both");
        let store = test_store("grok-build-both");
        seed_at(&home, ".grok/agent-host-daemon");
        seed_at(&home, ".cursor-agents");
        assert_eq!(collect(&store, &home).unwrap(), 8);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let distinct: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(DISTINCT source_event_id) FROM usage_event WHERE source = 'grok_build'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(distinct, 8);
        let places: Vec<_> = crate::collectors::source_status(&home)
            .into_iter()
            .filter(|s| s.source == "grok_build")
            .map(|s| (s.display, s.found))
            .collect();
        assert_eq!(places, [("grok build".to_string(), true), ("cursor".to_string(), true)]);
        assert_eq!(Source::from_str("grok_build"), Some(Source::GrokBuild));
        assert_eq!(serde_json::to_string(&Source::GrokBuild).unwrap(), "\"grok_build\"");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let good = usage("2026-12-24T18:56:23.629Z", "grok-4.7", 1000, 50, 200, 0);
        assert!(parse_usage_line(&good).is_some());
        // all-zero, negative counts, missing counts, no timestamp
        let zero = usage("2026-12-24T18:56:23.629Z", "grok-4.7", 0, 0, 0, 0);
        assert!(parse_usage_line(&zero).is_none());
        let negative = good.replace("inputTokens: 1000", "inputTokens: -3");
        assert!(parse_usage_line(&negative).is_none());
        let missing = good.replace("outputTokens: 50, ", "");
        assert!(parse_usage_line(&missing).is_none());
        let no_ts = format!("DEBUG {}", good.split_once("DEBUG ").unwrap().1);
        assert!(parse_usage_line(&no_ts).is_none());
        // The model-stream-only spelling carries the same fields.
        let stream_only = good.replace("client token ring", "client token ring (model-stream-only)");
        let parsed = parse_usage_line(&stream_only).unwrap();
        assert_eq!((parsed.input, parsed.output, parsed.cache_read), (1000, 50, 200));
        // The gauges are not usage: a line with only them has no counts.
        let gauge = "2026-12-24T18:56:23.629Z DEBUG Setting token details for client token ring meta={usedTokens: 100, maxTokens: 500000}\n";
        assert!(parse_usage_line(gauge).is_none());
    }

    #[test]
    fn absent_apps_are_a_no_op_and_deleted_logs_keep_history() {
        let home = test_home("grok-build-absent");
        let store = test_store("grok-build-absent");
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let path = seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 4);
        std::fs::remove_dir_all(home.join(".grok")).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(rows(&store).len(), 4);
        drop(path);
    }

    /// Reads the Grok Build user's own daemon log into a temporary database.
    #[test]
    #[ignore = "reads the Grok Build user's own files; set GROK_BUILD_TEST_HOME"]
    fn local_grok_build_history() {
        let home = PathBuf::from(
            std::env::var("GROK_BUILD_TEST_HOME").expect("set GROK_BUILD_TEST_HOME to the Grok Build user's home"),
        );
        let store = test_store("grok-build-local-smoke");
        assert!(collect(&store, &home).unwrap() > 0);
        assert_eq!(collect(&store, &home).unwrap(), 0, "a second read finds nothing new");
        let calls: Vec<(String, Option<String>, Option<String>)> = store
            .read_conn()
            .prepare("SELECT model, session_id, project FROM usage_event WHERE source = 'grok_build' ORDER BY ts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        println!("Grok Build local: {} calls", calls.len());
        for (model, session, project) in &calls {
            println!("  {model} session={session:?} project={project:?}");
        }
    }
}
