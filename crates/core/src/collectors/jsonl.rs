//! Streaming reads of append-only JSONL logs.
//!
//! A harness log can be hundreds of megabytes (a long Claude Code session, a
//! Codex rollout full of tool output), and only a few lines in it carry usage.
//! [`for_each_line`] walks it one line at a time with a reused buffer, so a first
//! read costs one line of memory rather than one file, and lines without usage
//! are skipped before anything parses them.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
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

const CHUNK_SIZE: usize = 256 * 1024;

#[inline]
fn emit_raw(
    raw: &[u8],
    line_end_pos: u64,
    f: &mut impl FnMut(&str, u64) -> Result<(), String>,
) -> Result<(), String> {
    let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
    if let Ok(text) = std::str::from_utf8(raw) {
        f(text, line_end_pos)?;
    }
    Ok(())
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

    let finders: Vec<memchr::memmem::Finder<'_>> = wanted
        .iter()
        .map(|w| memchr::memmem::Finder::new(w.as_bytes()))
        .collect();
    let mut remaining = end - start;
    let mut buf = vec![0u8; CHUNK_SIZE.min(remaining as usize)];
    let mut carry: Vec<u8> = Vec::new();
    let mut file_off = start;
    let mut last_complete_pos = start;

    while remaining > 0 {
        let want_read = (buf.len() as u64).min(remaining) as usize;
        let n = file.read(&mut buf[..want_read]).map_err(read_err)?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        let chunk_start_off = file_off;
        file_off += n as u64;
        remaining -= n as u64;

        let (slice, slice_off) = if !carry.is_empty() {
            match memchr::memchr(b'\n', chunk) {
                None => {
                    carry.extend_from_slice(chunk);
                    continue;
                }
                Some(nl) => {
                    carry.extend_from_slice(&chunk[..nl]);
                    let line_end_pos = chunk_start_off + nl as u64 + 1;
                    last_complete_pos = line_end_pos;
                    if finders.is_empty()
                        || finders.iter().any(|finder| finder.find(&carry).is_some())
                    {
                        emit_raw(&carry, line_end_pos, &mut f)?;
                    }
                    carry.clear();
                    (&chunk[nl + 1..], line_end_pos)
                }
            }
        } else {
            (chunk, chunk_start_off)
        };

        if slice.is_empty() {
            continue;
        }
        let Some(last_nl) = memchr::memrchr(b'\n', slice) else {
            carry.extend_from_slice(slice);
            continue;
        };
        let complete = &slice[..=last_nl];
        let tail = &slice[last_nl + 1..];
        last_complete_pos = slice_off + last_nl as u64 + 1;

        if finders.is_empty() {
            let mut ls = 0usize;
            for le in memchr::memchr_iter(b'\n', complete) {
                emit_raw(&complete[ls..le], slice_off + le as u64 + 1, &mut f)?;
                ls = le + 1;
            }
        } else if finders.len() == 1 {
            let finder = &finders[0];
            let mut cursor = 0usize;
            while cursor < complete.len() {
                let Some(rel) = finder.find(&complete[cursor..]) else {
                    break;
                };
                let m = cursor + rel;
                let line_start = memchr::memrchr(b'\n', &complete[cursor..m])
                    .map(|i| cursor + i + 1)
                    .unwrap_or(cursor);
                let line_end = m + memchr::memchr(b'\n', &complete[m..]).unwrap();
                emit_raw(
                    &complete[line_start..line_end],
                    slice_off + line_end as u64 + 1,
                    &mut f,
                )?;
                cursor = line_end + 1;
            }
        } else {
            let mut cursor = 0usize;
            let mut next_match: Vec<Option<usize>> =
                finders.iter().map(|finder| finder.find(complete)).collect();
            while cursor < complete.len() {
                let mut earliest: Option<usize> = None;
                for (i, slot) in next_match.iter_mut().enumerate() {
                    if let Some(pos) = *slot {
                        if pos < cursor {
                            *slot = finders[i]
                                .find(&complete[cursor..])
                                .map(|r| cursor + r);
                        }
                    }
                    if let Some(pos) = *slot {
                        earliest = Some(earliest.map_or(pos, |e| e.min(pos)));
                    }
                }
                let Some(m) = earliest else {
                    break;
                };
                let line_start = memchr::memrchr(b'\n', &complete[cursor..m])
                    .map(|i| cursor + i + 1)
                    .unwrap_or(cursor);
                let line_end = m + memchr::memchr(b'\n', &complete[m..]).unwrap();
                emit_raw(
                    &complete[line_start..line_end],
                    slice_off + line_end as u64 + 1,
                    &mut f,
                )?;
                cursor = line_end + 1;
            }
        }

        if !tail.is_empty() {
            carry.extend_from_slice(tail);
        }
    }

    Ok(last_complete_pos)
}

