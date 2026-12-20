//! DeepSeek Harness (DeepSeek's own coding agent) keeps one session per folder
//! under ~/.dsh/sessions, as a run of zstd frames over a JSONL event log. The
//! first line is the session header (`id`, `cwd`, `origin`); a model call is an
//! `assistant/message` carrying the provider's usage object. A subagent runs as
//! its own session file linked by `parentSession`, so its calls are counted
//! once, from its own file.
//!
//! The file is rewritten whole as it grows, so there is no byte offset to tail:
//! a per-file mtime watermark skips files that have not changed, and re-reads
//! upsert on (session id, message id). The folder name ("--Users-jack-…--") is
//! a lossy encoding, so the project comes from the header's `cwd`, never from
//! the path. The credentials file, `storages/` and the Electron profile are
//! deliberately not read.
use crate::collectors::jsonl::{Int, Obj, Text};
use crate::collectors::{clean_model, mtime_ns, walk_depth2_named};
use crate::models::{Source, UsageEvent};
use crate::store::{Batch, Store};
use ruzstd::decoding::StreamingDecoder;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

pub fn root(home: &Path) -> PathBuf {
    home.join(".dsh/sessions")
}

/// The lines a session read acts on: its header and model calls. Everything
/// else (messages, tool calls and their output) is skipped unparsed.
const WANTED: &[&str] = &["\"session\"", "assistant/message"];

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let root = root(home);
    if !root.exists() {
        return Ok(0);
    }
    let files = walk_depth2_named(&root, "session.v4.jsonl.zstd");
    if files.is_empty() {
        return Ok(0);
    }
    let mut errors = Vec::new();
    let processed = store.ingest(|b| {
        let watermarks = b.watermarks_prefix("deepseek_harness:mtime:");
        for path in &files {
            if let Err(e) = collect_file(b, path, &watermarks) {
                errors.push(e);
            }
        }
        Ok(())
    })?;
    if errors.is_empty() {
        Ok(processed)
    } else {
        Err(format!(
            "DeepSeek Harness: {} session(s) need attention. {}",
            errors.len(),
            errors[0]
        ))
    }
}

fn collect_file(
    b: &mut Batch<'_>,
    path: &Path,
    watermarks: &HashMap<String, i64>,
) -> Result<(), String> {
    let key = path.display().to_string();
    let watermark = format!("deepseek_harness:mtime:{key}");
    let mtime = mtime_ns(path);
    if mtime > 0 && mtime <= watermarks.get(&watermark).copied().unwrap_or(0) {
        return Ok(());
    }
    let mut session = Session::default();
    let read = decode_lines(path, WANTED, |line| session.line(line))?;
    if !read.any && !read.complete {
        return Err("Session data did not decompress.".into());
    }
    let folder_id = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let Session {
        id,
        project,
        is_subagent,
        calls,
    } = session;
    let session_id = if id.is_empty() {
        folder_id.to_string()
    } else {
        id
    };
    if session_id.is_empty() {
        return Ok(());
    }
    for c in calls {
        b.push(UsageEvent {
            source: Source::DeepseekHarness,
            source_event_id: format!("{session_id}:{}", c.message_id),
            ts: c.ts,
            session_id: Some(session_id.clone()),
            project: project.clone(),
            provider: c.provider,
            provider_name: None,
            model: Some(clean_model(&c.model)),
            input_tokens: c.input,
            output_tokens: c.output,
            reasoning_tokens: None,
            cache_read_tokens: c.cache_read,
            // The harness reports no separate cache-write count.
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent,
            // The provider reported these counts; nothing here is guessed.
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        });
    }
    let stored = |e: rusqlite::Error| format!("insert session: {e}");
    if read.complete {
        b.set_watermark(&watermark, mtime).map_err(stored)?;
    }
    b.flush_if_full().map_err(stored)
}

/// What a session read got through.
struct Decoded {
    /// Some bytes decompressed.
    any: bool,
    /// Every frame decompressed; false keeps the file due for another read.
    complete: bool,
}

