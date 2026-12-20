use crate::collectors::{format_behind, mtime_ns, reread_once};
use crate::models::{Source, UsageEvent};
use crate::store::{open_readonly, Batch, Store};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Google Antigravity stores one SQLite DB per conversation under
/// ~/.gemini/antigravity/conversations/<uuid>.db. LLM calls live in the
/// `gen_metadata` table as protobuf blobs (the Windsurf-lineage
/// ChatModelMetadata message). The wire layout was mapped against local data:
///   field 1 (message) ->
///     4:  ModelUsageStats  { 2: input, 3: output_total, 5: cache_read,
///                            9: thinking, 11: request_id }
///     9:  timing          { 4: start Timestamp{1: s, 2: ns}, 8: elapsed Duration }
///     19: model id string (e.g. "gemini-3.7-flash")
/// `output_total` is thinking + response_output; thinking bills at the output
/// rate, so stored output_tokens is output_total whole and thinking stays the
/// informational reasoning subset inside it.
///
/// A call is identified by its request id (`uuid:<request id>`), never by its
/// row: rewinding a conversation makes Antigravity rewrite `gen_metadata` from
/// the rewind point, so a row number can come to name a different call. A call
/// a rewind replaced was still sent and billed, so it stays in the history and
/// the calls that replaced it are added beside it. Rows with no request id
/// (early builds) fall back to `uuid:<idx>`.
///
/// When a conversation's file or WAL changes, every row is read again and the
/// calls not yet stored are added. Stored calls are left exactly as they are:
/// a row dated by the fallback below would otherwise move to each new mtime.
///
/// Antigravity builds from Aug 2026 dropped the absolute timestamp (timing
/// field 4) and now record only internal counters there. Wall-clock times
/// moved to the `steps` table: each step's metadata blob carries start/end
/// Timestamps (fields 1/32) and the LLM call info (field 9) whose request id
/// matches the gen row's usage message (field 11), so new-format rows are
/// joined to their step for ts and duration. Rows whose join fails fall back
/// to the conversation file's mtime instead of being dropped.
/// Sub-trajectories (agent tasks) currently surface as their own conversation
/// DBs; there is no in-file subagent marker to read.
///
/// Bump FORMAT whenever what this collector stores changes shape; see
/// `collectors::reread_once`. Format 3 moved identity from row numbers to
/// request ids: stored rows that still match their row are re-keyed first.
const FORMAT: i64 = 3;

/// Where conversations live: the Antigravity app, and the Antigravity CLI,
/// which ships the same `conversations` folder layout. Each gets its own
/// Settings row under the one source.
pub fn roots(home: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("Antigravity", home.join(".gemini/antigravity/conversations")),
        ("Antigravity CLI", home.join(".gemini/antigravity-cli/conversations")),
    ]
}

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let mut files = Vec::new();
    for (i, (_, root)) in roots(home).into_iter().enumerate() {
        if root.exists() {
            files.extend(sorted_glob_db(&root)?.into_iter().map(|p| (i, p)));
        }
    }
    if files.is_empty() {
        return Ok(0);
    }
    store.ingest(|b| {
        let had_rows = has_antigravity_rows(b);
        if format_behind(b, "antigravity", FORMAT) && had_rows {
            rekey_rows(b, &files).map_err(|e| format!("antigravity re-key: {e}"))?;
        }
        reread_once(b, "antigravity", FORMAT, "antigravity:%")?;
        let watermarks = b.watermarks_prefix("antigravity:");
        let mut seen_uuids: HashSet<String> = HashSet::new();
        for (root, path) in &files {
            collect_file(b, *root, path, had_rows, &mut seen_uuids, &watermarks)?;
        }
        Ok(())
    })
}

fn has_antigravity_rows(b: &Batch<'_>) -> bool {
    b.conn()
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM event WHERE source_ref = (SELECT id FROM dict_source WHERE text = 'antigravity'))",
        )
        .and_then(|mut s| s.query_row([], |r| r.get::<_, bool>(0)))
        .unwrap_or(true)
}