fn drain_seq<'de, A: serde::de::SeqAccess<'de>>(mut seq: A) -> Result<(), A::Error> {
    while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
    Ok(())
}

fn drain_map<'de, A: serde::de::MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    while map
        .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
        .is_some()
    {}
    Ok(())
}

/// A field read the way `Value::as_str` reads it: a string, or nothing at all
/// when the field is missing or holds anything else. Typed log structs use it so
/// that an odd value drops one field, as the untyped reader did, not the line.
#[derive(Debug, Default)]
pub struct Text(pub Option<String>);

impl<'de> serde::Deserialize<'de> for Text {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Text;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Text(Some(v.to_owned())))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Text(Some(v)))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(Text(None)) }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok(Text(None)) }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok(Text(None)) }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Text(None)) }
            fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Text(None)) }
            fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Text(None)) }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                d.deserialize_any(self)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                drain_seq(seq)?;
                Ok(Text(None))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                drain_map(map)?;
                Ok(Text(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// A field read the way `Value::as_i64` reads it.
#[derive(Debug, Default)]
pub struct Int(pub Option<i64>);

impl<'de> serde::Deserialize<'de> for Int {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Int;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> { Ok(Int(Some(v))) }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> { Ok(Int(i64::try_from(v).ok())) }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Int(None)) }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(Int(None)) }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok(Int(None)) }
            fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Int(None)) }
            fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Int(None)) }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                d.deserialize_any(self)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                drain_seq(seq)?;
                Ok(Int(None))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                drain_map(map)?;
                Ok(Int(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// A field read the way `Value::as_bool` reads it.
#[derive(Debug, Default)]
pub struct Flag(pub Option<bool>);

impl<'de> serde::Deserialize<'de> for Flag {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Flag;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> { Ok(Flag(Some(v))) }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok(Flag(None)) }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok(Flag(None)) }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Flag(None)) }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok(Flag(None)) }
            fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Flag(None)) }
            fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Flag(None)) }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                d.deserialize_any(self)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                drain_seq(seq)?;
                Ok(Flag(None))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                drain_map(map)?;
                Ok(Flag(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// A JSON object field parsed straight into `T`, or `None` if missing or not a
/// JSON object (null, scalar, array), matching `Value::as_object()` without
/// building an intermediate `serde_json::Value` tree.
#[derive(Debug)]
pub struct Obj<T>(pub Option<T>);

impl<T> Default for Obj<T> {
    fn default() -> Self {
        Obj(None)
    }
}

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for Obj<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for V<T> {
            type Value = Obj<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(|v| Obj(Some(v)))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Obj(None)) }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                d.deserialize_any(self)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                drain_seq(seq)?;
                Ok(Obj(None))
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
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

    #[test]
    fn multi_needle_and_chunk_boundary_lines_emit_once_in_order() {
        let dir = test_home("jsonl-multi");
        let path = dir.join("a.jsonl");
        // Put a matching line right across the 256 KiB chunk boundary, plus a line
        // matching both needles twice.
        let filler = format!("{{\"pad\":\"{}\"}}\n", "z".repeat(CHUNK_SIZE - 40));
        let crossing = format!("{{\"a\":\"{}\",\"model\":\"m1\",\"token_count\":1}}\r\n", "y".repeat(120));
        let both = "{\"token_count\":2,\"model\":\"m2\",\"token_count\":3}\n";
        let only_b = "{\"token_count\":4}\n";
        let body = format!("{filler}{crossing}{both}{only_b}");
        std::fs::write(&path, &body).unwrap();
        let mut ends = Vec::new();
        let end = for_each_line(&path, 0, &["\"model\"", "token_count"], |l, at| {
            ends.push((l.to_string(), at));
            Ok(())
        })
        .unwrap();
        assert_eq!(end, body.len() as u64);
        assert_eq!(ends.len(), 3);
        assert_eq!(ends[0].0, crossing.trim_end_matches("\r\n"));
        assert_eq!(ends[0].1, (filler.len() + crossing.len()) as u64);
        assert_eq!(ends[1].0, both.trim_end_matches('\n'));
        assert_eq!(ends[2].0, only_b.trim_end_matches('\n'));
    }
}
