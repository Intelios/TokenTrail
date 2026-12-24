//! Collector audit: read every harness file still on disk into a scratch store,
//! time it, and compare the result with a real database.
//!
//! ```text
//! cargo run --release -p tokentrail-core --example sync_audit -- <scratch.db> [--compare <db>] [collector]
//! ```
//!
//! - Each collector runs twice: a cold pass (everything on disk, as a first launch
//!   or a one-time re-read does) and a warm pass (the idle cost every 30 s sync pays).
//!   Wrap the command in `/usr/bin/time -l` for the peak memory of the whole run, or
//!   name one collector to measure it alone.
//! - `--compare <db>` then reports per source: events only in the fresh read (new
//!   since that database last synced, or missed by it), stored events no longer on
//!   disk (harnesses delete their own logs), and how many shared events differ in
//!   each column. A collector change should leave the column counts at zero except
//!   where it means to correct something.
//!
//! The scratch database is written (use a new path); harness files and the compared
//! database are only ever read.

use rusqlite::Connection;
use std::path::Path;
use std::time::Instant;
use tt_core::collectors::*;
use tt_core::store::Store;

/// The columns compared on shared events: everything a collector decides.
const COLUMNS: &[&str] = &[
    "ts", "session_id", "project", "provider", "provider_name", "model", "input_tokens", "output_tokens",
    "reasoning_tokens", "cache_read_tokens", "cache_write_tokens", "cache_write_1h_tokens", "duration_ms",
    "ttft_ms", "is_subagent", "cost_usd", "estimated", "purpose", "outcome", "workspace", "subagent_id", "mode",
];

fn main() {
    let mut args = std::env::args().skip(1);
    let mut scratch = None;
    let mut compare = None;
    let mut only = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--compare" => compare = args.next(),
            _ if scratch.is_none() => scratch = Some(a),
            _ => only = Some(a),
        }
    }
    let Some(scratch) = scratch else {
        eprintln!("usage: sync_audit <scratch.db> [--compare <db>] [collector]");
        std::process::exit(2);
    };
    let home = dirs::home_dir().expect("home folder");
    let t = Instant::now();
    let store = Store::open(Path::new(&scratch)).expect("open scratch store");
    println!("open {:.1} ms", ms(t));
    type Collect = fn(&Store, &Path) -> Result<usize, String>;
    let runs: Vec<(&str, Collect)> = vec![
        ("zcode", zcode::collect),
        ("claude_code", claude_code::collect),
        ("codex", codex::collect),
        ("opencode", opencode::collect),
        ("gemini", gemini::collect),
        ("antigravity", antigravity::collect),
        ("devin", devin::collect),
        ("deepseek_harness", deepseek_harness::collect),
        ("vibe", vibe::collect),
        ("wackchatter", wackchatter::collect),
        ("wackcode", wackcode::collect),
        ("workbuddy", workbuddy::collect),
        ("grok_build", grok_build::collect),
    ];
    for pass in ["cold", "warm"] {
        let all = Instant::now();
        for (name, collect) in &runs {
            if only.as_deref().is_some_and(|o| o != *name) {
                continue;
            }
            let t = Instant::now();
            let result = collect(&store, &home);
            println!("{pass:4} {name:17} {:>9.1} ms  {result:?}", ms(t));
        }
        println!("{pass:4} {:17} {:>9.1} ms", "TOTAL", ms(all));
    }
    drop(store);
    if let Some(db) = compare {
        report(&scratch, &db).expect("compare");
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn report(scratch: &str, db: &str) -> rusqlite::Result<()> {
    let conn = Connection::open(scratch)?;
    let uri = format!("file:{}?mode=ro", db.replace('?', "%3f").replace('#', "%23"));
    conn.execute("ATTACH ?1 AS other", [uri])?;
    let sources: Vec<String> = conn
        .prepare("SELECT DISTINCT source FROM usage_event UNION SELECT DISTINCT source FROM other.usage_event ORDER BY 1")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let differs = |col: &str| format!("SUM(f.{col} IS NOT d.{col})");
    let diff_sql = format!(
        "SELECT COUNT(*), {} FROM usage_event f JOIN other.usage_event d
           ON d.source = f.source AND d.source_event_id = f.source_event_id WHERE f.source = ?1",
        COLUMNS.iter().map(|c| differs(c)).collect::<Vec<_>>().join(", ")
    );
    let any_differs = COLUMNS.iter().map(|c| format!("f.{c} IS NOT d.{c}")).collect::<Vec<_>>().join(" OR ");
    println!("\ncompare with {db}");
    for source in sources {
        let fresh_only: (i64, Option<String>, Option<String>) = conn.query_row(
            "SELECT COUNT(*), datetime(MIN(ts) / 1000, 'unixepoch'), datetime(MAX(ts) / 1000, 'unixepoch')
             FROM usage_event f WHERE f.source = ?1 AND NOT EXISTS (SELECT 1 FROM other.usage_event d
               WHERE d.source = f.source AND d.source_event_id = f.source_event_id)",
            [&source],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let stored_only: i64 = conn.query_row(
            "SELECT COUNT(*) FROM other.usage_event d WHERE d.source = ?1 AND NOT EXISTS (SELECT 1 FROM usage_event f
               WHERE f.source = d.source AND f.source_event_id = d.source_event_id)",
            [&source],
            |r| r.get(0),
        )?;
        let (shared, columns): (i64, Vec<i64>) = conn.query_row(&diff_sql, [&source], |r| {
            Ok((r.get(0)?, (1..=COLUMNS.len()).map(|i| r.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0))).collect::<Result<_, _>>()?))
        })?;
        let changed: Vec<String> = COLUMNS
            .iter()
            .zip(&columns)
            .filter(|(_, n)| **n > 0)
            .map(|(c, n)| format!("{c} {n}"))
            .collect();
        println!(
            "{source:17} shared {shared:>7}  fresh-only {:>6}{}  stored-only {stored_only:>7}  differ: {}",
            fresh_only.0,
            match (&fresh_only.1, &fresh_only.2) {
                (Some(a), Some(b)) if fresh_only.0 > 0 => format!(" ({a} .. {b})"),
                _ => String::new(),
            },
            if changed.is_empty() { "none".to_string() } else { changed.join(", ") }
        );
        let examples: Vec<String> = conn
            .prepare(&format!(
                "SELECT f.source_event_id FROM usage_event f JOIN other.usage_event d
                   ON d.source = f.source AND d.source_event_id = f.source_event_id
                 WHERE f.source = ?1 AND ({any_differs}) LIMIT 5"
            ))?
            .query_map([&source], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for id in examples {
            println!("{:19}differs: {id}", "");
        }
        if fresh_only.0 > 0 && fresh_only.0 <= 10 {
            let ids: Vec<String> = conn
                .prepare(
                    "SELECT source_event_id FROM usage_event f WHERE f.source = ?1 AND NOT EXISTS (SELECT 1
                       FROM other.usage_event d WHERE d.source = f.source AND d.source_event_id = f.source_event_id)",
                )?
                .query_map([&source], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for id in ids {
                println!("{:19}fresh-only: {id}", "");
            }
        }
    }
    Ok(())
}
