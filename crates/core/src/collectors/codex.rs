use crate::collectors::jsonl::{lines_between, Int, Obj, Text};
use crate::collectors::{parse_ts_ms, walk_depth_ext, walk_ext};
use crate::models::{Source, UsageEvent};
use crate::store::{Batch, Store};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

struct SessionMeta {
    session_id: Option<String>,
    cwd: Option<String>,
    is_subagent: bool,
}

/// The lines a pass acts on: a model named anywhere, or a usage event. Every
/// other line (messages, tool calls and their output) is skipped unparsed.
const WANTED: &[&str] = &["\"model\"", "token_count"];

/// Cursors are keyed by the rollout's file name, which is unique per thread
/// (its start time and thread uuid), not by its path: Codex moves a finished
/// rollout from `sessions/YYYY/MM/DD/` into `archived_sessions/`, and a cursor
/// keyed by path read every archived file again in full.
const CURSORS_BY_NAME: &str = "codex_cursors_by_name";

/// Codex CLI rollouts: ~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl (+ flat
/// archived_sessions/). Each turn emits a token_count event; we take the
/// per-turn `last_token_usage` delta, never the cumulative total.
/// Forked threads replay the parent's events, so the dedup key includes the
/// token tuple itself: an identical (thread, ts, usage) replay is ignored.
pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let mut found: Vec<PathBuf> = walk_ext(&home.join(".codex/sessions"), "jsonl");
    found.extend(walk_depth_ext(&home.join(".codex/archived_sessions"), 0, "jsonl"));
    if found.is_empty() {
        return Ok(0);
    }
    // One file per name. Mid-move a rollout can sit in both folders; reading the
    // longer copy keeps one cursor from bouncing between the two lengths.
    let mut files: BTreeMap<String, (u64, PathBuf)> = BTreeMap::new();
    for path in found {
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(String::from) else { continue };
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if files.get(&name).is_none_or(|(l, _)| len > *l) {
            files.insert(name, (len, path));
        }
    }
    store.ingest(|b| {
        if b.watermark(CURSORS_BY_NAME) < 1 {
            key_cursors_by_name(b).map_err(|e| format!("codex cursors: {e}"))?;
        }
        let offsets = b.offsets("codex");
        for (name, (len, path)) in files {
            let offset = offsets.get(&name).copied().unwrap_or(0);
            collect_file(b, &name, &path, len, offset)?;
        }
        Ok(())
    })
}

fn collect_file(b: &mut Batch<'_>, name: &str, path: &Path, len: u64, offset: u64) -> Result<(), String> {
    if len == offset {
        return Ok(());
    }
    if len < offset {
        return b.set_offset("codex", name, 0).map_err(|e| format!("codex cursor: {e}"));
    }
    let mut meta: Option<SessionMeta> = None;
    let mut current_model: Option<String> = None;
    let mut current_ns: Option<String> = None;
    // Lazily scanned once per file: the last model named before this tail
    // begins. A token_count can arrive in a tail whose turn_context line
    // (the only place Codex names the model) was consumed by an earlier
    // sync — e.g. guardian-review threads, which state their model once at
    // the top and then only emit usage.
    let mut head_model: Option<Option<(String, Option<String>)>> = None;
    let end = lines_between(path, offset, len, WANTED, |line, _| {
        let Ok(v) = serde_json::from_str::<Line>(line) else { return Ok(()) };
        let payload = v.payload.0.unwrap_or_default();
        if let Some(m) = payload.model.0.as_deref() {
            // proxy-routed models arrive namespaced "provider/model"
            // (e.g. "qwen-cloud/qwen3.8-max"): the model is the suffix
            let (model, ns) = split_namespaced(m);
            current_model = Some(model);
            current_ns = ns;
        }
        if v.kind.0.as_deref() != Some("event_msg") || payload.kind.0.as_deref() != Some("token_count") {
            return Ok(());
        }
        let Some(info) = payload.info.0 else { return Ok(()) };
        let Some((input, cr, cw, out, reasoning)) = info.last_token_usage.0.and_then(usage_from) else {
            return Ok(());
        };
        let Some(ts) = v.timestamp.0.as_deref().and_then(parse_ts_ms) else { return Ok(()) };
        let meta = meta.get_or_insert_with(|| read_meta(path));
        let sid = meta.session_id.clone().unwrap_or_default();
        // Prefer this file's own head over the session's last stored model:
        // the head names the model of the turn being reported, while the
        // store lookup would attribute a side-thread's usage (guardian
        // reviews) to the parent session's model.
        let (model, ns) = if let Some(m) = current_model.clone() {
            (Some(m), current_ns.clone())
        } else {
            let scanned = head_model.get_or_insert_with(|| scan_head_model(path, offset));
            match scanned {
                Some((m, ns)) => (Some(m.clone()), ns.clone()),
                None => (b.latest_session_model("codex", &sid), None),
            }
        };
        b.push(UsageEvent {
            source: Source::Codex,
            // Identity keys on the raw provider tuple — never the normalized
            // counts — so re-reading the same history upserts in place even
            // after normalization rules change.
            source_event_id: format!("{sid}:{ts}:{input}:{out}"),
            ts,
            session_id: (!sid.is_empty()).then_some(sid),
            project: meta.cwd.clone(),
            provider: ns.or_else(|| Some("openai".into())),
            provider_name: None,
            model,
            // Codex `input_tokens` is the total input side: upstream
            // `TokenUsage::non_cached_input()` subtracts both cache buckets.
            // Storing it whole would bill cache hits at the full input rate.
            input_tokens: (input - cr - cw).max(0),
            output_tokens: out,
            reasoning_tokens: Some(reasoning),
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: meta.is_subagent,
            estimated: false,
            purpose: None, outcome: None, workspace: None, subagent_id: None, mode: None,
        });
        b.flush_if_full().map_err(|e| format!("codex insert: {e}"))
    })?;
    if end != offset {
        b.set_offset("codex", name, end).map_err(|e| format!("codex cursor: {e}"))?;
    }
    Ok(())
}