fn collect_file(
    b: &mut Batch<'_>,
    root: usize,
    path: &Path,
    had_rows: bool,
    seen_uuids: &mut HashSet<String>,
    watermarks: &HashMap<String, i64>,
) -> Result<(), String> {
    let Some(uuid) = path.file_stem().and_then(|s| s.to_str()) else { return Ok(()) };
    let mt_key = match root {
        0 => format!("antigravity:mtime:{uuid}"),
        _ => format!("antigravity:cli:mtime:{uuid}"),
    };
    let last_mtime = watermarks.get(&mt_key).copied().unwrap_or(0);
    let wal_path = {
        let mut p = path.as_os_str().to_os_string();
        p.push("-wal");
        PathBuf::from(p)
    };
    let file_mtime_ns = mtime_ns(path).max(mtime_ns(&wal_path));
    if file_mtime_ns > 0 && file_mtime_ns <= last_mtime {
        return Ok(());
    }
    // a crashed or mid-migration conversation DB must not stall the others
    let Ok(conn) = open_readonly(path) else { return Ok(()) };
    let need_stored = had_rows || !seen_uuids.insert(uuid.to_owned());
    let stored = if need_stored {
        stored_ids(b, uuid).map_err(|e| format!("antigravity {uuid}: {e}"))?
    } else {
        HashSet::new()
    };
    let mut fresh = Vec::new();
    let read = for_each_gen_row(&conn, |idx, blob| {
        let Some(g) = parse_gen(blob) else { return };
        if g.input + g.output_total + g.cache_read == 0 {
            return;
        }
        let id = event_id(uuid, idx, &g);
        if !stored.contains(&id) {
            fresh.push((id, g));
        }
    });
    if read.is_err() {
        return Ok(());
    }
    if !fresh.is_empty() {
        let project = read_project(&conn);
        let needed_steps: HashSet<&str> = fresh
            .iter()
            .filter(|(_, g)| g.ts <= 0 || g.duration_ms.is_none())
            .filter_map(|(_, g)| g.request_id.as_deref())
            .collect();
        let step_times = if needed_steps.is_empty() {
            HashMap::new()
        } else {
            read_step_times(&conn, &needed_steps)
        };
        let mtime_ms = file_mtime_ns / 1_000_000;
        for (id, g) in fresh {
            let step = g.request_id.as_deref().and_then(|r| step_times.get(r)).copied();
            // legacy blobs carry their own timestamp; new-format rows borrow
            // their step's start, and only fall back to mtime if the join fails
            let ts = if g.ts > 0 {
                g.ts
            } else {
                step.filter(|(s, _)| *s > 0).map(|(s, _)| s).unwrap_or(mtime_ms)
            };
            if ts <= 0 {
                // no timestamp anywhere we know to look: leave the row for a
                // future parser rather than store an event dated 1970
                continue;
            }
            let duration_ms = g.duration_ms.or_else(|| step.and_then(|(s, e)| (e > s).then_some(e - s)));
            let thinking = g.thinking.min(g.output_total);
            b.push(UsageEvent {
                source: Source::Antigravity,
                source_event_id: id,
                ts,
                session_id: Some(uuid.to_string()),
                project: project.clone(),
                provider: provider_for(g.model.as_deref()),
                provider_name: None,
                model: g.model,
                input_tokens: g.input,
                // `output_total` is thinking plus response output, and thinking
                // bills at the output rate — so stored output carries both.
                // reasoning_tokens stays the informational subset inside it,
                // the invariant every source shares.
                output_tokens: g.output_total,
                reasoning_tokens: (thinking > 0).then_some(thinking),
                cache_read_tokens: g.cache_read,
                cache_write_tokens: 0,
                cache_write_1h_tokens: None,
                duration_ms,
                ttft_ms: None,
                is_subagent: false,
                estimated: false,
                purpose: None, outcome: None, workspace: None, subagent_id: None, mode: None,
            });
        }
        b.flush_if_full().map_err(|e| format!("antigravity insert {uuid}: {e}"))?;
    }
    if file_mtime_ns > 0 {
        b.set_watermark(&mt_key, file_mtime_ns).map_err(|e| format!("antigravity cursor: {e}"))?;
    }
    Ok(())
}

fn event_id(uuid: &str, idx: i64, g: &GenCall) -> String {
    match g.request_id.as_deref().filter(|r| !r.is_empty()) {
        Some(r) => format!("{uuid}:{r}"),
        None => format!("{uuid}:{idx}"),
    }
}

/// Hand `f` each `gen_metadata` row in order, borrowed straight from SQLite: a
/// row can hold megabytes (one call's whole context), so they are neither
/// copied nor held together. A row that is not a blob is skipped.
fn for_each_gen_row(conn: &rusqlite::Connection, mut f: impl FnMut(i64, &[u8])) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if let (Ok(idx), Ok(blob)) = (row.get::<_, i64>(0), row.get_ref(1).and_then(|v| Ok(v.as_blob()?))) {
            f(idx, blob);
        }
    }
    Ok(())
}

