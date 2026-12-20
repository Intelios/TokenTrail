use crate::collectors::jsonl::{for_each_line, Flag, Int, Obj, Text};
use crate::collectors::{clean_model, parse_ts_ms, walk_ext};
use crate::models::{Source, UsageEvent};
use crate::store::Store;
use serde::Deserialize;
use std::path::Path;

/// Claude Code writes one JSONL per session under ~/.claude/projects/…,
/// with the Anthropic usage object on every assistant message. One call
/// streams as one line per content block, each repeating the call's ids and
/// usage; the batch keeps the last of them.
pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let root = home.join(".claude/projects");
    if !root.exists() {
        return Ok(0);
    }
    let files = walk_ext(&root, "jsonl");
    store.ingest(|b| {
        let offsets = b.offsets("claude_code");
        for path in files {
            let key = path.display().to_string();
            let offset = offsets.get(&key).copied().unwrap_or(0);
            let is_sub_path = key.contains("subagents");
            let end = for_each_line(&path, offset, &["\"usage\":{"], |line, _| {
                if let Some(ev) = parse_line(line, is_sub_path) {
                    b.push(ev);
                }
                b.flush_if_full().map_err(|e| format!("claude insert: {e}"))
            })?;
            if end != offset {
                b.set_offset("claude_code", &key, end).map_err(|e| format!("claude cursor: {e}"))?;
            }
        }
        Ok(())
    })
}

/// The parts of a log line a call needs. Everything else in it — the message
/// content, tool input and output — is skipped by the parser, never built.
#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    timestamp: Text,
    #[serde(default, rename = "sessionId")]
    session_id: Text,
    #[serde(default)]
    cwd: Text,
    #[serde(default, rename = "requestId")]
    request_id: Text,
    #[serde(default, rename = "isSidechain")]
    is_sidechain: Flag,
    #[serde(default)]
    message: Obj<Message>,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    id: Text,
    #[serde(default)]
    model: Text,
    #[serde(default)]
    usage: Obj<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: Int,
    #[serde(default)]
    output_tokens: Int,
    #[serde(default)]
    cache_read_input_tokens: Int,
    #[serde(default)]
    cache_creation_input_tokens: Int,
    #[serde(default)]
    cache_creation: Obj<CacheCreation>,
    #[serde(default)]
    output_tokens_details: Obj<OutputDetails>,
}

#[derive(Deserialize)]
struct CacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: Int,
    #[serde(default)]
    ephemeral_1h_input_tokens: Int,
}

#[derive(Deserialize)]
struct OutputDetails {
    #[serde(default)]
    thinking_tokens: Int,
}

fn parse_line(line: &str, is_sub_path: bool) -> Option<UsageEvent> {
    let v: Line = serde_json::from_str(line).ok()?;
    let msg = v.message.0?;
    let usage = msg.usage.0?;
    let (input, output, cr, cw_total) = (
        usage.input_tokens.0.unwrap_or(0),
        usage.output_tokens.0.unwrap_or(0),
        usage.cache_read_input_tokens.0.unwrap_or(0),
        usage.cache_creation_input_tokens.0.unwrap_or(0),
    );
    // Anthropic splits cache creation by TTL: the 1-hour write bills at twice
    // the input rate where the 5-minute write bills at 1.25x. `cache_write_tokens`
    // keeps the whole write so token totals are unaffected; the 1-hour part is
    // the informational subset pricing surcharges, the same shape reasoning
    // tokens have inside output. Older log lines carry only the total, so
    // their split is unknown (NULL) and everything prices at the 5-minute rate.
    let cc = usage.cache_creation.0.as_ref();
    let cw_1h = cc.and_then(|c| c.ephemeral_1h_input_tokens.0);
    // A line can carry the breakdown without the top-level total; reconstruct
    // it from the parts rather than drop the write.
    let cw = if cw_total > 0 {
        cw_total
    } else {
        cc.and_then(|c| c.ephemeral_5m_input_tokens.0).unwrap_or(0) + cw_1h.unwrap_or(0)
    };
    if input + output + cr + cw == 0 {
        return None; // empty "usage":{} sidechain markers
    }
    let ts = v.timestamp.0.as_deref().and_then(parse_ts_ms)?;
    let msg_id = msg.id.0.as_deref().unwrap_or("");
    let request_id = v.request_id.0.as_deref().unwrap_or("");
    let source_event_id = if !msg_id.is_empty() || !request_id.is_empty() {
        format!("{msg_id}:{request_id}")
    } else {
        format!("h{:x}", fnv1a64(line))
    };
    Some(UsageEvent {
        source: Source::ClaudeCode,
        source_event_id,
        ts,
        session_id: v.session_id.0,
        project: v.cwd.0,
        provider: Some("anthropic".into()),
        provider_name: None,
        model: msg.model.0.as_deref().map(clean_model),
        input_tokens: input,
        output_tokens: output,
        reasoning_tokens: usage.output_tokens_details.0.and_then(|d| d.thinking_tokens.0),
        cache_read_tokens: cr,
        cache_write_tokens: cw,
        cache_write_1h_tokens: cw_1h,
        duration_ms: None,
        ttft_ms: None,
        is_subagent: is_sub_path || v.is_sidechain.0.unwrap_or(false),
        // Harnesses report real usage; nothing here is guessed.
        estimated: false,
        purpose: None, outcome: None, workspace: None, subagent_id: None, mode: None,
    })
}

