use crate::collectors::jsonl::for_each_line;
use crate::collectors::{mtime_ns, parse_ts_ms, sorted_glob};
use crate::models::{Source, UsageEvent};
use crate::store::{Batch, Store};
use serde_json::Value;
use std::path::Path;

/// Gemini CLI persists chats under ~/.gemini/tmp/<hash>/chats/ as JSONL
/// (current) or whole-file JSON (legacy). Per-message token counts live in
/// the "tokens" object. Many installs never write these files; the collector
/// simply stays dormant until they appear.
///
/// History-only: Antigravity has replaced Gemini CLI, so this collector is kept
/// for those who have its files and is not extended. JSONL chats stream from a
/// byte offset; a whole-file JSON chat is re-read whole when its size or mtime
/// changes (a tail of a rewritten JSON file never parses).
pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let root = home.join(".gemini/tmp");
    if !root.exists() {
        return Ok(0);
    }
    // chats live one project-hash level down: tmp/<hash>/chats/session-*.{jsonl,json};
    // subagent sessions sit one level lower, keyed by their parent session:
    // tmp/<hash>/chats/<parent-session-id>/<agent-id>.jsonl
    const DEPTH: &str = "**";
    let mut files = sorted_glob(&format!("{}/{DEPTH}/chats/*.jsonl", root.display()))?;
    files.extend(sorted_glob(&format!(
        "{}/{DEPTH}/chats/*.json",
        root.display()
    ))?);
    files.extend(sorted_glob(&format!(
        "{}/{DEPTH}/chats/*/*.jsonl",
        root.display()
    ))?);
    files.extend(sorted_glob(&format!(
        "{}/{DEPTH}/chats/*/*.json",
        root.display()
    ))?);
    store.ingest(|b| {
        for path in &files {
            collect_file(b, path)?;
        }
        Ok(())
    })
}

fn collect_file(b: &mut Batch<'_>, path: &Path) -> Result<(), String> {
    let key = path.display().to_string();
    // A file nested below chats/ is a subagent run; its directory name is
    // the parent session and its stem is the agent id.
    let subagent_id = path
        .parent()
        .filter(|p| p.file_name().and_then(|n| n.to_str()) != Some("chats"))
        .and_then(|_| path.file_stem())
        .and_then(|n| n.to_str())
        .map(String::from);
    let stored = |e: rusqlite::Error| format!("gemini insert: {e}");
    if key.ends_with(".json") {
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let fingerprint = (mtime_ns(path) ^ (len as i64).rotate_left(32)).max(1);
        let mark = format!("gemini:json:{key}");
        if b.watermark(&mark) == fingerprint {
            return Ok(());
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("read {key}: {e}"))?;
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            // incomplete or unparsable file: retry next poll
            return Ok(());
        };
        let record_ts = v
            .get("startTime")
            .and_then(|x| x.as_str())
            .and_then(parse_ts_ms);
        if let Some(messages) = v.get("messages").and_then(|m| m.as_array()) {
            for msg in messages {
                if let Some(ev) = parse_message(msg, record_ts, subagent_id.as_deref()) {
                    b.push(ev);
                }
            }
        }
        b.set_watermark(&mark, fingerprint).map_err(stored)?;
    } else {
        let offset = b.offset("gemini", &key).unwrap_or(0);
        let end = for_each_line(path, offset, &["\"tokens\""], |line, _| {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                let ts = v
                    .get("timestamp")
                    .and_then(|x| x.as_str())
                    .and_then(parse_ts_ms);
                if let Some(ev) = parse_message(&v, ts, subagent_id.as_deref()) {
                    b.push(ev);
                }
            }
            b.flush_if_full().map_err(stored)
        })?;
        if end != offset {
            b.set_offset("gemini", &key, end).map_err(stored)?;
        }
    }
    b.flush_if_full().map_err(stored)
}