/// Once: move every path-keyed cursor to its file name, keeping the furthest
/// offset where a rollout was tracked under both of its folders.
fn key_cursors_by_name(b: &mut Batch<'_>) -> rusqlite::Result<()> {
    let conn = b.write_conn()?;
    let rows: Vec<(String, i64)> = conn
        .prepare("SELECT path, offset FROM ingest_state WHERE source = 'codex' AND path LIKE '%/%'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (path, offset) in rows {
        let name = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or(&path).to_string();
        conn.execute(
            "INSERT INTO ingest_state(source, path, offset, updated_at) VALUES('codex', ?1, ?2, strftime('%s','now'))
             ON CONFLICT(source, path) DO UPDATE SET offset = MAX(offset, excluded.offset)",
            rusqlite::params![name, offset],
        )?;
    }
    conn.execute("DELETE FROM ingest_state WHERE source = 'codex' AND path LIKE '%/%'", [])?;
    b.set_watermark(CURSORS_BY_NAME, 1)
}

/// The parts of a rollout line a pass reads; message bodies and tool output
/// are skipped by the parser, never built.
#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    timestamp: Text,
    #[serde(default, rename = "type")]
    kind: Text,
    #[serde(default)]
    payload: Obj<Payload>,
}

#[derive(Default, Deserialize)]
struct Payload {
    #[serde(default)]
    model: Text,
    #[serde(default, rename = "type")]
    kind: Text,
    #[serde(default)]
    info: Obj<Info>,
}

#[derive(Default, Deserialize)]
struct Info {
    #[serde(default)]
    last_token_usage: Obj<TokenUsage>,
}

#[derive(Default, Deserialize)]
struct TokenUsage {
    #[serde(default)]
    input_tokens: Int,
    #[serde(default)]
    cached_input_tokens: Int,
    #[serde(default)]
    cache_write_input_tokens: Int,
    #[serde(default)]
    output_tokens: Int,
    #[serde(default)]
    reasoning_output_tokens: Int,
}

/// (input, cache_read, cache_write, output, reasoning) from a TokenUsage
/// object; None when the turn used nothing.
fn usage_from(u: TokenUsage) -> Option<(i64, i64, i64, i64, i64)> {
    let (input, cr, cw, out, reasoning) = (
        u.input_tokens.0.unwrap_or(0),
        u.cached_input_tokens.0.unwrap_or(0),
        u.cache_write_input_tokens.0.unwrap_or(0),
        u.output_tokens.0.unwrap_or(0),
        u.reasoning_output_tokens.0.unwrap_or(0),
    );
    if input + cr + cw + out == 0 {
        return None;
    }
    Some((input, cr, cw, out, reasoning))
}