/// Decompress the session frame by frame and hand `f` each complete line that
/// contains one of `wanted`, as soon as it ends: memory is one frame window and
/// one line, never the whole log. Sessions are written as one frame per appended
/// batch, so a single `StreamingDecoder` stops after the first; a truncated write
/// stops at the break, with the lines before it already handed on. A last line
/// with no newline is left for the next read, like `jsonl::for_each_line`'s.
fn decode_lines(path: &Path, wanted: &[&str], mut f: impl FnMut(&str)) -> Result<Decoded, String> {
    let file = std::fs::File::open(path).map_err(|_| "Could not read session.".to_string())?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = vec![0u8; 64 * 1024];
    let mut line: Vec<u8> = Vec::new();
    let mut read = Decoded {
        any: false,
        complete: false,
    };
    let finders: Vec<memchr::memmem::Finder<'_>> = wanted
        .iter()
        .map(|w| memchr::memmem::Finder::new(w.as_bytes()))
        .collect();
    let mut emit = |raw: &[u8]| {
        if finders.iter().any(|finder| finder.find(raw).is_some()) {
            let text = String::from_utf8_lossy(raw);
            f(&text);
        }
    };
    loop {
        match reader.fill_buf() {
            Ok([]) => break,
            Ok(_) => {}
            Err(_) => return Ok(read),
        }
        let Ok(mut decoder) = StreamingDecoder::new(&mut reader) else {
            return Ok(read);
        };
        loop {
            match decoder.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    read.any = true;
                    let mut rest = &buf[..n];
                    while let Some(i) = memchr::memchr(b'\n', rest) {
                        if line.is_empty() {
                            emit(&rest[..i]);
                        } else {
                            line.extend_from_slice(&rest[..i]);
                            emit(&line);
                            line.clear();
                        }
                        rest = &rest[i + 1..];
                    }
                    if !rest.is_empty() {
                        line.extend_from_slice(rest);
                    }
                }
                Err(_) => return Ok(read),
            }
        }
    }
    read.complete = true;
    Ok(read)
}

struct Call {
    ts: i64,
    message_id: String,
    provider: Option<String>,
    model: String,
    input: i64,
    output: i64,
    cache_read: i64,
}

#[derive(Default)]
struct Session {
    id: String,
    project: Option<String>,
    is_subagent: bool,
    calls: Vec<Call>,
}

/// The parts of a log line a session read uses; message bodies are skipped by
/// the parser, never built.
#[derive(Deserialize)]
struct Line {
    #[serde(default, rename = "type")]
    kind: Text,
    #[serde(default)]
    id: Text,
    #[serde(default)]
    cwd: Text,
    #[serde(default)]
    origin: Text,
    #[serde(default, rename = "delegationDepth")]
    depth: Int,
    #[serde(default)]
    time: Int,
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Data {
    #[serde(default)]
    usage: Obj<Usage>,
    #[serde(default)]
    message: Obj<Message>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default, rename = "inputTokens")]
    input_tokens: Int,
    #[serde(default, rename = "outputTokens")]
    output_tokens: Int,
    #[serde(default, rename = "cacheReadTokens")]
    cache_read_tokens: Int,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    id: Text,
    #[serde(default)]
    source: Obj<CallSource>,
}

#[derive(Deserialize)]
struct CallSource {
    #[serde(default)]
    model: Text,
    #[serde(default)]
    provider: Text,
}

impl Session {
    /// Read what one log line says about the session, or the model call it
    /// records. Unknown event types, and assistant messages with no measured
    /// usage, are skipped.
    fn line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Line>(line) else {
            return;
        };
        match v.kind.0.as_deref().unwrap_or("") {
            "session" => {
                self.id = v.id.0.unwrap_or_default();
                self.project = v.cwd.0.filter(|cwd| !cwd.is_empty());
                // A subagent session says so either way; keep both signals.
                self.is_subagent =
                    v.origin.0.as_deref() == Some("subagent") || v.depth.0.unwrap_or(0) > 0;
            }
            "assistant/message" => {
                if let Some(call) = parse_call(v.time.0, v.data) {
                    self.calls.push(call);
                }
            }
            _ => {}
        }
    }
}

/// Every call one decompressed log records (tests feed text straight in).
#[cfg(test)]
fn parse_session(text: &str) -> Session {
    let mut session = Session::default();
    for line in text
        .lines()
        .filter(|l| WANTED.iter().any(|w| l.contains(w)))
    {
        session.line(line);
    }
    session
}

