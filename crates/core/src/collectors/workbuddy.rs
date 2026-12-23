//! WorkBuddy AI keeps one JSONL transcript per session under
//! ~/.workbuddy-ai/projects, and a model call is one assistant `message` line,
//! or for a tool-calling step one `function_call` line, whose `providerData`
//! holds the call's ids, model and usage. A step with parallel tool calls
//! writes one `function_call` per tool; all share the call's `messageId`, and
//! only one of them carries the usage block. WorkBuddy's gateway reports every
//! model in one shape: the input total includes cached tokens and cache writes,
//! and the output includes reasoning.
//!
//! The other lines carry no usage: the context gauge, reasoning items, tool
//! results and the bookkeeping types a session is stitched together from.
use crate::collectors::jsonl::{for_each_line, Int, Obj, Text};
use crate::collectors::{clean_model, reread_once, walk_ext};
use crate::models::{Source, UsageEvent};
use crate::store::Store;
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub fn root(home: &Path) -> PathBuf {
    home.join(".workbuddy-ai/projects")
}

/// Bump FORMAT whenever what this collector stores changes; see
/// `collectors::reread_once`. Format 2 counts usage on tool-calling
/// `function_call` lines, not only assistant `message` lines.
const FORMAT: i64 = 2;

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let root = root(home);
    if !root.exists() {
        return Ok(0);
    }
    let files = walk_ext(&root, "jsonl");
    store.ingest(|b| {
        reread_once(b, "workbuddy", FORMAT, "workbuddy")?;
        let offsets = b.offsets("workbuddy");
        for path in files {
            let key = path.display().to_string();
            let offset = offsets.get(&key).copied().unwrap_or(0);
            let is_sub_path = key.contains("subagents");
            let end = for_each_line(&path, offset, &["\"inputTokens\""], |line, _| {
                if let Some(ev) = parse_line(line, is_sub_path) {
                    b.push(ev);
                }
                b.flush_if_full().map_err(|e| format!("workbuddy insert: {e}"))
            })?;
            if end != offset {
                b.set_offset("workbuddy", &key, end).map_err(|e| format!("workbuddy cursor: {e}"))?;
            }
        }
        Ok(())
    })
}

/// The parts of a transcript line a call needs. The message text and tool
/// output on the line are skipped by the parser, never built.
#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    id: Text,
    #[serde(default)]
    timestamp: Int,
    #[serde(default, rename = "type")]
    type_: Text,
    #[serde(default)]
    role: Text,
    #[serde(default, rename = "sessionId")]
    session_id: Text,
    #[serde(default)]
    cwd: Text,
    #[serde(default, rename = "providerData")]
    provider_data: Obj<ProviderData>,
}

#[derive(Deserialize)]
struct ProviderData {
    #[serde(default, rename = "messageId")]
    message_id: Text,
    #[serde(default)]
    model: Text,
    #[serde(default, rename = "requestModelId")]
    request_model_id: Text,
    #[serde(default)]
    usage: Obj<Usage>,
    #[serde(default, rename = "rawUsage")]
    raw_usage: Obj<RawUsage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default, rename = "inputTokens")]
    input: Int,
    #[serde(default, rename = "outputTokens")]
    output: Int,
    #[serde(default, rename = "inputTokensDetails")]
    input_details: Vec<Obj<CacheRead>>,
    #[serde(default, rename = "outputTokensDetails")]
    output_details: Vec<Obj<Reasoning>>,
}

#[derive(Deserialize)]
struct CacheRead {
    #[serde(default)]
    cached_tokens: Int,
}

#[derive(Deserialize)]
struct Reasoning {
    #[serde(default)]
    reasoning_tokens: Int,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(default)]
    cache_creation_input_tokens: Int,
    #[serde(default)]
    prompt_cache_write_tokens: Int,
}