/// Codex writes proxy-routed models namespaced as "provider/model"
/// ("qwen-cloud/qwen3.8-max") while plain models have no slash.
fn split_namespaced(m: &str) -> (String, Option<String>) {
    match m.split_once('/') {
        Some((provider, model)) if !model.is_empty() => (model.to_string(), Some(provider.to_string())),
        _ => (m.to_string(), None),
    }
}

/// The last `payload.model` named before byte `offset` of a rollout file, as
/// (model, provider-namespace). Sync tails restart model state from scratch,
/// so a token_count whose turn_context line was consumed by an earlier sync
/// has no model in the tail; the head carries the turn's model instead. Only
/// the final HEAD_SCAN_CAP bytes are read to bound the cost on large files.
const HEAD_SCAN_CAP: u64 = 4 * 1024 * 1024;
fn scan_head_model(path: &Path, offset: u64) -> Option<(String, Option<String>)> {
    if offset == 0 {
        return None;
    }
    let start = offset.saturating_sub(HEAD_SCAN_CAP);
    let mut last = None;
    // When the window starts mid-file the first line is partial; skip it.
    let mut first = start > 0;
    lines_between(path, start, offset, &[], |line, _| {
        if std::mem::take(&mut first) || !line.contains("\"model\"") {
            return Ok(());
        }
        if let Some(m) = serde_json::from_str::<Line>(line).ok().and_then(|v| v.payload.0?.model.0) {
            last = Some(split_namespaced(&m));
        }
        Ok(())
    })
    .ok()?;
    last
}

#[derive(Deserialize)]
struct MetaLine {
    #[serde(default)]
    payload: Obj<MetaPayload>,
}

#[derive(Default, Deserialize)]
struct MetaPayload {
    #[serde(default)]
    session_id: Text,
    #[serde(default)]
    id: Text,
    #[serde(default)]
    cwd: Text,
    #[serde(default)]
    thread_source: Text,
}

fn read_meta(path: &Path) -> SessionMeta {
    let mut meta = SessionMeta {
        session_id: filename_thread_id(path),
        cwd: None,
        is_subagent: false,
    };
    let Ok(file) = std::fs::File::open(path) else { return meta };
    let mut first = String::new();
    if BufReader::new(file).read_line(&mut first).is_err() {
        return meta;
    }
    let Ok(v) = serde_json::from_str::<MetaLine>(&first) else { return meta };
    let Some(p) = v.payload.0 else { return meta };
    if let Some(sid) = p.session_id.0.or(p.id.0) {
        meta.session_id = Some(sid);
    }
    meta.cwd = p.cwd.0;
    meta.is_subagent = p.thread_source.0.as_deref() == Some("subagent");
    meta
}