/// Every stored event id of one conversation, by a range scan of the unique
/// `(source, source_event_id)` index (`;` is the byte after `:`).
fn stored_ids(b: &Batch<'_>, uuid: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = b.conn().prepare_cached(
        "SELECT source_event_id FROM event
         WHERE source_ref = (SELECT id FROM dict_source WHERE text = 'antigravity')
           AND source_event_id >= ?1 AND source_event_id < ?2",
    )?;
    let ids = stmt
        .query_map([format!("{uuid}:"), format!("{uuid};")], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

/// Format 3, once: give every stored `uuid:<idx>` call that still matches its
/// row (same tokens and model) the row's request id. The row keeps its id, so
/// nothing moves in the rollup. A stored call that no longer matches its row
/// was replaced by a rewind and keeps its old id, so it stays counted.
fn rekey_rows(b: &mut Batch<'_>, files: &[(usize, PathBuf)]) -> rusqlite::Result<usize> {
    let mut stmt = b.write_conn()?.prepare(
        "UPDATE OR IGNORE event SET source_event_id = ?2
         WHERE source_ref = (SELECT id FROM dict_source WHERE text = 'antigravity')
           AND source_event_id = ?1
           AND input_tokens = ?3 AND output_tokens = ?4 AND cache_read_tokens = ?5
           AND model_ref = COALESCE((SELECT id FROM dict_model WHERE text = ?6), 0)",
    )?;
    let mut moved = 0;
    for (_, path) in files {
        let Some(uuid) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        let Ok(conn) = open_readonly(path) else { continue };
        let mut calls = Vec::new();
        let _ = for_each_gen_row(&conn, |idx, blob| {
            if let Some(g) = parse_gen(blob).filter(|g| g.request_id.as_deref().is_some_and(|r| !r.is_empty())) {
                calls.push((idx, g));
            }
        });
        for (idx, g) in calls {
            let rid = g.request_id.as_deref().unwrap_or_default();
            moved += stmt.execute(rusqlite::params![
                format!("{uuid}:{idx}"),
                format!("{uuid}:{rid}"),
                g.input,
                g.output_total,
                g.cache_read,
                g.model,
            ])?;
        }
    }
    Ok(moved)
}

struct GenCall {
    ts: i64,
    input: i64,
    output_total: i64,
    thinking: i64,
    cache_read: i64,
    duration_ms: Option<i64>,
    model: Option<String>,
    request_id: Option<String>,
}

/// Workspace URI from the trajectory metadata blob: field 1 -> field 1.
fn read_project(conn: &rusqlite::Connection) -> Option<String> {
    conn.query_row(
        "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
        [],
        |r| {
            let blob = r.get_ref(0)?.as_blob()?;
            let found = Pb::new(blob)
                .fields()
                .find(|(f, wt, _)| *f == 1 && *wt == 2)
                .and_then(|(_, _, v)| v.bytes())
                .and_then(|w| {
                    Pb::new(w)
                        .fields()
                        .find(|(f, wt, _)| *f == 1 && *wt == 2)
                        .and_then(|(_, _, v)| v.bytes())
                })
                .map(|uri| String::from_utf8_lossy(uri).trim_start_matches("file://").to_string())
                .filter(|s| !s.is_empty());
            Ok(found)
        },
    )
    .ok()
    .flatten()
}

fn provider_for(model: Option<&str>) -> Option<String> {
    let m = model?;
    if m.starts_with("claude") {
        Some("anthropic".into())
    } else if m.starts_with("gpt") {
        Some("openai".into())
    } else {
        Some("google".into())
    }
}

/// request_id -> (start_ms, end_ms) from the `steps` table. New-format
/// conversations keep wall-clock times here: each step's metadata blob has a
/// start/end Timestamp (fields 1/32) and LLM call info (repeated field 9)
/// whose request id matches the gen row's usage message. A missing `steps`
/// table or unparseable blobs yield an empty map and the caller falls back.
fn read_step_times(conn: &rusqlite::Connection, needed: &HashSet<&str>) -> HashMap<String, (i64, i64)> {
    let mut map = HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT metadata FROM steps ORDER BY idx") else {
        return map;
    };
    let Ok(mut rows) = stmt.query([]) else {
        return map;
    };
    while let Ok(Some(row)) = rows.next() {
        let Ok(blob) = row.get_ref(0).and_then(|v| Ok(v.as_blob()?)) else {
            continue;
        };
        let mut start = 0i64;
        let mut end = 0i64;
        let mut call_ids: Vec<Cow<'_, str>> = Vec::new();
        for (f, wt, v) in Pb::new(blob).fields() {
            match (f, wt) {
                (1, 2) => {
                    if let Some(b) = v.bytes() {
                        start = timestamp_ms(b);
                    }
                }
                (9, 2) => {
                    if let Some(id_bytes) = v.bytes().and_then(|g| field_bytes(g, 11)) {
                        let id = String::from_utf8_lossy(id_bytes);
                        if needed.contains(id.as_ref()) {
                            call_ids.push(id);
                        }
                    }
                }
                (32, 2) => {
                    if let Some(b) = v.bytes() {
                        end = timestamp_ms(b);
                    }
                }
                _ => {}
            }
        }
        for id in call_ids {
            map.insert(id.into_owned(), (start, end));
        }
    }
    map
}

fn field_bytes(buf: &[u8], num: u32) -> Option<&[u8]> {
    Pb::new(buf).fields().find(|(f, wt, _)| *f == num && *wt == 2)?.2.bytes()
}