fn parse_line(line: &str, is_sub_path: bool) -> Option<UsageEvent> {
    let v: Line = serde_json::from_str(line).ok()?;
    let is_call = match v.type_.0.as_deref() {
        Some("message") => v.role.0.as_deref() == Some("assistant"),
        Some("function_call") => true,
        _ => false,
    };
    if !is_call {
        return None;
    }
    let pd = v.provider_data.0?;
    let u = pd.usage.0?;
    let raw = pd.raw_usage.0;
    let all_input = u.input.0.unwrap_or(0);
    let cr = u
        .input_details
        .first()
        .and_then(|d| d.0.as_ref())
        .and_then(|d| d.cached_tokens.0)
        .unwrap_or(0);
    // The gateway spells a cache write two ways; either is the whole write.
    let cw = [raw.as_ref().map(|r| &r.cache_creation_input_tokens), raw.as_ref().map(|r| &r.prompt_cache_write_tokens)]
        .into_iter()
        .flatten()
        .filter_map(|n| n.0)
        .find(|n| *n > 0)
        .unwrap_or(0);
    let output = u.output.0.unwrap_or(0);
    let reasoning = u
        .output_details
        .first()
        .and_then(|d| d.0.as_ref())
        .and_then(|d| d.reasoning_tokens.0);
    let input = (all_input - cr - cw).max(0);
    if input + output + cr + cw == 0 {
        return None;
    }
    let ts = v.timestamp.0?;
    let model = pd.model.0.or(pd.request_model_id.0).as_deref().map(clean_model);
    let session = v.session_id.0.unwrap_or_default();
    // The id of the model response names the call, so a usage line written
    // later for the same call (a late billing update) is not a second event.
    let source_event_id = match (pd.message_id.0, v.id.0) {
        (Some(id), _) if !id.is_empty() => id,
        (_, Some(id)) if !id.is_empty() => format!("{session}:{id}"),
        _ => format!("{session}:{:x}", fnv1a64(line)),
    };
    Some(UsageEvent {
        source: Source::Workbuddy,
        source_event_id,
        ts,
        session_id: (!session.is_empty()).then_some(session),
        project: v.cwd.0,
        provider: Some("workbuddy".into()),
        provider_name: None,
        model,
        input_tokens: input,
        output_tokens: output,
        reasoning_tokens: reasoning,
        cache_read_tokens: cr,
        cache_write_tokens: cw,
        cache_write_1h_tokens: None,
        duration_ms: None,
        ttft_ms: None,
        is_subagent: is_sub_path,
        // WorkBuddy reports the provider's counts; nothing here is guessed.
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
    use std::collections::HashMap;
    use std::path::PathBuf;

    type Row = (i64, i64, i64, i64, i64, i64, i64, String);

    /// `(ts, input, output, reasoning, cache_read, cache_write, is_subagent, model)`
    fn rows(store: &Store) -> Vec<Row> {
        store
            .read_conn()
            .prepare(
                "SELECT ts, input_tokens, output_tokens, COALESCE(reasoning_tokens,0),
                        cache_read_tokens, cache_write_tokens, is_subagent, model
                 FROM usage_event WHERE source = 'workbuddy' ORDER BY ts",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn transcript(home: &Path) -> PathBuf {
        let dir = home.join(".workbuddy-ai/projects/Users-jack-proj");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("sess-a.jsonl")
    }

    fn seed(home: &Path) -> PathBuf {
        let path = transcript(home);
        let src = std::fs::read_to_string(fixture("workbuddy_sample.jsonl")).unwrap();
        std::fs::write(&path, src).unwrap();
        path
    }

    const CALL: &str = r#"{"id":"i1","timestamp":1798057833723,"type":"message","role":"assistant","sessionId":"s","cwd":"/p","providerData":{"messageId":"m1","model":"hy4","requestModelId":"hy4std","usage":{"requests":1,"inputTokens":1000,"outputTokens":10,"totalTokens":1010,"inputTokensDetails":[{"cached_tokens":200}],"outputTokensDetails":[{"reasoning_tokens":4}]},"rawUsage":{"prompt_tokens":1000,"completion_tokens":10,"cache_creation_input_tokens":0,"prompt_cache_write_tokens":300}}}"#;

    /// A tool-calling step writes its usage on one `function_call` line, with
    /// no assistant `message` line for that step at all.
    const TOOL_CALL: &str = r#"{"id":"i2","timestamp":1798057834723,"type":"function_call","callId":"TaskCreate_0","name":"TaskCreate","arguments":"{}","sessionId":"s","cwd":"/p","providerData":{"messageId":"m2","model":"hy4","requestModelId":"hy4std","usage":{"requests":1,"inputTokens":1000,"outputTokens":10,"totalTokens":1010,"inputTokensDetails":[{"cached_tokens":200}],"outputTokensDetails":[{"reasoning_tokens":4}]},"rawUsage":{"prompt_tokens":1000,"completion_tokens":10,"cache_creation_input_tokens":0,"prompt_cache_write_tokens":300}}}"#;

    /// The other `function_call` lines of the same parallel step carry no usage.
    const PARALLEL_TOOL_CALL: &str = r#"{"id":"i3","timestamp":1798057834724,"type":"function_call","callId":"TaskCreate_1","name":"TaskCreate","arguments":"{}","sessionId":"s","cwd":"/p","providerData":{"messageId":"m2","model":"hy4","requestModelId":"hy4std"}}"#;

    #[test]
    fn measured_counts_keep_cache_reads_and_writes_out_of_input() {
        let home = test_home("workbuddy");
        let store = test_store("workbuddy");
        let path = seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 4);
        // (ts, input, output, reasoning, cache read, cache write, subagent, model)
        assert_eq!(
            rows(&store),
            vec![
                (1798057833723, 28765 - 13312, 253, 182, 13312, 0, 0, "kimi-k3.2-flash".into()),
                (1798057904893, 29305 - 17920, 98, 66, 17920, 0, 0, "kimi-k3.2-flash".into()),
                (1798058617925, 31139, 285, 235, 0, 0, 0, "deepseek-v4.1-flash".into()),
                (1798058625170, 30485, 207, 132, 0, 0, 0, "hy4-flash-free".into()),
            ]
        );
        // A call still being written waits for the next read, whole.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}\n{}", &CALL[..70])).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        std::fs::write(&path, format!("{text}\n{CALL}\n")).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let rows = rows(&store);
        assert_eq!(rows.len(), 5);
        // The name on the call, not the product id picked in the app (hy4flash-free).
        assert!(rows.iter().any(|r| r.7 == "hy4-flash-free"));
        let (project, sub): (String, i64) = store
            .read_conn()
            .query_row("SELECT project, is_subagent FROM usage_event WHERE model = 'hy4-flash-free'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((project.as_str(), sub), ("/Users/jack/WorkBuddy AI/chat", 0));
        assert_eq!(store.read_conn().query_row("SELECT COUNT(*) FROM usage_event WHERE estimated <> 0 OR reasoning_tokens IS NULL", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        // nothing new on an immediate re-run
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    #[test]
    fn a_truncated_file_is_reread_without_duplicates() {
        let home = test_home("workbuddy-truncate");
        let store = test_store("workbuddy-truncate");
        let path = seed(&home);
        collect(&store, &home).unwrap();
        let shorter = std::fs::read_to_string(fixture("workbuddy_sample.jsonl")).unwrap();
        std::fs::write(&path, shorter.lines().take(12).collect::<Vec<_>>().join("\n") + "\n").unwrap();
        // The file is read again from its start: the two calls it still holds
        // are the ones already stored, so nothing counts as new.
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let count: i64 = store.read_conn().query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 4, "history is kept and nothing is counted twice");
    }

    #[test]
    fn subagent_calls_are_their_own_events() {
        let home = test_home("workbuddy-subagent");
        let store = test_store("workbuddy-subagent");
        let dir = home.join(".workbuddy-ai/projects/Users-jack-proj/sess-a/subagents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("agent-researcher.jsonl"), format!("{CALL}\n")).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(rows(&store)[0].6, 1);
    }

    #[test]
    fn tool_call_steps_are_calls_too() {
        let ev = parse_line(TOOL_CALL, false).unwrap();
        assert_eq!((ev.cache_write_tokens, ev.cache_read_tokens, ev.input_tokens), (300, 200, 500));
        assert_eq!(ev.reasoning_tokens, Some(4));
        assert_eq!(ev.source_event_id, "m2");
        assert_eq!(ev.model.as_deref(), Some("hy4"));
        // The rest of a parallel step's function_call lines carry no usage.
        assert!(parse_line(PARALLEL_TOOL_CALL, false).is_none());
        // Tool results never name a call.
        let result = TOOL_CALL.replace("\"type\":\"function_call\"", "\"type\":\"function_call_result\"");
        assert!(parse_line(&result, false).is_none());

        let home = test_home("workbuddy-tool-call");
        let store = test_store("workbuddy-tool-call");
        let path = transcript(&home);
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n{}\n",
                CALL.replace("\"/p\"", "\"/Users/jack/proj\""),
                TOOL_CALL.replace("\"/p\"", "\"/Users/jack/proj\""),
                PARALLEL_TOOL_CALL.replace("\"/p\"", "\"/Users/jack/proj\""),
            ),
        )
        .unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let rows = rows(&store);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].0, 1798057834723);
        let (project, sub): (String, i64) = store
            .read_conn()
            .query_row("SELECT project, is_subagent FROM usage_event WHERE source_event_id = 'm2'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((project.as_str(), sub), ("/Users/jack/proj", 0));
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// An install that synced before format 2 skipped the already-read
    /// `function_call` lines; one re-read picks them up without duplicating
    /// the calls it had stored.
    #[test]
    fn format_2_rereads_tool_call_steps_once() {
        let home = test_home("workbuddy-format");
        let store = test_store("workbuddy-format");
        let path = transcript(&home);
        std::fs::write(&path, format!("{CALL}\n")).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}{TOOL_CALL}\n")).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        store.set_offset("workbuddy", &path.display().to_string(), len);
        store.set_watermark("workbuddy_format", 1);
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(rows(&store).len(), 2);
        assert_eq!(store.get_watermark("workbuddy_format"), FORMAT);
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    #[test]
    fn a_cache_write_leaves_the_uncached_input() {
        let ev = parse_line(CALL, false).unwrap();
        assert_eq!((ev.cache_write_tokens, ev.cache_read_tokens, ev.input_tokens), (300, 200, 500));
        assert_eq!(ev.reasoning_tokens, Some(4));
        assert_eq!(ev.source_event_id, "m1");
        assert_eq!(ev.model.as_deref(), Some("hy4"));
        // no name on the call: the picked product id names the model
        let picked = CALL.replace("\"model\":\"hy4\",", "");
        assert_eq!(parse_line(&picked, false).unwrap().model.as_deref(), Some("hy4std"));
        // the other spelling of a cache write is the same write
        let anthropic_spelled = CALL.replace(
            "\"cache_creation_input_tokens\":0,\"prompt_cache_write_tokens\":300",
            "\"cache_creation_input_tokens\":300,\"prompt_cache_write_tokens\":0",
        );
        assert_eq!(parse_line(&anthropic_spelled, false).unwrap().cache_write_tokens, 300);
    }

    #[test]
    fn lines_without_a_measured_call_are_skipped() {
        // a user message, even one that carries a call's fields
        assert!(parse_line(&CALL.replace("\"assistant\"", "\"user\""), false).is_none());
        // a user message's function_call-like line does not count either
        let user_tool = TOOL_CALL.replace("\"function_call\"", "\"message\"");
        assert!(parse_line(&user_tool, false).is_none());
        // the usage line a late billing update writes for a call already read
        assert!(parse_line(&CALL.replace("\"type\":\"message\"", "\"type\":\"model-usage\""), false).is_none());
        // a call that used nothing
        let empty = CALL
            .replace("\"inputTokens\":1000", "\"inputTokens\":0")
            .replace("\"outputTokens\":10,", "\"outputTokens\":0,")
            .replace("\"cached_tokens\":200", "\"cached_tokens\":0")
            .replace("\"prompt_cache_write_tokens\":300", "\"prompt_cache_write_tokens\":0");
        assert!(parse_line(&empty, false).is_none());
        // no usage block, or no time
        let cut = CALL.replace("\"usage\":{", "\"x\":{");
        assert!(parse_line(&cut, false).is_none());
        assert!(parse_line(&CALL.replace("\"timestamp\":1798057833723,", ""), false).is_none());
        // without a message id, the line's own id names the event
        assert_eq!(parse_line(&CALL.replace("\"messageId\":\"m1\",", ""), false).unwrap().source_event_id, "s:i1");
    }

    #[test]
    fn absent_app_is_a_no_op() {
        let home = test_home("workbuddy-absent");
        let store = test_store("workbuddy-absent");
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(rows(&store).len(), 0);
    }

    /// Reads the WorkBuddy user's own files into a temporary database, and,
    /// while WorkBuddy still keeps its runtime logs, checks every call against
    /// the one WorkBuddy logged for it.
    #[test]
    #[ignore = "reads the WorkBuddy user's own files; set WORKBUDDY_TEST_HOME"]
    fn local_workbuddy_history() {
        let home = PathBuf::from(
            std::env::var("WORKBUDDY_TEST_HOME").expect("set WORKBUDDY_TEST_HOME to the WorkBuddy user's home"),
        );
        let store = test_store("workbuddy-local-smoke");
        assert!(collect(&store, &home).unwrap() > 0);
        assert_eq!(collect(&store, &home).unwrap(), 0, "a second read finds nothing new");

        let calls = store
            .read_conn()
            .prepare(
                "SELECT source_event_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        cost_usd
                 FROM usage_event WHERE source = 'workbuddy'",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, Option<f64>>(5)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>();

        let mut logged = HashMap::new();
        for log in walk_ext(&home.join(".workbuddy-ai/logs"), "log") {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            for line in text.lines().filter(|l| l.contains("agent.model_call.completed")) {
                let Some(json) = line.find("] {").map(|i| &line[i + 2..]) else { continue };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { continue };
                let count = |key: &str| v[key].as_i64().unwrap_or(0);
                logged.insert(
                    v["conversation_message_id"].as_str().unwrap_or_default().to_string(),
                    (count("input_tokens"), count("output_tokens"), count("cached_read_tokens"), count("cached_write_tokens")),
                );
            }
        }
        let matched = calls.iter().filter(|c| logged.contains_key(&c.0)).count();
        for (id, input, output, cache_read, cache_write, _) in &calls {
            if let Some((logged_input, logged_output, logged_read, logged_write)) = logged.get(id) {
                assert_eq!((input + cache_read + cache_write, *output, *cache_read, *cache_write), (*logged_input, *logged_output, *logged_read, *logged_write), "{id}");
            }
        }
        println!("WorkBuddy local: {} calls, {} still in WorkBuddy's logs, all agreeing", calls.len(), matched);
        println!("WorkBuddy list-price total: ${:.4}", calls.iter().filter_map(|c| c.5).sum::<f64>());
        assert!(calls.iter().all(|c| c.5.is_some()), "every call is priced at list");
        assert!(logged.is_empty() || matched > 0, "the logs name calls, but none of those read");
    }

    #[test]
    fn source_is_registered() {
        let home = test_home("workbuddy-status");
        std::fs::create_dir_all(root(&home)).unwrap();
        let status = crate::collectors::source_status(&home).into_iter().find(|s| s.source == "workbuddy").unwrap();
        assert!(status.found);
        assert_eq!(status.display, "WorkBuddy");
        assert_eq!(status.path, root(&home).display().to_string());
        assert_eq!(Source::from_str("workbuddy"), Some(Source::Workbuddy));
        assert_eq!(serde_json::to_string(&Source::Workbuddy).unwrap(), "\"workbuddy\"");
    }
}