fn fnv1a64(data: &str) -> u64 {
    const OFFSET: u64 = 14695981039346656037;
    const PRIME: u64 = 1099511628211;
    let mut h = OFFSET;
    for b in data.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{fixture, test_home, test_store};

    fn seed(home: &Path) {
        let dir = home.join(".claude/projects/-Users-jack-proj");
        std::fs::create_dir_all(&dir).unwrap();
        let src = std::fs::read_to_string(fixture("claude_sample.jsonl")).unwrap();
        // first line lacks a trailing newline to exercise partial-line retry
        std::fs::write(dir.join("sess-a.jsonl"), src).unwrap();
    }

    #[test]
    fn parses_usage_and_skips_empty() {
        let home = test_home("claude");
        let store = test_store("claude");
        seed(&home);
        let n = collect(&store, &home).unwrap();
        assert_eq!(n, 1);
        let (input, output, cr, cw, reasoning, sub): (i64, i64, i64, i64, i64, i64) = store
            .read_conn()
            .query_row(
                "SELECT input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        COALESCE(reasoning_tokens,0), is_subagent
                 FROM usage_event",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!((input, output, cr, cw, reasoning, sub), (10, 100, 300, 200, 42, 0));
        let model: String = store
            .read_conn()
            .query_row("SELECT model FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(model, "claude-opus-5");
        // nothing new on an immediate re-run
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }


    #[test]
    fn splits_cache_writes_by_ttl() {
        let line = r#"{"type":"assistant","sessionId":"sess-t","cwd":"/Users/jack/proj","timestamp":"2026-08-01T10:00:05.000Z","requestId":"req-t","message":{"id":"msg_t","model":"claude-opus-5","usage":{"input_tokens":10,"output_tokens":100,"cache_creation_input_tokens":200,"cache_read_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":50,"ephemeral_1h_input_tokens":150}}}}"#;
        let ev = parse_line(line, false).unwrap();
        // cache_write_tokens keeps the whole write; the 1-hour part is the
        // informational subset pricing surcharges
        assert_eq!(ev.cache_write_tokens, 200);
        assert_eq!(ev.cache_write_1h_tokens, Some(150));
        // no breakdown: the split is unknown, not zero
        let line = r#"{"type":"assistant","sessionId":"sess-t","cwd":"/Users/jack/proj","timestamp":"2026-08-01T10:00:05.000Z","requestId":"req-t","message":{"id":"msg_t","model":"claude-opus-5","usage":{"input_tokens":10,"output_tokens":100,"cache_creation_input_tokens":200,"cache_read_input_tokens":300}}}"#;
        let ev = parse_line(line, false).unwrap();
        assert_eq!(ev.cache_write_tokens, 200);
        assert_eq!(ev.cache_write_1h_tokens, None);
    }

    #[test]
    fn parses_namespaced_proxy_models() {
        let line = r#"{"type":"assistant","sessionId":"sess-b","cwd":"/Users/jack/proj","timestamp":"2026-08-01T10:00:05.000Z","requestId":"req-1","version":"2.0.1","isSidechain":false,"message":{"id":"msg_1","model":"anthropic/claude-sonnet-4.5","usage":{"input_tokens":10,"output_tokens":100}}}"#;
        let ev = parse_line(line, false).unwrap();
        assert_eq!(ev.model.as_deref(), Some("claude-sonnet-4.5"));
    }
}