/// rollout-2026-08-16T18-38-48-01a00ba7-9af3-7c41-aeee-68a790e1b8a5.jsonl
/// -> 01a00ba7-9af3-7c41-aeee-68a790e1b8a5 (a uuid v7 is the last 5 groups)
fn filename_thread_id(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let parts: Vec<&str> = stem.split('-').collect();
    if parts.len() >= 5 {
        Some(parts[parts.len() - 5..].join("-"))
    } else {
        Some(stem.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{fixture, test_home, test_store};

    fn seed(home: &Path) {
        let dir = home.join(".codex/sessions/2026/08/02");
        std::fs::create_dir_all(&dir).unwrap();
        let src = std::fs::read_to_string(fixture("codex_sample.jsonl")).unwrap();
        std::fs::write(
            dir.join("rollout-2026-08-02T12-00-00-11111111-2222-3333-4444-555555555555.jsonl"),
            src,
        )
        .unwrap();
    }

    #[test]
    fn takes_turn_deltas_and_model() {
        let home = test_home("codex");
        let store = test_store("codex");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let rows: Vec<(i64, String, String, String)> = store
            .read_conn()
            .prepare("SELECT ts, COALESCE(model,''), COALESCE(provider,''), project FROM usage_event ORDER BY ts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, "gpt-5.6-luna");
        assert_eq!(rows[0].2, "openai");
        // namespaced proxy model: suffix is the model, prefix is the provider
        assert_eq!(rows[1].1, "qwen3.8-max");
        assert_eq!(rows[1].2, "qwen-cloud");
        assert_eq!(rows[0].3, "/Users/jack/cx");
        let tokens: i64 = store
            .read_conn()
            .query_row("SELECT input_tokens + cache_read_tokens + cache_write_tokens + output_tokens FROM usage_event WHERE model = 'qwen3.8-max'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tokens, 40 + 30 + 0 + 15);
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// A guardian-review rollout states its model once near the top of the
    /// file. A sync that consumes the head before any token_count exists
    /// leaves the next tail with usage but no model line — the event must
    /// still be attributed to the file's own model, not stored with a NULL
    /// model that shows up as "unknown" (and cannot be hidden).
    #[test]
    fn tail_without_model_line_uses_head_model() {
        let home = test_home("codex-guardian");
        let store = test_store("codex-guardian");
        let dir = home.join(".codex/sessions/2026/09/04");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rollout-2026-09-04T13-23-15-99999999-8888-7777-6666-000000000000.jsonl");
        let src = std::fs::read_to_string(fixture("codex_guardian.jsonl")).unwrap();
        let lines: Vec<&str> = src.lines().collect();

        // First sync sees the head only: no token_count yet, offset advances.
        std::fs::write(&path, lines[..3].join("\n") + "\n").unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);

        // Second sync's tail starts after the turn_context that names the
        // model; it holds just a message and the usage event.
        std::fs::write(&path, src).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let (model, provider): (Option<String>, String) = store
            .read_conn()
            .query_row(
                "SELECT model, COALESCE(provider,'') FROM usage_event WHERE source = 'codex'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(model.as_deref(), Some("codex-auto-review"));
        assert_eq!(provider, "openai");
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// The reason TokenTrail keeps its own database: history must survive the
    /// harness files being deleted (wiping ~/.codex to reclaim space), and a
    /// fresh install afterwards must add to that history, never rewrite it.
    #[test]
    fn history_survives_source_wipe_and_reinstall() {
        let home = test_home("codex-wipe");
        let store = test_store("codex-wipe");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let snapshot = |store: &Store| -> Vec<(String, i64, Option<String>, i64)> {
            store
                .read_conn()
                .prepare("SELECT source_event_id, ts, model, cost_usd IS NOT NULL FROM usage_event ORDER BY source_event_id")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let before = snapshot(&store);

        // Wipe ~/.codex entirely. The next sync finds no files and reports 0,
        // and no stored event is ever removed because its source file is gone.
        std::fs::remove_dir_all(home.join(".codex")).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(snapshot(&store), before);

        // The dashboard reads TokenTrail's database, not the harness files:
        // aggregates still show the full history with sources deleted.
        let ov = crate::aggregate::overview(&store).unwrap();
        assert_eq!(ov.events, 2);
        assert_eq!(ov.total_tokens, 155);

        // Restart the app after the wipe: reopen usage.db from disk. The data
        // lives here, not in anything derived from ~/.codex.
        drop(store);
        let store = Store::open(&home.join("usage.db")).unwrap();
        assert_eq!(snapshot(&store), before);

        // Fresh Codex install: a brand-new session (new thread id, new date)
        // under a path that was just re-created. It must be ingested on top of
        // the surviving history without disturbing it.
        let dir = home.join(".codex/sessions/2026/08/20");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rollout-2026-08-20T09-30-00-aaaa0000-bbbb-cccc-dddd-eeeeffff1111.jsonl"),
            concat!(
                r#"{"timestamp":"2026-08-20T09:30:00.000Z","type":"session_meta","payload":{"session_id":"aaaa0000-bbbb-cccc-dddd-eeeeffff1111","id":"rollout-2","cwd":"/Users/jack/fresh","thread_source":"user","model_provider":"openai"}}"#, "\n",
                r#"{"timestamp":"2026-08-20T09:30:01.000Z","type":"turn_context","payload":{"turn_id":"t1","cwd":"/Users/jack/fresh","model":"gpt-5.6-luna"}}"#, "\n",
                r#"{"timestamp":"2026-08-20T09:30:02.000Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":100,"cached_input_tokens":40,"cache_write_input_tokens":0,"output_tokens":25,"reasoning_output_tokens":3,"total_tokens":165},"total_token_usage":{"input_tokens":100,"cached_input_tokens":40,"cache_write_input_tokens":0,"output_tokens":25,"reasoning_output_tokens":3,"total_tokens":165}}}}"#, "\n",
            ),
        )
        .unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let after = snapshot(&store);
        assert_eq!(after.len(), before.len() + 1);
        assert!(after.starts_with(&before)); // pre-wipe rows byte-for-byte identical
        let ov = crate::aggregate::overview(&store).unwrap();
        assert_eq!(ov.events, 3);
        assert_eq!(ov.total_tokens, 280);

        // Steady state: nothing new, nothing duplicated.
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(snapshot(&store).len(), 3);
    }

    const SAMPLE: &str = "rollout-2026-08-02T12-00-00-11111111-2222-3333-4444-555555555555.jsonl";

    /// Codex moves a finished rollout into archived_sessions/. Its cursor follows
    /// the file name, so the move reads nothing, and a turn appended afterwards
    /// is still picked up.
    #[test]
    fn an_archived_rollout_keeps_its_cursor() {
        let home = test_home("codex-archive");
        let store = test_store("codex-archive");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let archived = home.join(".codex/archived_sessions");
        std::fs::create_dir_all(&archived).unwrap();
        let moved = archived.join(SAMPLE);
        std::fs::rename(home.join(".codex/sessions/2026/08/02").join(SAMPLE), &moved).unwrap();
        let len = std::fs::metadata(&moved).unwrap().len();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(store.get_offset("codex", SAMPLE), Some(len));
        let mut body = std::fs::read_to_string(&moved).unwrap();
        body.push_str(concat!(
            r#"{"timestamp":"2026-08-02T12:09:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":9,"cached_input_tokens":0,"output_tokens":1,"reasoning_output_tokens":0}}}}"#,
            "\n"
        ));
        std::fs::write(&moved, body).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let n: i64 = store.read_conn().query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
    }

    /// Cursors stored by path (before this layout) move to file names once,
    /// keeping the furthest offset of a rollout seen in both folders.
    #[test]
    fn path_cursors_move_to_file_names_once() {
        let home = test_home("codex-rekey");
        let store = test_store("codex-rekey");
        seed(&home);
        let live = home.join(".codex/sessions/2026/08/02").join(SAMPLE);
        let len = std::fs::metadata(&live).unwrap().len();
        store.set_offset("codex", &live.display().to_string(), len);
        store.set_offset("codex", &format!("/old/archived_sessions/{SAMPLE}"), 10);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(store.get_offset("codex", SAMPLE), Some(len));
        let left: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM ingest_state WHERE source = 'codex' AND path LIKE '%/%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    /// Restoring an older backup of a rollout file leaves it shorter than the
    /// stored byte offset. The reader must reset the cursor to 0 so the next
    /// sync re-reads the file and upserts — the earlier-parsed turns that the
    /// backup no longer contains stay in history instead of vanishing.
    #[test]
    fn restored_shorter_file_rereads_without_duplicates() {
        let home = test_home("codex-truncate");
        let store = test_store("codex-truncate");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let path = home
            .join(".codex/sessions/2026/08/02")
            .join("rollout-2026-08-02T12-00-00-11111111-2222-3333-4444-555555555555.jsonl");

        // The backup predates the second turn: fewer lines than bytes already
        // consumed. This sync only resets the cursor; the next one re-reads.
        let src = std::fs::read_to_string(fixture("codex_sample.jsonl")).unwrap();
        let lines: Vec<&str> = src.lines().collect();
        std::fs::write(&path, lines[..3].join("\n") + "\n").unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);

        // Whole file re-read from offset 0: the surviving turn comes back
        // identical (an unchanged row counts zero), the dropped turn is retained.
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let rows: Vec<(String, i64)> = store
            .read_conn()
            .prepare("SELECT source_event_id, input_tokens + cache_read_tokens + cache_write_tokens + output_tokens FROM usage_event ORDER BY ts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), 2);
        // additive totals at the normalized invariant: non-cached input +
        // both cache buckets + output
        assert_eq!(rows[0].1, 70);
        assert_eq!(rows[1].1, 85); // only in the newer file version, kept anyway
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }
}
