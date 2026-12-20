//! Compact in-memory projection of `usage_rollup` (plus any pre-1970 events and
//! straddling mid-hour alias cutovers), memoised on [`Store`] and invalidated in
//! O(1) whenever the database changes.
//!
//! A multi-year history holds hundreds of thousands of events but only a few
//! thousand hourly rollup buckets (~0.7 MB in RAM). Reading the rollup once
//! without SQL joins, correlated `NOT_HIDDEN` subqueries, or per-row `date()`
//! formatting lets every page aggregate in a single cache-resident pass.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use rusqlite::Connection;

use crate::aggregate::DbResult;
use crate::families;
use crate::store::{Store, ALIAS_OPEN_END};

pub(crate) const FLAG_ESTIMATED: u8 = 1 << 0;
pub(crate) const FLAG_SUBAGENT: u8 = 1 << 1;
pub(crate) const FLAG_PRICED: u8 = 1 << 2;
pub(crate) const FLAG_HIDDEN: u8 = 1 << 3;

/// One resolved hourly bucket (or single pre-1970 / straddling / partial-hour
/// event). Every repeated string is a compact index into [`RollupCache`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct RollupRow {
    pub hour: i64,
    pub min_ts: i64,
    pub max_ts: i64,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub reasoning: i64,
    pub cost: f64,
    pub day: i32,
    pub n: u32,
    pub session_ref: u32,
    pub source: u16,
    pub raw_model: u16,
    pub model: u16,
    pub raw_project: u16,
    pub project: u16,
    pub flags: u8,
}

impl RollupRow {
    #[inline]
    pub fn tokens(&self) -> i64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    #[inline]
    pub fn is_estimated(&self) -> bool {
        self.flags & FLAG_ESTIMATED != 0
    }

    #[inline]
    pub fn is_subagent(&self) -> bool {
        self.flags & FLAG_SUBAGENT != 0
    }

    #[inline]
    pub fn is_priced(&self) -> bool {
        self.flags & FLAG_PRICED != 0
    }

    #[inline]
    pub fn is_hidden(&self) -> bool {
        self.flags & FLAG_HIDDEN != 0
    }

    #[allow(dead_code)]
    #[inline]
    pub fn cost_usd(&self) -> Option<f64> {
        self.is_priced().then_some(self.cost)
    }

    /// UTC hour 0..24, matching SQLite `CAST(strftime('%H', ts/1000, 'unixepoch') AS INTEGER)`.
    #[inline]
    pub fn utc_hour(&self) -> usize {
        ((self.min_ts / 1000).rem_euclid(86_400) / 3600) as usize
    }
}

/// UTC day number matching SQLite `date(ts / 1000, 'unixepoch')` (where `ts / 1000`
/// truncates toward zero before converting Unix seconds to UTC calendar day).
#[inline]
pub(crate) fn ts_to_day(ts: i64) -> i32 {
    (ts / 1000).div_euclid(86_400) as i32
}

/// Format a UTC day number (days since 1970-01-01) as `YYYY-MM-DD`.
/// Uses Howard Hinnant's civil-from-days algorithm: exact for all Gregorian dates.
pub(crate) fn format_day(day: i32) -> String {
    let (y, m, d) = civil_from_days(day as i64);
    if (0..=9999).contains(&y) {
        let mut buf = [b'0'; 10];
        let y = y as u32;
        buf[0] = b'0' + (y / 1000) as u8;
        buf[1] = b'0' + ((y / 100) % 10) as u8;
        buf[2] = b'0' + ((y / 10) % 10) as u8;
        buf[3] = b'0' + (y % 10) as u8;
        buf[4] = b'-';
        buf[5] = b'0' + (m / 10) as u8;
        buf[6] = b'0' + (m % 10) as u8;
        buf[7] = b'-';
        buf[8] = b'0' + (d / 10) as u8;
        buf[9] = b'0' + (d % 10) as u8;
        // Safety: all bytes are ASCII digits and '-'.
        String::from_utf8(buf.to_vec()).unwrap()
    } else {
        format!("{y:04}-{m:02}-{d:02}")
    }
}

#[inline]
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    (y as i32, m as u32, d as u32)
}