fn parse_gen(blob: &[u8]) -> Option<GenCall> {
    let mut g = GenCall {
        ts: 0,
        input: 0,
        output_total: 0,
        thinking: 0,
        cache_read: 0,
        duration_ms: None,
        model: None,
        request_id: None,
    };
    // the payload message is field 1; take the last occurrence (proto semantics)
    let mut payload: Option<&[u8]> = None;
    for (f, wt, v) in Pb::new(blob).fields() {
        if f == 1 && wt == 2 {
            payload = v.bytes();
        }
    }
    let payload = payload?;
    for (f, wt, v) in Pb::new(payload).fields() {
        match (f, wt) {
            (4, 2) => {
                for (uf, _, uv) in Pb::new(v.bytes()?).fields() {
                    match uf {
                        2 => g.input = uv.varint().as_i64(),
                        3 => g.output_total = uv.varint().as_i64(),
                        5 => g.cache_read = uv.varint().as_i64(),
                        9 => g.thinking = uv.varint().as_i64(),
                        11 => {
                            if let Some(s) = uv.bytes() {
                                g.request_id = Some(String::from_utf8_lossy(s).into_owned());
                            }
                        }
                        _ => {}
                    }
                }
            }
            (9, 2) => {
                for (tf, _, tv) in Pb::new(v.bytes()?).fields() {
                    match tf {
                        4 => g.ts = timestamp_ms(tv.bytes()?),
                        8 => g.duration_ms = Some(duration_ms(tv.bytes()?)),
                        _ => {}
                    }
                }
            }
            (19, 2) => {
                let m = String::from_utf8_lossy(v.bytes()?).to_string();
                if !m.is_empty() {
                    g.model = Some(m);
                }
            }
            _ => {}
        }
    }
    // ts may legitimately be 0 (new-format rows carry no timestamp); the
    // caller resolves it via the steps join or the file mtime
    Some(g)
}

fn timestamp_ms(blob: &[u8]) -> i64 {
    let mut sec = 0u64;
    let mut nanos = 0u32;
    for (f, _, v) in Pb::new(blob).fields() {
        match f {
            1 => sec = v.varint().as_u64(),
            2 => nanos = v.varint().as_u64().min(u32::MAX as u64) as u32,
            _ => {}
        }
    }
    let sec = sec.min(i64::MAX as u64) as i64;
    sec.saturating_mul(1000).saturating_add((nanos / 1_000_000) as i64)
}

fn duration_ms(blob: &[u8]) -> i64 {
    let mut sec = 0u64;
    let mut nanos = 0u32;
    for (f, _, v) in Pb::new(blob).fields() {
        match f {
            1 => sec = v.varint().as_u64(),
            2 => nanos = v.varint().as_u64().min(u32::MAX as u64) as u32,
            _ => {}
        }
    }
    let sec = sec.min(i64::MAX as u64) as i64;
    sec.saturating_mul(1000).saturating_add((nanos / 1_000_000) as i64)
}

/// Minimal protobuf wire reader: walks varint-tagged fields and skips
/// everything we don't ask for by number, so unknown or reordered fields in
/// future Antigravity builds cannot break parsing of the ones we track.
struct Pb<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Pb<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Pb { buf, pos: 0 }
    }

    fn fields(&self) -> FieldIter<'a> {
        FieldIter { pb: Pb { buf: self.buf, pos: self.pos } }
    }
}

struct FieldIter<'a> {
    pb: Pb<'a>,
}

impl<'a> Iterator for FieldIter<'a> {
    type Item = (u32, u8, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pb.pos >= self.pb.buf.len() {
            return None;
        }
        let key = varint(self.pb.buf, &mut self.pb.pos)?;
        let field = (key >> 3) as u32;
        let wt = (key & 7) as u8;
        let value = match wt {
            0 => Value::Varint(varint(self.pb.buf, &mut self.pb.pos)?),
            1 => {
                let s = self.pb.pos;
                self.pb.pos = s.checked_add(8)?;
                self.pb.buf.get(s..s + 8)?;
                Value::Fixed
            }
            2 => {
                let len = varint(self.pb.buf, &mut self.pb.pos)? as usize;
                let s = self.pb.pos;
                let e = s.checked_add(len)?;
                self.pb.pos = e;
                Value::Bytes(self.pb.buf.get(s..e)?)
            }
            5 => {
                let s = self.pb.pos;
                self.pb.pos = s.checked_add(4)?;
                self.pb.buf.get(s..s + 4)?;
                Value::Fixed
            }
            _ => return None,
        };
        Some((field, wt, value))
    }
}

enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    /// fixed-width payloads we never inspect; carried only so the iterator
    /// can advance past them
    Fixed,
}

impl<'a> Value<'a> {
    // tied to the underlying buffer, not the borrowed `self`, so parsed
    // sub-slices outlive the loop variable that produced them
    fn bytes(&self) -> Option<&'a [u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    fn varint(&self) -> VarintVal {
        match self {
            Value::Varint(v) => VarintVal(*v),
            _ => VarintVal(0),
        }
    }
}

#[derive(Clone, Copy)]
struct VarintVal(u64);

impl VarintVal {
    fn as_u64(self) -> u64 {
        self.0
    }

    fn as_i64(self) -> i64 {
        self.0.min(i64::MAX as u64) as i64
    }
}

fn varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *buf.get(*pos)?;
        *pos += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
        shift = shift.checked_add(7)?;
        if shift >= 64 {
            return None;
        }
    }
}

