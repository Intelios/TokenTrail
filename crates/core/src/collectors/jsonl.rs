//! Streaming reads of append-only JSONL logs.
//!
//! A harness log can be hundreds of megabytes (a long Claude Code session, a
//! Codex rollout full of tool output), and only a few lines in it carry usage.
//! [`for_each_line`] walks it one line at a time with a reused buffer, so a first
//! read costs one line of memory rather than one file, and lines without usage
//! are skipped before anything parses them.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Hand `f` every complete line of `path` from byte `offset` on that contains one
/// of `wanted` (every line when `wanted` is empty), with the offset just past that
/// line. Returns the offset just past the last complete line, which is where the
/// next read starts.
///
/// A half-written last line is left for the next read, and a file shorter than
/// `offset` (truncated or replaced) returns 0 so the next read starts over. Line endings (`\n` or `\r\n`) are stripped, and a line
/// that is not UTF-8 is skipped rather than stalling the file.
pub fn for_each_line(
    path: &Path,
    offset: u64,
    wanted: &[&str],
    f: impl FnMut(&str, u64) -> Result<(), String>,
) -> Result<u64, String> {
    let len = std::fs::metadata(path).map_err(|e| format!("read {}: {e}", path.display()))?.len();
    if len < offset {
        return Ok(0);
    }
    // Only what was there when the read began: a line still being appended is
    // cut short by the limit, has no newline yet, and waits for the next read.
    lines_between(path, offset, len, wanted, f)
}

/// [`for_each_line`] over the bytes `start..end` only: the lines that end
/// before `end`, with the first one read from `start` even if `start` falls
/// mid-line (the caller decides whether a partial first line counts).
pub fn lines_between(
    path: &Path,
    start: u64,
    end: u64,
    wanted: &[&str],
    mut f: impl FnMut(&str, u64) -> Result<(), String>,
) -> Result<u64, String> {
    if end <= start {
        return Ok(start);
    }
    let read_err = |e: std::io::Error| format!("read {}: {e}", path.display());
    let mut file = File::open(path).map_err(read_err)?;
    file.seek(SeekFrom::Start(start)).map_err(read_err)?;
    let offset = start;
    let mut reader = BufReader::with_capacity(64 * 1024, file.take(end - start));
    let mut line = Vec::new();
    let mut pos = offset;
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line).map_err(read_err)?;
        if n == 0 || line.last() != Some(&b'\n') {
            return Ok(pos);
        }
        pos += n as u64;
        let Ok(text) = std::str::from_utf8(&line) else { continue };
        let text = text.strip_suffix('\n').unwrap_or(text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        if wanted.is_empty() || wanted.iter().any(|w| text.contains(w)) {
            f(text, pos)?;
        }
    }
}

/// A field read the way `Value::as_str` reads it: a string, or nothing at all
/// when the field is missing or holds anything else. Typed log structs use it so
/// that an odd value drops one field, as the untyped reader did, not the line.
#[derive(Debug, Default)]
pub struct Text(pub Option<String>);

impl<'de> serde::Deserialize<'de> for Text {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Text(match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(s) => Some(s),
            _ => None,
        }))
    }
}

/// A field read the way `Value::as_i64` reads it.
#[derive(Debug, Default)]
pub struct Int(pub Option<i64>);

impl<'de> serde::Deserialize<'de> for Int {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Int(serde_json::Value::deserialize(d)?.as_i64()))
    }
}

/// A field read the way `Value::as_bool` reads it.
#[derive(Debug, Default)]
pub struct Flag(pub Option<bool>);

impl<'de> serde::Deserialize<'de> for Flag {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Flag(serde_json::Value::deserialize(d)?.as_bool()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::test_home;

    fn lines(path: &Path, offset: u64, wanted: &[&str]) -> (Vec<String>, u64) {
        let mut seen = Vec::new();
        let end = for_each_line(path, offset, wanted, |l, _| {
            seen.push(l.to_string());
            Ok(())
        })
        .unwrap();
        (seen, end)
    }

    #[test]
    fn reads_complete_lines_and_leaves_a_half_written_one() {
        let dir = test_home("jsonl-tail");
        let path = dir.join("a.jsonl");
        let body = "{\"a\":1}\n{\"usage\":{}}\r\n\n{\"half\":";
        std::fs::write(&path, body).unwrap();
        let (seen, end) = lines(&path, 0, &[]);
        assert_eq!(seen, vec!["{\"a\":1}", "{\"usage\":{}}", ""]);
        assert_eq!(end, 23, "just past the last newline");
        assert_eq!(
            lines(&path, end, &[]),
            (vec![], end),
            "nothing new, nothing moves"
        );
        // the half-written line is picked up once it is finished
        std::fs::write(&path, format!("{body}2}}\n")).unwrap();
        let (seen, end2) = lines(&path, end, &[]);
        assert_eq!(seen, vec!["{\"half\":2}"]);
        assert_eq!(end2, body.len() as u64 + 3);
    }

    #[test]
    fn filters_and_reports_each_lines_end() {
        let dir = test_home("jsonl-filter");
        let path = dir.join("a.jsonl");
        std::fs::write(&path, "skip\n\"usage\":{1}\nskip\n\"usage\":{2}\n").unwrap();
        let mut ends = Vec::new();
        let end = for_each_line(&path, 0, &["\"usage\":{"], |l, at| {
            ends.push((l.to_string(), at));
            Ok(())
        })
        .unwrap();
        assert_eq!(ends, vec![("\"usage\":{1}".into(), 17), ("\"usage\":{2}".into(), 34)]);
        assert_eq!(end, 34);
    }

    #[test]
    fn truncation_starts_over_and_bad_utf8_is_skipped() {
        let dir = test_home("jsonl-trunc");
        let path = dir.join("a.jsonl");
        std::fs::write(&path, b"ok\n\xff\xfe\nok2\n").unwrap();
        let (seen, end) = lines(&path, 0, &[]);
        assert_eq!(seen, vec!["ok", "ok2"]);
        assert_eq!(end, 10);
        std::fs::write(&path, "x\n").unwrap();
        assert_eq!(lines(&path, end, &[]), (vec![], 0));
    }

    #[test]
    fn a_long_line_is_read_whole() {
        let dir = test_home("jsonl-long");
        let path = dir.join("a.jsonl");
        let big = format!("{{\"usage\":{{}},\"pad\":\"{}\"}}", "x".repeat(5 * 1024 * 1024));
        std::fs::write(&path, format!("{big}\nnext\n")).unwrap();
        let (seen, _) = lines(&path, 0, &["usage"]);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].len(), big.len());
    }
}