/// Parse a `YYYY-MM-DD` UTC date into days since `1970-01-01`.
/// Fast Howard Hinnant inverse for 4-digit years; falls back to `jiff` on unusual inputs.
#[inline]
pub(crate) fn parse_day(s: &str) -> Option<i32> {
    let b = s.as_bytes();
    if b.len() == 10 && b[4] == b'-' && b[7] == b'-' {
        let d = |i: usize| b[i].wrapping_sub(b'0');
        let y0 = d(0);
        let y1 = d(1);
        let y2 = d(2);
        let y3 = d(3);
        let m0 = d(5);
        let m1 = d(6);
        let d0 = d(8);
        let d1 = d(9);
        if (y0 | y1 | y2 | y3 | m0 | m1 | d0 | d1) < 10 {
            let y = y0 as i64 * 1000 + y1 as i64 * 100 + y2 as i64 * 10 + y3 as i64;
            let m = m0 as u32 * 10 + m1 as u32;
            let day = d0 as u32 * 10 + d1 as u32;
            if (1..=12).contains(&m) && day >= 1 && day <= days_in_month(y, m) {
                return Some(days_from_civil(y, m, day) as i32);
            }
            return None;
        }
    }
    let date = s.parse::<jiff::civil::Date>().ok()?;
    Some(days_from_civil(date.year() as i64, date.month() as u32, date.day() as u32) as i32)
}

#[inline]
fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

#[inline]
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[inline]
pub(crate) fn add_cost(acc: &mut Option<f64>, row: &RollupRow) {
    if row.is_priced() {
        *acc = Some(acc.unwrap_or(0.0) + row.cost);
    }
}

pub(crate) struct RollupCache {
    pub sources: Vec<String>,
    /// Index 0 is `""` representing SQL NULL (`model_ref == 0`).
    pub raw_models: Vec<String>,
    /// Sorted lexicographically (matching `Standings` model order).
    pub models: Vec<String>,
    pub model_families: Vec<&'static str>,
    /// Index 0 is `""` representing SQL NULL (`project_ref == 0`).
    pub raw_projects: Vec<String>,
    /// Canonical project names (`COALESCE(pj.canonical, u.project, 'unknown')`).
    pub projects: Vec<String>,
    /// True when `raw_project` is non-NULL, non-empty, not `'unknown'`, and its
    /// canonical project is not `'unknown'`.
    pub raw_project_is_named: Vec<bool>,
    pub unknown_project: Option<u16>,
    /// Pre-1970 events (`ts < 0`), 1 row per event.
    pub pre_1970: Vec<RollupRow>,
    /// Resolved buckets for `ts >= 0`, sorted by `hour` ascending.
    pub rows: Vec<RollupRow>,

    // Lookup tables for boundary-hour event resolution and direct `event` queries.
    source_ref_map: HashMap<i64, u16>,
    model_ref_fast: Vec<u16>,
    model_ref_map: HashMap<i64, u16>,
    project_ref_fast: Vec<u16>,
    project_ref_map: HashMap<i64, u16>,
    model_static: Vec<Option<(u16, bool)>>,
    alias_segments: HashMap<u16, Vec<(i64, i64, u16, bool)>>,
    alias_from_ts: HashMap<u16, Vec<(i64, i64)>>,
    raw_hidden: Vec<bool>,
    project_canonical_map: Vec<u16>,
    model_index: HashMap<String, u16>,
    project_index: HashMap<String, u16>,
    model_to_refs: Vec<Vec<i64>>,
    sessions: OnceLock<HashMap<u32, String>>,
    /// Distinct `model_ref` values that map to `"unknown"` or a named model, plus
    /// which `raw_model` dense index owns which `model_ref`.
    model_ref_to_raw_name: HashMap<i64, String>,
}

/// A slice/view over [`RollupCache`] for a requested window (`None` for all time
/// including pre-1970, or `Some(since)` for `ts >= since`).
pub(crate) struct RollupWindow<'a> {
    pub cache: &'a RollupCache,
    pre: &'a [RollupRow],
    pre_min_ts: Option<i64>,
    extra: Vec<RollupRow>,
    main: &'a [RollupRow],
}

impl<'a> RollupWindow<'a> {
    #[inline]
    pub fn for_each_visible(&self, mut f: impl FnMut(&RollupRow)) {
        if let Some(cut) = self.pre_min_ts {
            for r in self.pre {
                if !r.is_hidden() && r.min_ts >= cut {
                    f(r);
                }
            }
        } else {
            for r in self.pre {
                if !r.is_hidden() {
                    f(r);
                }
            }
        }
        for r in &self.extra {
            if !r.is_hidden() {
                f(r);
            }
        }
        for r in self.main {
            if !r.is_hidden() {
                f(r);
            }
        }
    }

    #[inline]
    pub fn for_each_all(&self, mut f: impl FnMut(&RollupRow)) {
        if let Some(cut) = self.pre_min_ts {
            for r in self.pre {
                if r.min_ts >= cut {
                    f(r);
                }
            }
        } else {
            for r in self.pre {
                f(r);
            }
        }
        for r in &self.extra {
            f(r);
        }
        for r in self.main {
            f(r);
        }
    }
}

impl RollupCache {
    /// Load or reuse the store's memoised rollup cache. Must be called BEFORE
    /// taking `store.read_conn()` (an in-memory store shares one writer mutex).
    pub(crate) fn get(store: &Store) -> DbResult<Arc<RollupCache>> {
        let key = store.cache_key()?;
        store.rollup.get_or_compute(key, || Self::build(store))
    }

