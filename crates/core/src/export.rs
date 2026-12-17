//! Full-history export of `usage_event` as CSV or JSON, unfiltered by hidden
//! models or aliases: an export is the raw record, not a view of it.

use std::path::Path;

use crate::store::Store;

/// Write every stored event to a new `tokentrail-<unix secs>.{csv,json}` in
/// `dir` and return its path. A full-table read and a file write that can take
/// seconds on a large history: call it off the UI thread.
pub fn export_rows(store: &Store, dir: &Path, format: &str) -> Result<String, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // One SELECT on its own read connection: in WAL mode it sees one snapshot,
    // so a sync landing mid-export never splits the file between two states.
    let conn = store.read_conn();

    let mut stmt = conn
        .prepare(
            "SELECT source, ts, session_id, project, model, input_tokens, output_tokens,
                    reasoning_tokens, cache_read_tokens, cache_write_tokens, cache_write_1h_tokens,
                    duration_ms, ttft_ms,
                    is_subagent, cost_usd, estimated, purpose, outcome, workspace, subagent_id, mode
             FROM usage_event ORDER BY ts",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, Option<i64>>(10)?,
                r.get::<_, Option<i64>>(11)?,
                r.get::<_, Option<i64>>(12)?,
                r.get::<_, i64>(13)?,
                r.get::<_, Option<f64>>(14)?,
                r.get::<_, i64>(15)?,
                r.get::<_, Option<String>>(16)?,
                r.get::<_, Option<String>>(17)?,
                r.get::<_, Option<String>>(18)?,
                r.get::<_, Option<String>>(19)?,
                r.get::<_, Option<String>>(20)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let path = match format {
        "json" => dir.join(format!("tokentrail-{stamp}.json")),
        _ => dir.join(format!("tokentrail-{stamp}.csv")),
    };
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
    match format {
        "json" => {
            let items: Vec<serde_json::Value> = rows
                .iter()
                .map(|r| {
                    serde_json::json!({
                        "source": r.0, "ts": r.1, "session_id": r.2, "project": r.3,
                        "model": r.4, "input_tokens": r.5, "output_tokens": r.6,
                        "reasoning_tokens": r.7, "cache_read_tokens": r.8,
                        "cache_write_tokens": r.9, "cache_write_1h_tokens": r.10,
                        "duration_ms": r.11, "ttft_ms": r.12,
                        "is_subagent": r.13 != 0, "cost_usd": r.14,
                        "estimated": r.15 != 0,
                        "purpose": r.16, "outcome": r.17, "workspace": r.18, "subagent_id": r.19,
                        "mode": r.20,
                    })
                })
                .collect();
            serde_json::to_writer_pretty(&mut out, &items).map_err(|e| e.to_string())?;
        }
        _ => {
            let esc = |s: &str| {
                if s.contains(',') || s.contains('"') || s.contains('\n') {
                    format!("\"{}\"", s.replace('"', "\"\""))
                } else {
                    s.to_string()
                }
            };
            writeln!(
                out,
                "source,ts,session_id,project,model,input_tokens,output_tokens,reasoning_tokens,cache_read_tokens,cache_write_tokens,cache_write_1h_tokens,duration_ms,ttft_ms,is_subagent,cost_usd,estimated,purpose,outcome,workspace,subagent_id,mode"
            )
            .map_err(|e| e.to_string())?;
            for r in &rows {
                writeln!(
                    out,
                    "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                    esc(&r.0), r.1, esc(r.2.as_deref().unwrap_or("")),
                    esc(r.3.as_deref().unwrap_or("")), esc(r.4.as_deref().unwrap_or("")),
                    r.5, r.6, r.7.unwrap_or(0), r.8, r.9,
                    r.10.map(|d| d.to_string()).unwrap_or_default(),
                    r.11.map(|d| d.to_string()).unwrap_or_default(),
                    r.12.map(|t| t.to_string()).unwrap_or_default(),
                    r.13,
                    r.14.map(|c| c.to_string()).unwrap_or_default(),
                    r.15,
                    esc(r.16.as_deref().unwrap_or("")), esc(r.17.as_deref().unwrap_or("")),
                    esc(r.18.as_deref().unwrap_or("")), esc(r.19.as_deref().unwrap_or("")),
                    esc(r.20.as_deref().unwrap_or("")),
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use crate::models::{Source, UsageEvent};
    use crate::store::Store;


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
        let path = super::export_rows(&store, &dir, "csv").unwrap();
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
        store.insert_events(&[event("a", None, None, Some(7))]).unwrap();
        let path = super::export_rows(&store, &dir, "json").unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        let rows: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(rows[0]["cache_write_1h_tokens"], 7);
        assert_eq!(rows[0]["input_tokens"], 100);
    }
}