fn parse_call(time: Option<i64>, data: Option<Data>) -> Option<Call> {
    let data = data?;
    let usage = data.usage.0?;
    let message = data.message.0?;
    let ts = time?;
    let message_id = message.id.0.unwrap_or_default();
    let (model, provider) = match message.source.0 {
        Some(s) => (s.model.0.unwrap_or_default(), s.provider.0),
        None => (String::new(), None),
    };
    let (input, output, cache_read) = (
        usage.input_tokens.0.unwrap_or(0),
        usage.output_tokens.0.unwrap_or(0),
        usage.cache_read_tokens.0.unwrap_or(0),
    );
    if ts <= 0
        || message_id.is_empty()
        || model.is_empty()
        || [input, output, cache_read].iter().any(|n| *n < 0)
        || input + output + cache_read == 0
    {
        return None;
    }
    Some(Call {
        ts,
        message_id,
        provider,
        model,
        input,
        output,
        cache_read,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{test_home, test_store};
    use ruzstd::encoding::{compress_to_vec, CompressionLevel};
    use serde_json::{json, Value};
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};

    fn frame(line: &Value) -> Vec<u8> {
        compress_to_vec(format!("{line}\n").as_bytes(), CompressionLevel::Fastest)
    }

    fn header(id: &str, cwd: &str, subagent: bool) -> Value {
        if subagent {
            json!({"type":"session","version":4,"id":id,"createdAt":1,"cwd":cwd,
                   "parentSession":"session-main","isSeeded":false,"origin":"subagent",
                   "delegationDepth":1,"agentPreset":"standard"})
        } else {
            json!({"type":"session","version":4,"id":id,"createdAt":1,"cwd":cwd,
                   "isSeeded":false,"delegationDepth":0,"agentPreset":"standard"})
        }
    }

    fn call(id: &str, ts: i64, input: i64, output: i64, cache_read: i64) -> Value {
        json!({"type":"assistant/message","seq":7,"time":ts,"data":{
            "turn":1,"step":1,
            "message":{"role":"assistant","content":[{"type":"text","text":"ok"}],
                       "source":{"kind":"model","provider":"ollama",
                                 "model":"deepseek-v4.1-flash:1017"},
                       "id":id},
            "usage":{"inputTokens":input,"outputTokens":output,
                     "totalTokens":input+output+cache_read,"cacheReadTokens":cache_read}
        }})
    }

    /// One frame per line, the way the app appends.
    fn session_bytes(header: &Value, lines: &[Value]) -> Vec<u8> {
        let mut bytes = frame(header);
        for line in lines {
            bytes.extend(frame(line));
        }
        bytes
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn session_path(home: &Path, folder: &str, id: &str) -> PathBuf {
        home.join(format!(".dsh/sessions/{folder}/{id}/session.v4.jsonl.zstd"))
    }

    /// A main session with two calls and a subagent session with one.
    fn seed(home: &Path) -> (PathBuf, PathBuf) {
        let main = session_bytes(
            &header("session-main", "/Users/jack/proj", false),
            &[
                json!({"type":"user/message","seq":1,"time":10,"data":{"role":"user","content":[]}}),
                call("msg-1", 1_790_000_000_000, 100, 20, 300),
                json!({"type":"tool/call","seq":3,"time":11,"data":{"name":"read"}}),
                json!({"type":"future/thing","seq":4,"time":12,"data":{"whatever":true}}),
                call("msg-2", 1_790_000_060_000, 10, 5, 0),
            ],
        );
        let sub = session_bytes(
            &header("sub-1", "/Users/jack/proj", true),
            &[call("msg-1", 1_790_000_030_000, 7, 3, 40)],
        );
        let main_path = session_path(home, "--Users-jack-proj--", "session-main");
        let sub_path = session_path(home, "--Users-jack-proj--", "sub-1");
        write(&main_path, &main);
        write(&sub_path, &sub);
        (main_path, sub_path)
    }

    fn rows(store: &Store) -> (i64, i64, i64, i64) {
        store
            .read_conn()
            .query_row(
                "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens) FROM usage_event",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
    }

    #[test]
    fn reads_measured_usage_from_main_and_subagent_sessions() {
        let home = test_home("deepseek");
        let store = test_store("deepseek");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 3);
        assert_eq!(rows(&store), (3, 117, 28, 340));
        let (model, provider, estimated, project): (String, String, i64, String) = store
            .read_conn()
            .query_row(
                "SELECT model, provider, estimated, project FROM usage_event
                 WHERE session_id='session-main' AND source_event_id='session-main:msg-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (model.as_str(), provider.as_str(), estimated, project.as_str()),
            ("deepseek-v4.1-flash:1017", "ollama", 0, "/Users/jack/proj")
        );
        // the subagent's own file flags its calls, and its twin never appears twice
        let sub: (i64, Option<String>) = store
            .read_conn()
            .query_row(
                "SELECT is_subagent, subagent_id FROM usage_event WHERE session_id='sub-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(sub, (1, None));
    }

    #[test]
    fn unchanged_files_are_skipped_and_rereads_upsert() {
        let home = test_home("deepseek-idempotent");
        let store = test_store("deepseek-idempotent");
        let (main, _) = seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 3);
        assert_eq!(collect(&store, &home).unwrap(), 0);

        // a forced re-read of the same bytes must not duplicate a call
        store.clear_watermarks("deepseek_harness:%");
        collect(&store, &home).unwrap();
        assert_eq!(rows(&store), (3, 117, 28, 340));

        // a rewritten file with new calls is picked up again
        let grown = session_bytes(
            &header("session-main", "/Users/jack/proj", false),
            &[
                call("msg-1", 1_790_000_000_000, 100, 20, 300),
                call("msg-2", 1_790_000_060_000, 10, 5, 0),
                call("msg-3", 1_790_000_120_000, 1, 1, 0),
            ],
        );
        write(&main, &grown);
        let later = SystemTime::now() + Duration::from_secs(60);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&main)
            .unwrap()
            .set_times(FileTimes::new().set_modified(later))
            .unwrap();
        // msg-1 and msg-2 come back identical and count zero; only msg-3 is new.
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(rows(&store).0, 4);
    }

    #[test]
    fn a_truncated_write_keeps_complete_lines_and_is_retried() {
        let home = test_home("deepseek-truncated");
        let store = test_store("deepseek-truncated");
        let mut prefix = session_bytes(
            &header("session-main", "/Users/jack/proj", false),
            &[
                call("msg-1", 1_790_000_000_000, 100, 20, 300),
                call("msg-2", 1_790_000_060_000, 10, 5, 0),
            ],
        );
        // A long reply leaves the last frame big enough to cut in half.
        let mut last = call("msg-3", 1_790_000_120_000, 1, 1, 0);
        last["data"]["message"]["content"] = json!([{"type": "text", "text": "x".repeat(4000)}]);
        let last_frame = frame(&last);
        let frame_start = prefix.len();
        prefix.extend(&last_frame);
        let main = session_path(&home, "--Users-jack-proj--", "session-main");
        write(&main, &prefix[..frame_start + last_frame.len() / 2]);

        assert_eq!(collect(&store, &home).unwrap(), 2);
        assert_eq!(rows(&store).0, 2);

        // The unfinished frame was never marked read, so the next sync picks it up;
        // the two complete calls are re-read unchanged and count zero.
        write(&main, &prefix);
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(rows(&store).0, 3);
    }

    /// A long session: many frames, each with a multi-megabyte tool output that
    /// crosses many decoder chunks, around the calls. Every call is read, and only
    /// the header and call lines are ever parsed.
    #[test]
    fn a_long_many_frame_session_streams_every_call() {
        let home = test_home("deepseek-long");
        let store = test_store("deepseek-long");
        let path = session_path(&home, "--Users-x-big--", "session-big");
        let filler = json!({"type":"tool/result","data":{"output":"x".repeat(3 * 1024 * 1024)}});
        let mut lines = Vec::new();
        for i in 0..40 {
            lines.push(filler.clone());
            lines.push(call(&format!("m{i}"), 1_000 + i, 10, 2, 5));
        }
        write(
            &path,
            &session_bytes(&header("session-big", "/Users/x/big", false), &lines),
        );
        assert_eq!(collect(&store, &home).unwrap(), 40);
        let (n, tokens): (i64, i64) = store
            .read_conn()
            .query_row("SELECT COUNT(*), SUM(input_tokens + output_tokens + cache_read_tokens) FROM usage_event", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((n, tokens), (40, 40 * 17));
    }

    #[test]
    fn messages_without_usage_are_not_generations() {
        let text = [
            header("session-x", "/tmp/p", false).to_string(),
            json!({"type":"assistant/message","time":5,"data":{"message":{"id":"m1",
                   "source":{"provider":"ollama","model":"deepseek-chat"}},"usage":{}}})
            .to_string(),
            json!({"type":"assistant/message","time":6,"data":{"usage":{"inputTokens":1,
                   "outputTokens":1},"message":{"id":"","source":{"model":"deepseek-chat"}}}})
            .to_string(),
            call("m3", 7, 0, 0, 0).to_string(),
            json!({"type":"assistant/message","time":8,"data":{"usage":{"inputTokens":5,
                   "outputTokens":6},"message":{"source":{"model":"deepseek-chat"}}}})
            .to_string(),
        ]
        .join("\n");
        let session = parse_session(&format!("{text}\n"));
        assert!(session.calls.is_empty());
        assert_eq!(session.project.as_deref(), Some("/tmp/p"));
    }

    #[test]
    fn data_that_does_not_decompress_is_reported() {
        let home = test_home("deepseek-broken");
        let store = test_store("deepseek-broken");
        let path = session_path(&home, "--tmp--", "session-broken");
        write(&path, b"this is not zstd");
        let err = collect(&store, &home).unwrap_err();
        assert!(err.starts_with("DeepSeek Harness: 1 session"), "{err}");
    }

    #[test]
    fn a_machine_without_the_app_is_a_no_op() {
        let home = test_home("deepseek-missing");
        let store = test_store("deepseek-missing");
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }
}