    pub(crate) fn model_id(&self, name: &str) -> Option<u16> {
        self.model_index.get(name).copied()
    }

    pub(crate) fn project_id(&self, name: &str) -> Option<u16> {
        self.project_index.get(name).copied()
    }

    /// Every SQLite `event.model_ref` value that can display as `model_id`
    /// (includes `0` when the display model is `"unknown"`).
    pub(crate) fn model_refs(&self, model_id: u16) -> &[i64] {
        self.model_to_refs.get(model_id as usize).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Every SQLite `event.model_ref` value that can display as any model in `family`.
    pub(crate) fn family_model_refs(&self, family: &str) -> Vec<i64> {
        let mut refs = Vec::new();
        for (mid, &fam) in self.model_families.iter().enumerate() {
            if fam == family {
                refs.extend_from_slice(&self.model_to_refs[mid]);
            }
        }
        refs.sort_unstable();
        refs.dedup();
        refs
    }

    /// Map a SQLite `source_ref` to its dense index in `self.sources`.
    pub(crate) fn resolve_source_ref(&self, source_ref: i64) -> Option<u16> {
        self.source_ref_map.get(&source_ref).copied()
    }

    /// Map a SQLite `project_ref` to its canonical project index in `self.projects`,
    /// matching SQL `COALESCE(pj.canonical, u.project, 'unknown')`.
    #[inline]
    pub(crate) fn project_id_for_raw_ref(&self, project_ref: i64) -> u16 {
        let unknown = self.unknown_project.unwrap_or(0);
        if project_ref == 0 {
            return unknown;
        }
        let raw = if project_ref > 0 && (project_ref as usize) < self.project_ref_fast.len() {
            self.project_ref_fast[project_ref as usize]
        } else {
            self.project_ref_map.get(&project_ref).copied().unwrap_or(0)
        };
        if raw == 0 {
            unknown
        } else {
            self.project_canonical_map[raw as usize]
        }
    }

    /// Like [`Self::project_id_for_raw_ref`], also folding an empty raw string
    /// `""` to `"unknown"` (matching `pages::wackcode`).
    #[inline]
    pub(crate) fn project_id_for_raw_ref_nonempty(&self, project_ref: i64) -> u16 {
        let unknown = self.unknown_project.unwrap_or(0);
        if project_ref == 0 {
            return unknown;
        }
        let raw = if project_ref > 0 && (project_ref as usize) < self.project_ref_fast.len() {
            self.project_ref_fast[project_ref as usize]
        } else {
            self.project_ref_map.get(&project_ref).copied().unwrap_or(0)
        };
        if raw != 0 && !self.raw_projects[raw as usize].is_empty() {
            self.project_canonical_map[raw as usize]
        } else {
            unknown
        }
    }

    /// Civil `(year, month, day)` for a UTC day number (days since 1970-01-01).
    pub(crate) fn civil_ymd(day: i32) -> (i32, u32, u32) {
        civil_from_days(day as i64)
    }

    /// Resolve a raw SQLite `(model_ref, ts)` pair to `(display_model_id, is_hidden)`.
    /// Used by direct `event` queries (`comparison_timing`, `milestone_achievements`, WackCode).
    #[inline]
    pub(crate) fn resolve_raw_model_ref(&self, model_ref: i64, ts: i64) -> Option<(u16, bool)> {
        let raw = if model_ref == 0 {
            0
        } else if model_ref > 0 && (model_ref as usize) < self.model_ref_fast.len() {
            let idx = self.model_ref_fast[model_ref as usize];
            if idx == 0 {
                return None;
            }
            idx
        } else {
            *self.model_ref_map.get(&model_ref)?
        };
        Some(self.resolve_model(raw, ts))
    }

    /// Resolve `(raw_model_idx, ts)` to the `model_alias.from_ts` of the matching
    /// segment, or `-1` when no alias segment covers `ts` (`names_page`).
    pub(crate) fn alias_side(&self, raw_model: u16, ts: i64) -> i64 {
        if let Some(segs) = self.alias_from_ts.get(&raw_model) {
            for &(from, until) in segs {
                if ts >= from && ts < until {
                    return from;
                }
            }
        }
        -1
    }

    /// Lazily load `dict_session` (`session_ref -> session_id`) once per cache.
    pub(crate) fn sessions(&self, store: &Store) -> DbResult<&HashMap<u32, String>> {
        if let Some(map) = self.sessions.get() {
            return Ok(map);
        }
        let conn = store.read_conn();
        let mut stmt = conn.prepare_cached("SELECT id, text FROM dict_session")?;
        let mut map = HashMap::new();
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let text: String = r.get(1)?;
            map.insert(id as u32, text);
        }
        let _ = self.sessions.set(map);
        Ok(self.sessions.get().expect("just set"))
    }