fn sorted_glob_db(root: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(root)
        .map_err(|e| format!("antigravity list {}: {e}", root.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "db"))
        .collect();
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{test_home, test_store};

    // --- tiny protobuf writer for fixtures ---

    fn tag(field: u32, wt: u8) -> Vec<u8> {
        let mut v = vec![];
        write_varint(&mut v, ((field as u64) << 3) | wt as u64);
        v
    }

    fn write_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    fn bytes_field(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
        out.extend(tag(field, 2));
        write_varint(out, payload.len() as u64);
        out.extend_from_slice(payload);
    }

    fn varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
        out.extend(tag(field, 0));
        write_varint(out, v);
    }

    fn ts_msg(sec: u64, nanos: u64) -> Vec<u8> {
        let mut m = vec![];
        varint_field(&mut m, 1, sec);
        varint_field(&mut m, 2, nanos);
        m
    }

    fn usage_msg(input: u64, output: u64, cache: u64, thinking: u64) -> Vec<u8> {
        let mut m = vec![];
        varint_field(&mut m, 2, input);
        varint_field(&mut m, 3, output);
        if cache > 0 {
            varint_field(&mut m, 5, cache);
        }
        if thinking > 0 {
            varint_field(&mut m, 9, thinking);
            varint_field(&mut m, 10, output - thinking);
        }
        m
    }

    fn gen_blob(sec: u64, input: u64, output: u64, cache: u64, thinking: u64, model: &str) -> Vec<u8> {
        let mut timing = vec![];
        bytes_field(&mut timing, 4, &ts_msg(sec, 250_000_000));
        let mut payload = vec![];
        bytes_field(&mut payload, 4, &usage_msg(input, output, cache, thinking));
        bytes_field(&mut payload, 9, &timing);
        bytes_field(&mut payload, 19, model.as_bytes());
        let mut blob = vec![];
        bytes_field(&mut blob, 1, &payload);
        blob
    }

    fn traj_blob(workspace: &str) -> Vec<u8> {
        let mut ws = vec![];
        bytes_field(&mut ws, 1, format!("file://{workspace}").as_bytes());
        let mut blob = vec![];
        bytes_field(&mut blob, 1, &ws);
        blob
    }

    fn seed(home: &Path) {
        let dir = home.join(".gemini/antigravity/conversations");
        std::fs::create_dir_all(&dir).unwrap();
        let conn = rusqlite::Connection::open(dir.join("11111111-2222-3333-4444-555555555555.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE gen_metadata (idx integer, data blob, size integer NOT NULL DEFAULT 0, PRIMARY KEY (idx));
             CREATE TABLE trajectory_metadata_blob (id text DEFAULT 'main', data blob, PRIMARY KEY (id));",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
            rusqlite::params![traj_blob("/Users/x/dev/proj")],
        )
        .unwrap();
        for (idx, blob) in [
            (0, gen_blob(1_700_000_000, 1000, 300, 5000, 100, "gemini-3.7-flash")),
            (1, gen_blob(1_700_000_060, 0, 0, 0, 0, "gemini-3.7-flash")), // no tokens: skipped
            (2, gen_blob(1_700_000_120, 3000, 400, 6000, 0, "gemini-pro-default")),
        ] {
            conn.execute(
                "INSERT INTO gen_metadata (idx, data, size) VALUES (?1, ?2, ?3)",
                rusqlite::params![idx, blob, 1],
            )
            .unwrap();
        }
    }

    // --- Aug 2026 layout: no absolute timestamp in the blob, wall-clock
    // times live in the steps table and are joined via request id ---

    fn new_usage_msg(input: u64, output: u64, cache: u64, request_id: &str) -> Vec<u8> {
        let mut m = vec![];
        varint_field(&mut m, 2, input);
        varint_field(&mut m, 3, output);
        if cache > 0 {
            varint_field(&mut m, 5, cache);
        }
        bytes_field(&mut m, 11, request_id.as_bytes());
        m
    }

    fn new_gen_blob(counter: u64, input: u64, output: u64, cache: u64, request_id: &str, model: &str) -> Vec<u8> {
        let mut t10 = vec![];
        varint_field(&mut t10, 1, counter);
        varint_field(&mut t10, 4, 256_000);
        let mut timing = vec![];
        varint_field(&mut timing, 2, u64::MAX); // sentinel; must not parse as a ts
        bytes_field(&mut timing, 10, &t10);
        let mut payload = vec![];
        bytes_field(&mut payload, 4, &new_usage_msg(input, output, cache, request_id));
        bytes_field(&mut payload, 9, &timing);
        bytes_field(&mut payload, 19, model.as_bytes());
        let mut blob = vec![];
        bytes_field(&mut blob, 1, &payload);
        blob
    }

    /// steps metadata: start/end Timestamps plus the LLM call info whose
    /// request id the gen row joins on. `end_sec = 0` omits a real end time;
    /// an empty `request_id` omits the call info entirely.
    fn step_meta(start_sec: u64, end_sec: u64, request_id: &str) -> Vec<u8> {
        let mut m = vec![];
        bytes_field(&mut m, 1, &ts_msg(start_sec, 250_000_000));
        if end_sec > 0 {
            bytes_field(&mut m, 32, &ts_msg(end_sec, 250_000_000));
        }
        if !request_id.is_empty() {
            let mut call = vec![];
            bytes_field(&mut call, 11, request_id.as_bytes());
            bytes_field(&mut m, 9, &call);
        }
        m
    }

    fn seed_new(home: &Path) {
        let dir = home.join(".gemini/antigravity/conversations");
        std::fs::create_dir_all(&dir).unwrap();
        let conn = rusqlite::Connection::open(dir.join("11111111-2222-3333-4444-555555555555.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE gen_metadata (idx integer, data blob, size integer NOT NULL DEFAULT 0, PRIMARY KEY (idx));
             CREATE TABLE steps (idx integer, metadata blob, PRIMARY KEY (idx));
             CREATE TABLE trajectory_metadata_blob (id text DEFAULT 'main', data blob, PRIMARY KEY (id));",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
            rusqlite::params![traj_blob("/Users/x/dev/newproj")],
        )
        .unwrap();
        for (idx, blob) in [
            (0, new_gen_blob(26_343, 900, 120, 0, "req_a", "claude-opus-4-6-thinking")),
            (1, new_gen_blob(35_922, 500, 60, 7000, "req_b", "gemini-3.7-flash")),
            (2, new_gen_blob(39_011, 300, 40, 0, "req_c", "gemini-3.7-flash")), // no matching step
        ] {
            conn.execute(
                "INSERT INTO gen_metadata (idx, data, size) VALUES (?1, ?2, ?3)",
                rusqlite::params![idx, blob, 1],
            )
            .unwrap();
        }
        for (idx, meta) in [
            (0, step_meta(1_755_000_000, 0, "")), // non-LLM step: no call info
            (2, step_meta(1_755_000_000, 1_755_000_004, "req_a")),
            (3, step_meta(1_755_000_010, 0, "req_b")), // end timestamp missing
        ] {
            conn.execute("INSERT INTO steps (idx, metadata) VALUES (?1, ?2)", rusqlite::params![idx, meta])
                .unwrap();
        }
    }

    #[test]
    fn parses_gen_metadata_tokens() {
        let home = test_home("antigravity");
        let store = test_store("antigravity");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let (model, input, output, reasoning, cache, provider, project, ts): (
            String, i64, i64, Option<i64>, i64, Option<String>, Option<String>, i64,
        ) = store
            .read_conn()
            .query_row(
                "SELECT model, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens,
                        provider, project, ts FROM usage_event WHERE source_event_id LIKE '%:0'",
                [],
                |r| {
                    Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(model, "gemini-3.7-flash");
        assert_eq!(input, 1000);
        assert_eq!(output, 300); // output_total carries thinking; reasoning stays informational
        assert_eq!(reasoning, Some(100));
        assert_eq!(cache, 5000);
        assert_eq!(provider.as_deref(), Some("google"));
        assert_eq!(project.as_deref(), Some("/Users/x/dev/proj"));
        assert_eq!(ts, 1_700_000_000_250);
    }

    #[test]
    fn is_idempotent_and_incremental() {
        let home = test_home("antigravity_idem");
        let store = test_store("antigravity_idem");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        assert_eq!(collect(&store, &home).unwrap(), 0);
        // append a new gen row: only it is picked up
        let db = home
            .join(".gemini/antigravity/conversations/11111111-2222-3333-4444-555555555555.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO gen_metadata (idx, data, size) VALUES (3, ?1, 1)",
            rusqlite::params![gen_blob(1_700_000_300, 500, 50, 0, 0, "gemini-3.7-flash")],
        )
        .unwrap();
        drop(conn);
        assert_eq!(collect(&store, &home).unwrap(), 1);
        assert_eq!(store.read_conn().query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
    }

    #[test]
    fn new_format_rows_join_to_steps_for_ts() {
        let home = test_home("antigravity_new");
        let store = test_store("antigravity_new");
        seed_new(&home);
        assert_eq!(collect(&store, &home).unwrap(), 3);

        let (ts, dur, model, out, cache): (i64, Option<i64>, String, i64, i64) = store
            .read_conn()
            .query_row(
                "SELECT ts, duration_ms, model, output_tokens, cache_read_tokens
                 FROM usage_event WHERE source_event_id LIKE '%:req_a'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(ts, 1_755_000_000_250); // step start, not the blob's counters
        assert_eq!(dur, Some(4_000)); // step end - start
        assert_eq!(model, "claude-opus-4-6-thinking");
        assert_eq!(out, 120); // no thinking field: output_total stays whole
        assert_eq!(cache, 0);

        // step without an end timestamp: ts resolves, duration stays empty
        let (ts, dur, cache): (i64, Option<i64>, i64) = store
            .read_conn()
            .query_row(
                "SELECT ts, duration_ms, cache_read_tokens FROM usage_event WHERE source_event_id LIKE '%:req_b'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(ts, 1_755_000_010_250);
        assert_eq!(dur, None);
        assert_eq!(cache, 7000);

        // request id with no matching step falls back to the file's mtime
        let ts: i64 = store
            .read_conn()
            .query_row(
                "SELECT ts FROM usage_event WHERE source_event_id LIKE '%:req_c'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        assert!(ts > now_ms - 60_000 && ts <= now_ms + 1_000, "expected mtime, got {ts}");

        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    const UUID: &str = "11111111-2222-3333-4444-555555555555";

    fn conversation(home: &Path) -> rusqlite::Connection {
        rusqlite::Connection::open(home.join(".gemini/antigravity/conversations").join(format!("{UUID}.db"))).unwrap()
    }

    fn ids(store: &Store) -> Vec<String> {
        store
            .read_conn()
            .prepare("SELECT source_event_id FROM usage_event ORDER BY source_event_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Rewinding a conversation makes Antigravity rewrite its rows from the
    /// rewind point. The calls the rewind replaced were sent and billed, so
    /// they stay; the calls that replaced them are added; nothing doubles.
    #[test]
    fn a_rewind_keeps_replaced_calls_and_adds_new_ones() {
        let home = test_home("antigravity_rewind");
        let store = test_store("antigravity_rewind");
        seed_new(&home);
        assert_eq!(collect(&store, &home).unwrap(), 3);
        std::thread::sleep(std::time::Duration::from_millis(10));
        let conn = conversation(&home);
        conn.execute("DELETE FROM gen_metadata WHERE idx >= 1", []).unwrap();
        for (idx, blob) in [
            (1, new_gen_blob(36_000, 700, 80, 0, "req_d", "gemini-3.7-flash")),
            (2, new_gen_blob(37_000, 800, 90, 0, "req_e", "gemini-3.7-flash")),
        ] {
            conn.execute("INSERT INTO gen_metadata (idx, data, size) VALUES (?1, ?2, 1)", rusqlite::params![idx, blob])
                .unwrap();
        }
        drop(conn);
        assert_eq!(collect(&store, &home).unwrap(), 2);
        let want: Vec<String> =
            ["req_a", "req_b", "req_c", "req_d", "req_e"].iter().map(|r| format!("{UUID}:{r}")).collect();
        assert_eq!(ids(&store), want);
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// Format 3, once: stored `uuid:<idx>` calls that still match their row take
    /// its request id in place (same row id); one that no longer matches was
    /// replaced by a rewind and keeps its old id.
    #[test]
    fn format_3_rekeys_rows_that_still_match() {
        let home = test_home("antigravity_rekey");
        let store = test_store("antigravity_rekey");
        seed_new(&home);
        let insert = |id: &str, input: i64, model: &str| {
            store
                .read_conn()
                .execute(
                    "INSERT INTO usage_event (source, source_event_id, ts, session_id, project, provider, model,
                         input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens,
                         is_subagent, estimated)
                     VALUES ('antigravity', ?1, 1755000000250, ?2, '/Users/x/dev/newproj', 'anthropic', ?3,
                         ?4, 120, NULL, 0, 0, 0, 0)",
                    rusqlite::params![id, UUID, model, input],
                )
                .unwrap();
        };
        insert(&format!("{UUID}:0"), 900, "claude-opus-4-6-thinking"); // still row 0 (req_a)
        insert(&format!("{UUID}:1"), 499, "gemini-3.7-flash"); // row 1 is now another call
        store.set_watermark("antigravity_format", 2);
        store.set_watermark(&format!("antigravity:{UUID}"), 3);
        let row_id = |id: &str| -> i64 {
            store.read_conn().query_row("SELECT id FROM usage_event WHERE source_event_id = ?1", [id], |r| r.get(0)).unwrap()
        };
        let before = row_id(&format!("{UUID}:0"));
        assert_eq!(collect(&store, &home).unwrap(), 2);
        assert_eq!(row_id(&format!("{UUID}:req_a")), before);
        let want: Vec<String> = ["1", "req_a", "req_b", "req_c"].iter().map(|r| format!("{UUID}:{r}")).collect();
        assert_eq!(ids(&store), want);
        assert_eq!(store.get_watermark("antigravity_format"), FORMAT);
        assert_eq!(store.get_watermark(&format!("antigravity:{UUID}")), 0, "row watermarks are gone");
        assert_eq!(collect(&store, &home).unwrap(), 0);
        crate::store::assert_rollup_exact(&store);
    }

    /// The Antigravity CLI keeps its conversations in its own folder.
    #[test]
    fn reads_the_cli_folder_too() {
        let home = test_home("antigravity_cli");
        let store = test_store("antigravity_cli");
        seed(&home);
        let cli = home.join(".gemini/antigravity-cli/conversations");
        std::fs::create_dir_all(&cli).unwrap();
        std::fs::rename(
            home.join(".gemini/antigravity/conversations").join(format!("{UUID}.db")),
            cli.join("99999999-2222-3333-4444-555555555555.db"),
        )
        .unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 2);
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    #[test]
    fn skips_truncated_and_unknown_blobs() {
        // wire reader must tolerate junk instead of panicking
        assert!(parse_gen(&[]).is_none());
        assert!(parse_gen(&[0xff]).is_none());
        assert!(parse_gen(&[0x0a, 0x05, b'a', b'b', b'c']).is_none()); // field1 too short
        let mut with_ts = vec![];
        let mut timing = vec![];
        bytes_field(&mut timing, 4, &ts_msg(42, 0));
        bytes_field(&mut with_ts, 9, &timing);
        let mut blob = vec![];
        bytes_field(&mut blob, 1, &with_ts);
        let g = parse_gen(&blob).unwrap();
        assert_eq!(g.ts, 42_000);
        assert_eq!(g.input + g.output_total + g.cache_read, 0);
    }

    #[test]
    fn timestamp_saturates_on_absurd_values() {
        // u64::MAX serializes as a 10-byte varint; must not panic, loop, or wrap
        let mut m = vec![];
        varint_field(&mut m, 1, u64::MAX);
        assert_eq!(timestamp_ms(&m), i64::MAX);
    }

    #[test]
    fn skips_unchanged_files_and_records_mtime_watermark() {
        let home = test_home("antigravity_mtime_skip");
        let store = test_store("antigravity_mtime_skip");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);

        let uuid = "11111111-2222-3333-4444-555555555555";
        let mt_key = format!("antigravity:mtime:{uuid}");
        let mtime = store.get_watermark(&mt_key);
        assert!(mtime > 0, "mtime watermark must be recorded after collect");

        // Second run with unchanged files must be a no-op
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    #[test]
    fn touches_wal_file_triggers_rescan_and_updates_mtime() {
        let home = test_home("antigravity_wal_rescan");
        let store = test_store("antigravity_wal_rescan");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);

        let uuid = "11111111-2222-3333-4444-555555555555";
        let mt_key = format!("antigravity:mtime:{uuid}");
        let initial_mtime = store.get_watermark(&mt_key);

        // Simulate an active session writing to the WAL file
        let wal_path = home
            .join(".gemini/antigravity/conversations")
            .join(format!("{uuid}.db-wal"));
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&wal_path, b"simulated wal write").unwrap();

        // The next collect must detect the updated WAL mtime and advance the watermark
        assert_eq!(collect(&store, &home).unwrap(), 0); // no new gen_metadata rows
        let updated_mtime = store.get_watermark(&mt_key);
        assert!(
            updated_mtime > initial_mtime,
            "mtime watermark should advance to match the WAL file modification"
        );
    }

    #[test]
    fn empty_new_rows_advances_mtime_watermark_so_next_cycle_skips() {
        let home = test_home("antigravity_empty_rows_mtime");
        let store = test_store("antigravity_empty_rows_mtime");
        seed(&home);
        assert_eq!(collect(&store, &home).unwrap(), 2);

        let uuid = "11111111-2222-3333-4444-555555555555";
        let mt_key = format!("antigravity:mtime:{uuid}");
        let initial_mtime = store.get_watermark(&mt_key);

        // Update an unrelated table (e.g. trajectory_metadata_blob) so DB mtime advances
        let db = home
            .join(".gemini/antigravity/conversations")
            .join(format!("{uuid}.db"));
        std::thread::sleep(std::time::Duration::from_millis(10));
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE trajectory_metadata_blob SET data = ?1 WHERE id = 'main'",
            rusqlite::params![traj_blob("/Users/x/dev/updated_proj")],
        )
        .unwrap();
        drop(conn);

        // First collect after update finds 0 new gen_metadata rows, but updates mtime watermark
        assert_eq!(collect(&store, &home).unwrap(), 0);
        let updated_mtime = store.get_watermark(&mt_key);
        assert!(updated_mtime > initial_mtime, "mtime watermark should advance");

        // Subsequent collect skips opening entirely because mtime is now up-to-date
        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// Opt-in smoke test against the developer's real Antigravity data:
    ///   ANTIGRAVITY_REAL_HOME=$HOME cargo test antigravity -- --ignored
    #[test]
    #[ignore]
    fn real_data_smoke() {
        let Ok(home) = std::env::var("ANTIGRAVITY_REAL_HOME") else { return };
        let store = test_store("antigravity_real");
        let n = collect(&store, Path::new(&home)).unwrap();
        let count: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event WHERE source='antigravity'", [], |r| r.get(0))
            .unwrap();
        assert!(n > 0, "expected events from real data, got {n}");
        assert_eq!(n as i64, count, "first run should insert everything once");
        assert_eq!(collect(&store, Path::new(&home)).unwrap(), 0, "second run must be a no-op");
        let (sum_in, sum_out): (i64, i64) = store
            .read_conn()
            .query_row(
                "SELECT SUM(input_tokens), SUM(output_tokens) FROM usage_event WHERE source='antigravity'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        println!("real data: {count} events, in={sum_in}, out={sum_out}");
    }
}
