//! Full-history export of `usage_event` as CSV or JSON, unfiltered by hidden
//! models or aliases: an export is the raw record, not a view of it.

use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::Row;

use crate::store::Store;

/// How a full history can be written out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
        }
    }
}

/// Calls written between two reports of how far along an export is.
const REPORT_EVERY: usize = 4096;

const COLUMNS: &str = "source,ts,session_id,project,model,input_tokens,output_tokens,reasoning_tokens,\
cache_read_tokens,cache_write_tokens,cache_write_1h_tokens,duration_ms,ttft_ms,is_subagent,cost_usd,estimated,\
purpose,outcome,workspace,subagent_id,mode";

/// Write every stored event, oldest first, to a new `tokentrail-<date>` file
/// in `dir` and return its path. A row at a time, so a long history costs time
/// but no memory; `progress` hears how many are written. Call it off the UI
/// thread. A file that could not be finished is removed.
pub fn export_rows(store: &Store, dir: &Path, format: Format, mut progress: impl FnMut(usize)) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (path, file) = new_file(dir, format)?;
    let written = write_rows(store, std::io::BufWriter::new(file), format, &mut progress);
    if written.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    written.map(|()| path)
}

/// `tokentrail-2026-12-19.csv`, or `…-2.csv` and on where that is taken.
fn new_file(dir: &Path, format: Format) -> Result<(PathBuf, std::fs::File), String> {
    let date = jiff::Zoned::now().date();
    let mut n = 1;
    loop {
        let twin = if n == 1 { String::new() } else { format!("-{n}") };
        let path = dir.join(format!("tokentrail-{date}{twin}.{}", format.extension()));
        match std::fs::File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

fn write_rows(store: &Store, mut out: impl Write, format: Format, progress: &mut dyn FnMut(usize)) -> Result<(), String> {
    // One SELECT on its own read connection: in WAL mode it sees one snapshot,
    // so a sync landing mid-export never splits the file between two states.
    let conn = store.read_conn();
    let mut stmt = conn
        .prepare(&format!("SELECT {COLUMNS} FROM usage_event ORDER BY ts"))
        .map_err(|e| e.to_string())?;
    let names: Vec<&str> = COLUMNS.split(',').collect();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let failed = |e: std::io::Error| e.to_string();
    out.write_all(if format == Format::Csv { COLUMNS.as_bytes() } else { b"[" }).map_err(failed)?;
    let mut n = 0;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let line = match format {
            Format::Csv => csv_row(row, &names),
            Format::Json => json_row(row, &names).map(|json| format!("{}{json}", if n == 0 { "" } else { "," })),
        };
        write!(out, "\n{}", line.map_err(|e| e.to_string())?).map_err(failed)?;
        n += 1;
        if n % REPORT_EVERY == 0 {
            progress(n);
        }
    }
    out.write_all(if format == Format::Csv { b"\n" } else { b"\n]\n" }).map_err(failed)?;
    out.flush().map_err(failed)?;
    progress(n);
    Ok(())
}

fn csv_row(row: &Row, names: &[&str]) -> rusqlite::Result<String> {
    let mut line = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        match row.get_ref(i)? {
            // Reasoning is a count like the others: none reported is none.
            ValueRef::Null if *name == "reasoning_tokens" => line.push('0'),
            ValueRef::Null | ValueRef::Blob(_) => {}
            ValueRef::Integer(v) => line.push_str(&v.to_string()),
            ValueRef::Real(v) => line.push_str(&v.to_string()),
            ValueRef::Text(t) => {
                let t = String::from_utf8_lossy(t);
                if t.contains([',', '"', '\n', '\r']) {
                    line.push_str(&format!("\"{}\"", t.replace('"', "\"\"")));
                } else {
                    line.push_str(&t);
                }
            }
        }
    }
    Ok(line)
}

fn json_row(row: &Row, names: &[&str]) -> rusqlite::Result<serde_json::Value> {
    let mut item = serde_json::Map::new();
    for (i, name) in names.iter().enumerate() {
        let value = match row.get_ref(i)? {
            ValueRef::Null | ValueRef::Blob(_) => serde_json::Value::Null,
            ValueRef::Integer(v) if matches!(*name, "is_subagent" | "estimated") => (v != 0).into(),
            ValueRef::Integer(v) => v.into(),
            ValueRef::Real(v) => v.into(),
            ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
        };
        item.insert((*name).to_string(), value);
    }
    Ok(item.into())
}

#[cfg(test)]
mod tests {
    use crate::models::{Source, UsageEvent};
    use crate::store::Store;
    use super::Format;

    fn event(id: &str, duration_ms: Option<i64>, ttft_ms: Option<i64>, cw_1h: Option<i64>) -> UsageEvent {
        UsageEvent {
            source: Source::Antigravity,
            source_event_id: id.into(),
            ts: 1700000000000,
            session_id: Some("session-1".into()),
            project: Some("proj".into()),
            provider: None,
            provider_name: None,
            model: Some("gemini-1.5-pro".into()),
            input_tokens: 100,
            output_tokens: 50,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: cw_1h,
            duration_ms,
            ttft_ms,
            is_subagent: false,
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        }
    }

    fn export_csv(events: &[UsageEvent]) -> String {
        let dir = std::env::temp_dir().join(format!("tt-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("usage.db");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&db).unwrap();
        store.insert_events(events).unwrap();
        let path = super::export_rows(&store, &dir, Format::Csv, |_| {}).unwrap();
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn csv_export_writes_header_and_rows() {
        let csv = export_csv(&[
            event("a", Some(1250), Some(320), Some(7)),
            event("b", None, None, None),
        ]);
        let mut lines = csv.lines();
        assert_eq!(
            lines.next().unwrap(),
            "source,ts,session_id,project,model,input_tokens,output_tokens,reasoning_tokens,cache_read_tokens,cache_write_tokens,cache_write_1h_tokens,duration_ms,ttft_ms,is_subagent,cost_usd,estimated,purpose,outcome,workspace,subagent_id,mode"
        );
        let row_a = lines.next().unwrap();
        assert!(row_a.starts_with("antigravity,1700000000000,session-1,proj,gemini-1.5-pro,100,50,0,0,0,7,1250,320,0,"), "{row_a}");
        let row_b = lines.next().unwrap();
        // missing latencies and no 1h split export as empty fields
        assert!(row_b.starts_with("antigravity,1700000000000,session-1,proj,gemini-1.5-pro,100,50,0,0,0,,,,0,"), "{row_b}");
        assert!(lines.next().is_none());
    }

    #[test]
    fn json_export_carries_the_1h_split() {
        let dir = std::env::temp_dir().join(format!("tt-export-json-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("usage.db");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&db).unwrap();
        store.insert_events(&[event("a", None, None, Some(7)), event("b", None, None, None)]).unwrap();
        let mut seen = 0;
        let path = super::export_rows(&store, &dir, Format::Json, |n| seen = n).unwrap();
        assert_eq!(seen, 2);
        // A second export the same day never writes over the first.
        let again = super::export_rows(&store, &dir, Format::Json, |_| {}).unwrap();
        assert!(again != path && again.to_string_lossy().ends_with("-2.json"));
        let text = std::fs::read_to_string(path).unwrap();
        let rows: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(rows[0]["cache_write_1h_tokens"], 7);
        assert_eq!(rows[0]["input_tokens"], 100);
        assert_eq!((&rows[0]["is_subagent"], &rows[1]["cache_write_1h_tokens"]), (&false.into(), &serde_json::Value::Null));
    }
}