    /// Raw model name for a `model_ref` (`None` when `model_ref == 0`).
    #[allow(dead_code)]
    pub(crate) fn raw_model_name_for_ref(&self, model_ref: i64) -> Option<&str> {
        self.model_ref_to_raw_name.get(&model_ref).map(String::as_str)
    }

    /// Slice the cache for `since`: `None` includes all time (including `ts < 0`);
    /// `Some(cut)` includes only events with `ts >= cut`.
    pub(crate) fn window(&self, store: &Store, since: Option<i64>) -> DbResult<RollupWindow<'_>> {
        let Some(cut) = since else {
            return Ok(RollupWindow {
                cache: self,
                pre: &self.pre_1970,
                pre_min_ts: None,
                extra: Vec::new(),
                main: &self.rows,
            });
        };
        if cut == 0 {
            return Ok(RollupWindow {
                cache: self,
                pre: &[],
                pre_min_ts: None,
                extra: Vec::new(),
                main: &self.rows,
            });
        }
        if cut < 0 {
            return Ok(RollupWindow {
                cache: self,
                pre: &self.pre_1970,
                pre_min_ts: Some(cut),
                extra: Vec::new(),
                main: &self.rows,
            });
        }
        let cut_hour = cut / 3_600_000;
        let start = self.rows.partition_point(|r| r.hour < cut_hour);
        let after = start + self.rows[start..].partition_point(|r| r.hour == cut_hour);
        let boundary = &self.rows[start..after];

        // Fast path: if no bucket in `cut_hour` spans across `cut`, we need no SQLite read.
        let splits = boundary.iter().any(|r| r.min_ts < cut && r.max_ts >= cut);
        if !splits {
            let mut extra = Vec::new();
            for r in boundary {
                if r.min_ts >= cut {
                    extra.push(*r);
                }
            }
            return Ok(RollupWindow {
                cache: self,
                pre: &[],
                pre_min_ts: None,
                extra,
                main: &self.rows[after..],
            });
        }

