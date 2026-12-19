//! Settings' sources: where each harness's calls are read from and how many
//! have been kept, and TokenTrail's own files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::aggregate::{self, DbResult, TOKENS};
use crate::collectors;
use crate::store::Store;

/// Days in a harness's trend: the last 90, today included, oldest first.
pub const TREND_DAYS: usize = 90;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    /// Every call kept, hidden models' too.
    pub calls: i64,
    pub first: i64,
    pub last: i64,
    /// Tokens a UTC day.
    pub trend: [i64; TREND_DAYS],
    /// The share of its calls whose tokens the app estimated itself.
    pub estimated: f64,
}

/// One folder a harness is read from.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub source: String,
    /// What this folder's app is called, for a harness read from several.
    pub name: String,
    pub path: String,
    pub found: bool,
}

/// A harness, every folder it is read from, and what has been kept of it. A
/// call doesn't record which folder it came from, so the count is for all.
#[derive(Debug, Clone, PartialEq)]
pub struct Harness {
    pub source: String,
    pub places: Vec<Place>,
    pub kept: Option<Kept>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourcesPage {
    /// Most calls first.
    pub harnesses: Vec<Harness>,
    pub calls: i64,
    /// The first call kept, epoch ms.
    pub since: Option<i64>,
    pub database: PathBuf,
    /// The database and its write-ahead log on disk.
    pub bytes: u64,
    /// The weekly copy, and when it was written (epoch ms).
    pub copy: Option<(PathBuf, i64)>,
    /// When models.dev last answered about prices (epoch ms, 0: never).
    pub prices: i64,
    /// TokenTrail 1's history, if this machine has it: when it was last
    /// brought over (epoch ms, 0: never).
    pub tt1: Option<i64>,
}

pub fn sources_page(store: &Store, home: &Path, tt1: bool) -> DbResult<SourcesPage> {
    let mut harnesses: Vec<Harness> = Vec::new();
    for s in collectors::source_status(home) {
        let place = Place { source: s.source.clone(), name: s.display.to_lowercase(), path: s.path, found: s.found };
        match harnesses.iter_mut().find(|h| h.source == s.source) {
            Some(h) => h.places.push(place),
            None => harnesses.push(Harness { source: s.source, places: vec![place], kept: None }),
        }
    }
    let mut kept = kept(store)?;
    for h in &mut harnesses {
        h.kept = kept.remove(&h.source);
    }
    harnesses.sort_by_key(|h| std::cmp::Reverse(h.kept.as_ref().map_or(0, |k| k.calls)));
    let database = store.path().to_path_buf();
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let mut wal = database.clone().into_os_string();
    wal.push("-wal");
    let copied = store.get_watermark("backup_at");
    Ok(SourcesPage {
        calls: harnesses.iter().filter_map(|h| h.kept.as_ref()).map(|k| k.calls).sum(),
        since: harnesses.iter().filter_map(|h| h.kept.as_ref()).map(|k| k.first).min(),
        harnesses,
        bytes: size(&database) + size(Path::new(&wal)),
        copy: store.snapshot_path().filter(|p| copied > 0 && p.exists()).map(|p| (p, copied * 1000)),
        database,
        prices: store.get_watermark(crate::prices::CHECKED_AT),
        tt1: tt1.then(|| store.get_watermark("tt1_imported_at")),
    })
}

fn kept(store: &Store) -> DbResult<HashMap<String, Kept>> {
    let today = aggregate::now_ms().div_euclid(DAY_MS);
    let sql = format!(
        "SELECT u.source, u.ts / {DAY_MS}, SUM(u.n), MIN(u.min_ts), MAX(u.max_ts), SUM({TOKENS}), SUM(u.estimated * u.n)
         FROM {R} u GROUP BY u.source_ref, 2",
        R = aggregate::usage_rows(None)
    );
    let conn = store.read_conn();
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut out: HashMap<String, Kept> = HashMap::new();
    while let Some(r) = rows.next()? {
        let (first, last): (i64, i64) = (r.get(3)?, r.get(4)?);
        let k = out
            .entry(r.get(0)?)
            .or_insert(Kept { calls: 0, first, last, trend: [0; TREND_DAYS], estimated: 0.0 });
        k.calls += r.get::<_, i64>(2)?;
        k.first = k.first.min(first);
        k.last = k.last.max(last);
        k.estimated += r.get::<_, f64>(6)?;
        let back = today - r.get::<_, i64>(1)?;
        if (0..TREND_DAYS as i64).contains(&back) {
            k.trend[TREND_DAYS - 1 - back as usize] += r.get::<_, i64>(5)?;
        }
    }
    for k in out.values_mut() {
        k.estimated /= k.calls.max(1) as f64;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    #[test]
    fn harnesses_count_everything_kept_whatever_folder_it_came_from() {
        let home = collectors::test_home("sources-page");
        let store = Store::open(&home.join("usage.db")).unwrap();
        std::fs::create_dir_all(home.join(".claude/projects")).unwrap();
        let now = aggregate::now_ms();
        let event = |id: &str, source: Source, ts: i64, estimated: bool| UsageEvent {
            source,
            source_event_id: id.into(),
            ts,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some("m".into()),
            input_tokens: 10,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        };
        store
            .insert_events(&[
                event("a", Source::WackCode, now - 200 * DAY_MS, false),
                event("b", Source::WackCode, now, false),
                event("c", Source::WackCode, now, false),
                event("d", Source::WackChatter, now - DAY_MS, true),
                event("e", Source::WackChatter, now - DAY_MS, false),
            ])
            .unwrap();
        // Hidden models are still kept, so they still count here.
        store.hide_models(&["m".into()]).unwrap();
        let page = sources_page(&store, &home, false).unwrap();
        assert_eq!((page.calls, page.since), (5, Some(now - 200 * DAY_MS)));
        let top = &page.harnesses[0];
        assert_eq!((top.source.as_str(), top.places.len()), ("wackcode", 2));
        let kept = top.kept.as_ref().unwrap();
        assert_eq!((kept.calls, kept.trend[TREND_DAYS - 1], kept.trend.iter().sum::<i64>()), (3, 20, 20));
        assert_eq!(page.harnesses[1].kept.as_ref().unwrap().estimated, 0.5);
        let claude = page.harnesses.iter().find(|h| h.source == "claude_code").unwrap();
        assert!(claude.places[0].found && claude.kept.is_none());
        assert!(page.bytes > 0 && page.copy.is_none() && page.tt1.is_none());
        let _ = std::fs::remove_dir_all(&home);
    }
}
