use crate::collectors::{parse_ts_ms, read_tail, sorted_glob};
use crate::models::{Source, UsageEvent};
use crate::store::Store;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

struct SessionMeta {
    session_id: Option<String>,
    cwd: Option<String>,
    is_subagent: bool,
}

/// Codex CLI rollouts: ~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl (+ flat
/// archived_sessions/). Each turn emits a token_count event; we take the
/// per-turn `last_token_usage` delta, never the cumulative total.
/// Forked threads replay the parent's events, so the dedup key includes the
/// token tuple itself: an identical (thread, ts, usage) replay is ignored.
pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let mut files: Vec<PathBuf> = sorted_glob(&format!("{}/.codex/sessions/**/*.jsonl", home.display()))?;
    files.extend(sorted_glob(&format!("{}/.codex/archived_sessions/*.jsonl", home.display()))?);
    if files.is_empty() {
        return Ok(0);
    }
    let mut processed = 0usize;
    for path in files {
        let key = path.display().to_string();
        let offset = store.get_offset("codex", &key).unwrap_or(0);
        let (tail, new_offset) = read_tail(&path, offset).map_err(|e| format!("read {key}: {e}"))?;
        if tail.is_empty() {
            if new_offset != offset {
                store.set_offset("codex", &key, new_offset);
            }
            continue;
        }
        let meta = read_meta(&path);
        let mut current_model: Option<String> = None;
        let mut current_ns: Option<String> = None;
        // Lazily scanned once per file: the last model named before this tail
        // begins. A token_count can arrive in a tail whose turn_context line
        // (the only place Codex names the model) was consumed by an earlier
        // sync — e.g. guardian-review threads, which state their model once at
        // the top and then only emit usage.
        let mut head_model: Option<Option<(String, Option<String>)>> = None;
        let mut events = Vec::new();
        for line in tail.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            let payload = v.get("payload");
            if let Some(m) = payload.and_then(|p| p.get("model")).and_then(|x| x.as_str()) {
                // proxy-routed models arrive namespaced "provider/model"
                // (e.g. "qwen-cloud/qwen3.8-max"): the model is the suffix
                let (model, ns) = split_namespaced(m);
                current_model = Some(model);
                current_ns = ns;
            }
            if v.get("type").and_then(|x| x.as_str()) != Some("event_msg") {
                continue;
            }
            if payload.and_then(|p| p.get("type")).and_then(|x| x.as_str()) != Some("token_count") {
                continue;
            }
            let Some(info) = payload.and_then(|p| p.get("info")) else { continue };
            let Some((input, cr, cw, out, reasoning)) =
                info.get("last_token_usage").and_then(usage_from)
            else {
                continue;
            };
            let Some(ts) = v.get("timestamp").and_then(|x| x.as_str()).and_then(parse_ts_ms) else {
                continue;
            };
            let sid = meta.session_id.clone().unwrap_or_default();
            // Prefer this file's own head over the session's last stored model:
            // the head names the model of the turn being reported, while the
            // store lookup would attribute a side-thread's usage (guardian
            // reviews) to the parent session's model.
            let (model, ns) = if let Some(m) = current_model.clone() {
                (Some(m), current_ns.clone())
            } else {
                let scanned = head_model.get_or_insert_with(|| scan_head_model(&path, offset));
                match scanned {
                    Some((m, ns)) => (Some(m.clone()), ns.clone()),
                    None => (store.latest_session_model("codex", &sid), None),
                }
            };
            events.push(UsageEvent {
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
        }
        processed += store.insert_events(&events).map_err(|e| format!("codex insert: {e}"))?;
        store.set_offset("codex", &key, new_offset);
    }
    Ok(processed)
}

/// (input, cache_read, cache_write, output, reasoning) from a TokenUsage
/// object; None when the turn used nothing.
fn usage_from(v: &serde_json::Value) -> Option<(i64, i64, i64, i64, i64)> {
    let get = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    let (input, cr, cw, out, reasoning) = (
        get("input_tokens"),
        get("cached_input_tokens"),
        get("cache_write_input_tokens"),
        get("output_tokens"),
        get("reasoning_output_tokens"),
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
    let mut file = std::fs::File::open(path).ok()?;
    let start = offset.saturating_sub(HEAD_SCAN_CAP);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    (&mut file).take(offset - start).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut last = None;
    // When the window starts mid-file the first line is partial; skip it.
    let mut lines = text.lines();
    if start > 0 {
        lines.next();
    }
    for line in lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if let Some(m) = v.get("payload").and_then(|p| p.get("model")).and_then(|x| x.as_str()) {
            last = Some(split_namespaced(m));
        }
    }
    last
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
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&first) else { return meta };
    let Some(p) = v.get("payload") else { return meta };
    if let Some(sid) = p.get("session_id").and_then(|x| x.as_str()).or_else(|| p.get("id").and_then(|x| x.as_str())) {
        meta.session_id = Some(sid.to_string());
    }
    meta.cwd = p.get("cwd").and_then(|x| x.as_str()).map(String::from);
    meta.is_subagent = p.get("thread_source").and_then(|x| x.as_str()) == Some("subagent");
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

    /// Restoring an older backup of a rollout file leaves it shorter than the
    /// stored byte offset. read_tail must reset the cursor to 0 so the next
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