        // Exact path: only the single boundary hour `[cut, (cut_hour + 1) * 3_600_000)`
        // is read from `event` (via `idx_event_ts`).
        let edge_ts = (cut_hour + 1) * 3_600_000;
        let conn = store.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT source_ref, model_ref, project_ref, session_ref, estimated, is_subagent,
                    ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    COALESCE(reasoning_tokens, 0), cost_usd
             FROM event
             WHERE ts >= ?1 AND ts < ?2",
        )?;
        let mut extra = Vec::new();
        let mut q = stmt.query(rusqlite::params![cut, edge_ts])?;
        while let Some(r) = q.next()? {
            if let Some(row) = self.row_from_event(r)? {
                extra.push(row);
            }
        }
        Ok(RollupWindow {
            cache: self,
            pre: &[],
            pre_min_ts: None,
            extra,
            main: &self.rows[after..],
        })
    }

    fn resolve_model(&self, raw: u16, ts: i64) -> (u16, bool) {
        if ts >= 0 {
            if let Some(static_res) = self.model_static[raw as usize] {
                return static_res;
            }
        }
        if let Some(segs) = self.alias_segments.get(&raw) {
            for &(from, until, mid, hidden) in segs {
                if ts >= from && ts < until {
                    return (mid, hidden);
                }
            }
        }
        // Outside every alias segment: shows as the raw name itself.
        let name = if raw == 0 { "unknown" } else { self.raw_models[raw as usize].as_str() };
        let mid = self.model_index.get(name).copied().unwrap_or(0);
        (mid, self.raw_hidden[raw as usize])
    }

    fn row_from_event(&self, r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<RollupRow>> {
        let source_ref: i64 = r.get(0)?;
        let model_ref: i64 = r.get(1)?;
        let project_ref: i64 = r.get(2)?;
        let session_ref: i64 = r.get(3)?;
        let estimated: i64 = r.get(4)?;
        let is_subagent: i64 = r.get(5)?;
        let ts: i64 = r.get(6)?;
        let input: i64 = r.get(7)?;
        let output: i64 = r.get(8)?;
        let cache_read: i64 = r.get(9)?;
        let cache_write: i64 = r.get(10)?;
        let reasoning: i64 = r.get(11)?;
        let cost_opt: Option<f64> = r.get(12)?;

        let Some(&source) = self.source_ref_map.get(&source_ref) else {
            return Ok(None);
        };
        let raw_model = if model_ref == 0 {
            0
        } else {
            match self.model_ref_map.get(&model_ref) {
                Some(&idx) => idx,
                None => return Ok(None),
            }
        };
        let raw_project = if project_ref == 0 {
            0
        } else {
            match self.project_ref_map.get(&project_ref) {
                Some(&idx) => idx,
                None => return Ok(None),
            }
        };
        let (model, hidden) = self.resolve_model(raw_model, ts);
        let project = self.project_canonical_map[raw_project as usize];
        let mut flags = 0u8;
        if estimated != 0 {
            flags |= FLAG_ESTIMATED;
        }
        if is_subagent != 0 {
            flags |= FLAG_SUBAGENT;
        }
        let cost = match cost_opt {
            Some(c) => {
                flags |= FLAG_PRICED;
                c
            }
            None => 0.0,
        };
        if hidden {
            flags |= FLAG_HIDDEN;
        }
        Ok(Some(RollupRow {
            hour: ts / 3_600_000,
            min_ts: ts,
            max_ts: ts,
            input,
            output,
            cache_read,
            cache_write,
            reasoning,
            cost,
            day: ts_to_day(ts),
            n: 1,
            session_ref: session_ref as u32,
            source,
            raw_model,
            model,
            raw_project,
            project,
            flags,
        }))
    }

    fn build(store: &Store) -> DbResult<Self> {
        let conn = store.read_conn();
        Self::build_from_conn(&conn)
    }

    fn build_from_conn(conn: &Connection) -> DbResult<Self> {
        // 1. Load small dictionaries and settings tables in one shot.
        let mut sources = Vec::new();
        let mut source_ref_map = HashMap::new();
        {
            let mut stmt = conn.prepare_cached("SELECT id, text FROM dict_source ORDER BY id")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let text: String = r.get(1)?;
                let idx = sources.len() as u16;
                sources.push(text);
                source_ref_map.insert(id, idx);
            }
        }

        let mut raw_models = vec![String::new()]; // 0 = NULL
        let mut model_ref_map = HashMap::new();
        let mut model_ref_fast = Vec::new();
        let mut model_ref_to_raw_name = HashMap::new();
        let mut raw_model_to_sql_ref: Vec<i64> = vec![0];
        {
            let mut stmt = conn.prepare_cached("SELECT id, text FROM dict_model ORDER BY id")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let text: String = r.get(1)?;
                let idx = raw_models.len() as u16;
                model_ref_to_raw_name.insert(id, text.clone());
                raw_models.push(text);
                raw_model_to_sql_ref.push(id);
                model_ref_map.insert(id, idx);
                if id > 0 && id <= 8192 {
                    let u = id as usize;
                    if model_ref_fast.len() <= u {
                        model_ref_fast.resize(u + 1, 0);
                    }
                    model_ref_fast[u] = idx;
                }
            }
        }

        let hidden_set: HashSet<String> = {
            let mut stmt = conn.prepare_cached("SELECT name FROM hidden_model")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };

        // Load model_alias segments keyed by alias text.
        let mut raw_aliases: HashMap<String, Vec<(i64, i64, String)>> = HashMap::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT alias, from_ts, until_ts, canonical FROM model_alias ORDER BY alias, from_ts",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let alias: String = r.get(0)?;
                let from_ts: i64 = r.get(1)?;
                let until_ts: i64 = r.get(2)?;
                let canonical: String = r.get(3)?;
                raw_aliases.entry(alias).or_default().push((from_ts, until_ts, canonical));
            }
        }

        // Collect every possible display model name (sorted lexicographically so dense
        // model indices directly match `Standings` tie-break order).
        let mut model_name_set: HashSet<String> = HashSet::new();
        model_name_set.insert("unknown".to_string());
        for raw in raw_models.iter().skip(1) {
            model_name_set.insert(raw.clone());
        }
        for segs in raw_aliases.values() {
            for (_, _, canonical) in segs {
                model_name_set.insert(canonical.clone());
            }
        }
        let mut models: Vec<String> = model_name_set.into_iter().collect();
        models.sort();
        let model_families: Vec<&'static str> = models.iter().map(|m| families::family_for(m)).collect();
        let model_index: HashMap<String, u16> =
            models.iter().enumerate().map(|(i, m)| (m.clone(), i as u16)).collect();

        // Precompute resolution tables per raw_model index.
        let mut model_static: Vec<Option<(u16, bool)>> = Vec::with_capacity(raw_models.len());
        let mut raw_hidden: Vec<bool> = Vec::with_capacity(raw_models.len());
        let mut alias_segments: HashMap<u16, Vec<(i64, i64, u16, bool)>> = HashMap::new();
        let mut alias_from_ts: HashMap<u16, Vec<(i64, i64)>> = HashMap::new();
        // Cutover timestamps per raw_model that can split an hourly bucket.
        let mut cutovers_of: HashMap<u16, Vec<i64>> = HashMap::new();
        let mut model_to_refs: Vec<Vec<i64>> = vec![Vec::new(); models.len()];

        let unknown_mid = model_index["unknown"];
        model_to_refs[unknown_mid as usize].push(0);

        for (raw_idx, raw_name) in raw_models.iter().enumerate() {
            let raw_u16 = raw_idx as u16;
            if raw_idx == 0 {
                let h = hidden_set.contains("unknown");
                raw_hidden.push(h);
                model_static.push(Some((unknown_mid, h)));
                continue;
            }
            let r_hidden = hidden_set.contains(raw_name.as_str());
            raw_hidden.push(r_hidden);
            let sql_ref = raw_model_to_sql_ref[raw_idx];
            if let Some(segs) = raw_aliases.get(raw_name.as_str()) {
                let mut resolved_segs = Vec::with_capacity(segs.len());
                let mut from_list = Vec::with_capacity(segs.len());
                let mut cuts = Vec::new();
                let mut covered_all = false;
                if segs.len() == 1 && segs[0].0 <= 0 && segs[0].1 == ALIAS_OPEN_END {
                    covered_all = true;
                }
                for (from, until, canonical) in segs {
                    let cid = model_index[canonical.as_str()];
                    let h = r_hidden || hidden_set.contains(canonical.as_str());
                    resolved_segs.push((*from, *until, cid, h));
                    from_list.push((*from, *until));
                    if !model_to_refs[cid as usize].contains(&sql_ref) {
                        model_to_refs[cid as usize].push(sql_ref);
                    }
                    if *from > 0 {
                        cuts.push(*from);
                    }
                    if *until < ALIAS_OPEN_END {
                        cuts.push(*until);
                    }
                }
                // Even if aliased for part of time (or from 0 onwards when pre-1970
                // events could exist), unaliased stretches can show as `raw_name`.
                if !(covered_all && segs[0].0 == i64::MIN) {
                    let self_mid = model_index[raw_name.as_str()];
                    if !model_to_refs[self_mid as usize].contains(&sql_ref) {
                        model_to_refs[self_mid as usize].push(sql_ref);
                    }
                }
                alias_from_ts.insert(raw_u16, from_list);
                if covered_all {
                    let (_, _, cid, h) = resolved_segs[0];
                    model_static.push(Some((cid, h)));
                    // Keep segments too so `ts < 0` checks exact `[from, until)`.
                    alias_segments.insert(raw_u16, resolved_segs);
                } else {
                    model_static.push(None);
                    alias_segments.insert(raw_u16, resolved_segs);
                    if !cuts.is_empty() {
                        cutovers_of.insert(raw_u16, cuts);
                    }
                }
            } else {
                let mid = model_index[raw_name.as_str()];
                if !model_to_refs[mid as usize].contains(&sql_ref) {
                    model_to_refs[mid as usize].push(sql_ref);
                }
                model_static.push(Some((mid, r_hidden)));
            }
        }

        // Load dict_folder and project_alias.
        let project_aliases: HashMap<String, String> = {
            let mut stmt = conn.prepare_cached("SELECT alias, canonical FROM project_alias")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };

        let mut raw_projects = vec![String::new()]; // 0 = NULL
        let mut project_ref_map = HashMap::new();
        let mut project_ref_fast = Vec::new();
        {
            let mut stmt = conn.prepare_cached("SELECT id, text FROM dict_folder ORDER BY id")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let text: String = r.get(1)?;
                let idx = raw_projects.len() as u16;
                raw_projects.push(text);
                project_ref_map.insert(id, idx);
                if id > 0 && id <= 8192 {
                    let u = id as usize;
                    if project_ref_fast.len() <= u {
                        project_ref_fast.resize(u + 1, 0);
                    }
                    project_ref_fast[u] = idx;
                }
            }
        }

        let mut projects: Vec<String> = Vec::new();
        let mut project_index: HashMap<String, u16> = HashMap::new();
        let intern_proj = |name: &str, projects: &mut Vec<String>, idx: &mut HashMap<String, u16>| -> u16 {
            if let Some(&id) = idx.get(name) {
                id
            } else {
                let id = projects.len() as u16;
                projects.push(name.to_string());
                idx.insert(name.to_string(), id);
                id
            }
        };
        let unknown_proj_id = intern_proj("unknown", &mut projects, &mut project_index);

        let mut project_canonical_map: Vec<u16> = Vec::with_capacity(raw_projects.len());
        let mut raw_project_is_named: Vec<bool> = Vec::with_capacity(raw_projects.len());
        for (i, raw) in raw_projects.iter().enumerate() {
            if i == 0 {
                project_canonical_map.push(unknown_proj_id);
                raw_project_is_named.push(false);
            } else {
                let canon = project_aliases.get(raw.as_str()).map(String::as_str).unwrap_or(raw.as_str());
                let pid = intern_proj(canon, &mut projects, &mut project_index);
                project_canonical_map.push(pid);
                raw_project_is_named.push(!raw.is_empty() && raw != "unknown" && pid != unknown_proj_id);
            }
        }

        let mut cache = RollupCache {
            sources,
            raw_models,
            models,
            model_families,
            raw_projects,
            projects,
            raw_project_is_named,
            unknown_project: Some(unknown_proj_id),
            pre_1970: Vec::new(),
            rows: Vec::new(),
            source_ref_map,
            model_ref_fast,
            model_ref_map,
            project_ref_fast,
            project_ref_map,
            model_static,
            alias_segments,
            alias_from_ts,
            raw_hidden,
            project_canonical_map,
            model_index,
            project_index,
            model_to_refs,
            sessions: OnceLock::new(),
            model_ref_to_raw_name,
        };

        // 2. Load pre-1970 events (almost always empty; single `idx_event_ts` range probe).
        let has_pre_1970: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM event WHERE ts < 0)")?
            .query_row([], |r| r.get(0))?;
        if has_pre_1970 {
            let mut stmt = conn.prepare_cached(
                "SELECT source_ref, model_ref, project_ref, session_ref, estimated, is_subagent,
                        ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        COALESCE(reasoning_tokens, 0), cost_usd
                 FROM event WHERE ts < 0 ORDER BY ts",
            )?;
            let mut q = stmt.query([])?;
            while let Some(r) = q.next()? {
                if let Some(row) = cache.row_from_event(r)? {
                    cache.pre_1970.push(row);
                }
            }
        }

        // 3. Scan `usage_rollup` in primary-key (`hour`) order: pure numeric columns,
        //    zero joins, zero string allocations.
        #[allow(clippy::type_complexity)]
        let mut straddlers: Vec<(i64, i64, i64, i64, i64, i64, i64, i64)> = Vec::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT hour, source_ref, model_ref, project_ref, session_ref, estimated,
                        is_subagent, priced, n, input_tokens, output_tokens, cache_read_tokens,
                        cache_write_tokens, reasoning_tokens, cost_sum, min_ts, max_ts
                 FROM usage_rollup",
            )?;
            let mut q = stmt.query([])?;
            while let Some(r) = q.next()? {
                let hour: i64 = r.get(0)?;
                let source_ref: i64 = r.get(1)?;
                let model_ref: i64 = r.get(2)?;
                let project_ref: i64 = r.get(3)?;
                let session_ref: i64 = r.get(4)?;
                let estimated: i64 = r.get(5)?;
                let is_subagent: i64 = r.get(6)?;
                let priced: i64 = r.get(7)?;
                let n: i64 = r.get(8)?;
                let input: i64 = r.get(9)?;
                let output: i64 = r.get(10)?;
                let cache_read: i64 = r.get(11)?;
                let cache_write: i64 = r.get(12)?;
                let reasoning: i64 = r.get(13)?;
                let cost_sum: f64 = r.get(14)?;
                let min_ts: i64 = r.get(15)?;
                let max_ts: i64 = r.get(16)?;

                let Some(&source) = cache.source_ref_map.get(&source_ref) else {
                    continue;
                };
                let raw_model = if model_ref == 0 {
                    0
                } else {
                    match cache.model_ref_map.get(&model_ref) {
                        Some(&idx) => idx,
                        None => continue,
                    }
                };
                let raw_project = if project_ref == 0 {
                    0
                } else {
                    match cache.project_ref_map.get(&project_ref) {
                        Some(&idx) => idx,
                        None => continue,
                    }
                };

                // Check if this bucket straddles an alias cutover.
                if let Some(cuts) = cutovers_of.get(&raw_model) {
                    if cuts.iter().any(|&c| c > min_ts && c <= max_ts) {
                        straddlers.push((
                            hour,
                            source_ref,
                            model_ref,
                            project_ref,
                            session_ref,
                            estimated,
                            is_subagent,
                            priced,
                        ));
                        continue;
                    }
                }

                let (model, hidden) = cache.resolve_model(raw_model, min_ts);
                let project = cache.project_canonical_map[raw_project as usize];
                let mut flags = 0u8;
                if estimated != 0 {
                    flags |= FLAG_ESTIMATED;
                }
                if is_subagent != 0 {
                    flags |= FLAG_SUBAGENT;
                }
                if priced != 0 {
                    flags |= FLAG_PRICED;
                }
                if hidden {
                    flags |= FLAG_HIDDEN;
                }
                cache.rows.push(RollupRow {
                    hour,
                    min_ts,
                    max_ts,
                    input,
                    output,
                    cache_read,
                    cache_write,
                    reasoning,
                    cost: if priced != 0 { cost_sum } else { 0.0 },
                    day: ts_to_day(min_ts),
                    n: n as u32,
                    session_ref: session_ref as u32,
                    source,
                    raw_model,
                    model,
                    raw_project,
                    project,
                    flags,
                });
            }
        }

        // 4. Expand any straddling buckets from `event` (almost always none).
        if !straddlers.is_empty() {
            let mut stmt = conn.prepare_cached(
                "SELECT source_ref, model_ref, project_ref, session_ref, estimated, is_subagent,
                        ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        COALESCE(reasoning_tokens, 0), cost_usd
                 FROM event
                 WHERE model_ref = ?1 AND ts >= ?2 AND ts < ?3
                   AND source_ref = ?4 AND project_ref = ?5 AND session_ref = ?6
                   AND estimated = ?7 AND is_subagent = ?8 AND (cost_usd IS NOT NULL) = ?9",
            )?;
            for (hour, source_ref, model_ref, project_ref, session_ref, estimated, is_subagent, priced) in straddlers {
                let lo = hour * 3_600_000;
                let hi = (hour + 1) * 3_600_000;
                let mut q = stmt.query(rusqlite::params![
                    model_ref,
                    lo,
                    hi,
                    source_ref,
                    project_ref,
                    session_ref,
                    estimated,
                    is_subagent,
                    priced,
                ])?;
                while let Some(r) = q.next()? {
                    if let Some(row) = cache.row_from_event(r)? {
                        cache.rows.push(row);
                    }
                }
            }
            cache.rows.sort_by_key(|r| r.hour);
        }

        Ok(cache)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::Timestamp;

    #[test]
    fn format_day_matches_jiff_across_decades() {
        // Every day from 1969-01-01 to 2040-12-31.
        for day in -365..=25_932 {
            let got = format_day(day);
            let want = Timestamp::from_second(day as i64 * 86_400)
                .unwrap()
                .strftime("%Y-%m-%d")
                .to_string();
            assert_eq!(got, want, "day {day}");
            assert_eq!(parse_day(&got), Some(day), "roundtrip {got}");
        }
        assert_eq!(parse_day("2024-02-29"), Some(19_782));
        assert_eq!(parse_day("2023-02-29"), None);
        assert_eq!(parse_day("not-a-date"), None);
    }

    #[test]
    fn ts_to_day_matches_sqlite_negative_truncation() {
        assert_eq!(ts_to_day(-5), 0);
        assert_eq!(format_day(ts_to_day(-5)), "1970-01-01");
        assert_eq!(ts_to_day(-1000), -1);
        assert_eq!(format_day(ts_to_day(-1000)), "1969-12-31");
        assert_eq!(ts_to_day(0), 0);
        assert_eq!(ts_to_day(86_400_000 - 1), 0);
        assert_eq!(ts_to_day(86_400_000), 1);
    }

    #[test]
    fn file_backed_cache_invalidates_on_external_and_reader_writes() {
        let dir = crate::collectors::test_home("rollup-cache-invalidation");
        let path = dir.join("store.db");
        let store = Store::open(&path).unwrap();
        let now = crate::aggregate::now_ms();
        let ev = |id: &str, model: &str, tok: i64| crate::models::UsageEvent {
            source: crate::models::Source::ClaudeCode,
            source_event_id: id.into(),
            ts: now - 1000,
            session_id: Some("s1".into()),
            project: Some("/tmp/p1".into()),
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: tok,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        };
        store.insert_events(&[ev("1", "alpha", 100)]).unwrap();
        let c1 = RollupCache::get(&store).unwrap();
        let c2 = RollupCache::get(&store).unwrap();
        assert!(Arc::ptr_eq(&c1, &c2), "cache hit when unchanged");
        assert_eq!(crate::aggregate::overview(&store).unwrap().total_tokens, 100);

        // External connection write (different process/handle).
        let ext = Connection::open(&path).unwrap();
        ext.execute(
            "INSERT INTO usage_event (source, source_event_id, ts, model, input_tokens)
             VALUES ('claude_code', 'ext-1', ?1, 'beta', 250)",
            [now],
        )
        .unwrap();
        drop(ext);
        let c3 = RollupCache::get(&store).unwrap();
        assert!(!Arc::ptr_eq(&c2, &c3), "external commit invalidates cache");
        assert_eq!(crate::aggregate::overview(&store).unwrap().total_tokens, 350);

        // Direct write through a pooled read connection.
        store
            .read_conn()
            .execute(
                "INSERT INTO usage_event (source, source_event_id, ts, model, input_tokens)
                 VALUES ('claude_code', 'reader-1', ?1, 'gamma', 50)",
                [now],
            )
            .unwrap();
        assert_eq!(crate::aggregate::overview(&store).unwrap().total_tokens, 400);

        // Cache hits again once quiet.
        let c4 = RollupCache::get(&store).unwrap();
        let c5 = RollupCache::get(&store).unwrap();
        assert!(Arc::ptr_eq(&c4, &c5));

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