fn parse_message(v: &Value, fallback_ts: Option<i64>, subagent_id: Option<&str>) -> Option<UsageEvent> {
    let tokens = v.get("tokens")?;
    let get = |keys: &[&str]| {
        for k in keys {
            if let Some(x) = tokens.get(*k).and_then(|x| x.as_i64()) {
                return x;
            }
        }
        0
    };
    let input = get(&["input", "promptTokenCount"]);
    let output = get(&["output", "candidatesTokenCount"]);
    let cache_read = get(&["cached", "cachedContentTokenCount"]);
    let thoughts = get(&["thoughts", "thoughtsTokenCount"]);
    if input + output + cache_read + thoughts == 0 {
        return None;
    }
    let ts = v
        .get("timestamp")
        .and_then(|x| x.as_str())
        .and_then(parse_ts_ms)
        .or(fallback_ts)?;
    let session = v.get("sessionId").and_then(|x| x.as_str()).unwrap_or("");
    // Identity keys on the raw provider tuple — never normalized counts — so
    // re-reading the same history upserts in place. (The per-message id is not
    // used: rows already stored under this key predate it, and re-keying would
    // double-count them on the forced re-read.)
    let source_event_id = format!("{session}:{ts}:{input}:{output}");
    Some(UsageEvent {
        source: Source::Gemini,
        source_event_id,
        ts,
        session_id: (!session.is_empty()).then(|| session.to_string()),
        project: None,
        provider: Some("google".into()),
        provider_name: None,
        model: v.get("model").and_then(|x| x.as_str()).map(String::from),
        // `input` is promptTokenCount, which includes cached content; cached
        // input belongs only in the cache-read bucket or it bills twice.
        input_tokens: (input - cache_read).max(0),
        // candidatesTokenCount excludes thinking; thoughtsTokenCount is
        // output-billable, so stored output carries both (reasoning stays
        // informational inside it, the invariant every source shares).
        output_tokens: output + thoughts,
        reasoning_tokens: Some(thoughts).filter(|t| *t > 0),
        cache_read_tokens: cache_read,
        cache_write_tokens: 0,
        cache_write_1h_tokens: None,
        duration_ms: None,
        ttft_ms: None,
        is_subagent: subagent_id.is_some(),
        estimated: false,
        purpose: None, outcome: None, workspace: None,
        subagent_id: subagent_id.map(String::from), mode: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{fixture, test_home, test_store};

    fn seed(home: &Path) {
        let dir = home.join(".gemini/tmp/abc123/chats");
        std::fs::create_dir_all(&dir).unwrap();
        let src = std::fs::read_to_string(fixture("gemini_sample.jsonl")).unwrap();
        std::fs::write(dir.join("session-1.jsonl"), src).unwrap();
    }


    #[test]
    fn discovers_subagent_files_one_level_deeper() {
        let home = test_home("gemini-sub");
        let store = test_store("gemini-sub");
        let dir = home.join(".gemini/tmp/abc123/chats/parent-session-1");
        std::fs::create_dir_all(&dir).unwrap();
        let src = std::fs::read_to_string(fixture("gemini_sample.jsonl")).unwrap();
        std::fs::write(dir.join("agent-x.jsonl"), src).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let (is_sub, sub_id): (i64, Option<String>) = store
            .read_conn()
            .query_row("SELECT is_subagent, subagent_id FROM usage_event", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(is_sub, 1);
        assert_eq!(sub_id.as_deref(), Some("agent-x"));
    }

    #[test]
    fn parses_jsonl_tokens() {
        let home = test_home("gemini");
        let store = test_store("gemini");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let (input, output, cr): (i64, i64, i64) = store
            .read_conn()
            .query_row(
                "SELECT input_tokens, output_tokens, cache_read_tokens FROM usage_event",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((input, output, cr), (75, 60, 25));
    }

    /// A legacy whole-file JSON chat is rewritten as it grows. Each change is
    /// read whole, so the messages added since the last read land, once.
    #[test]
    fn a_growing_json_chat_is_read_again_whole() {
        let home = test_home("gemini-json");
        let store = test_store("gemini-json");
        let dir = home.join(".gemini/tmp/abc123/chats");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session-1.json");
        let msg = |n: i64| {
            format!(
                r#"{{"type":"gemini","timestamp":"2026-08-03T09:00:0{n}.000Z","model":"gemini-2.5-pro","tokens":{{"input":{},"output":5,"cached":0,"thoughts":0}}}}"#,
                100 + n
            )
        };
        let chat = |msgs: &[String]| {
            format!(
                r#"{{"sessionId":"g-json","startTime":"2026-08-03T09:00:00.000Z","messages":[{}]}}"#,
                msgs.join(",")
            )
        };
        std::fs::write(&path, chat(&[msg(1)])).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&path, chat(&[msg(1), msg(2), msg(3)])).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 2);
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }
}
