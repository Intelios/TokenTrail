use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use crate::models::{
    ModelAlias, ProjectAlias, ProjectAutoLink, ProjectColor, ProjectIgnore, ProjectPathRow,
    ProjectStack, Source, UsageEvent,
};
use crate::migrate;
use crate::names::{ModelNames, NameChange};
use crate::pages::project_folders::{ignore_rule, FolderChange, Why};
use crate::prices;
use crate::pricing::{Prices, Pricing, Quote};
use crate::project_id::{self, Repo};
use crate::schema::{self, Dict, Interner};

/// How long a connection waits for a locked database before giving up. With
/// readers and writer on separate WAL connections the remaining contention is
/// a checkpoint racing a query, which passes quickly.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Read connections kept alive between queries; beyond this they are opened
/// per call and dropped when their guard goes out of scope. Two: the UI runs
/// one query at a time per page, and every idle connection holds a page cache.
const MAX_POOLED_READERS: usize = 2;

/// Page cache per connection, in KiB (SQLite's negative `cache_size`). The
/// rollup keeps queries small, so a large cache buys little and costs RAM.
const CACHE_KIB: i64 = 2048;

/// The WAL file is truncated back to this many bytes whenever a checkpoint
/// resets it, so one big write (an import, a reprice) cannot leave a WAL the
/// size of the database behind for good.
const JOURNAL_SIZE_LIMIT: i64 = 8 * 1024 * 1024;

/// Per-connection settings every store connection shares.
fn tune(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "cache_size", -CACHE_KIB)?;
    conn.pragma_update(None, "mmap_size", 0)?;
    // Keep SQLite's per-statement subjournals and transient temp B-trees in RAM
    // instead of calling pwrite() to disk on every upsert/trigger row.
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(())
}

/// WackChatter delivery provenance: transcript rank 1, retained ledger rank 2.
#[derive(Clone, Default)]
pub struct WackContext {
    pub rank: i64,
    pub library_id: Option<String>,
    pub character_id: Option<String>,
    pub legacy_id: Option<String>,
}

/// One user-pinned model arrival in a family's manual handovers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHandover {
    pub model: String,
    /// `YYYY-MM-DD`, UTC.
    pub date: String,
}

/// A family's manual handovers and whether they replace the automatic ones.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoredHandovers {
    pub custom: bool,
    pub rows: Vec<StoredHandover>,
}

/// TokenTrail's own long-term store. Append-mostly: rows are keyed by
/// (source, source_event_id) so re-ingesting harness data is always safe,
/// and upserts let late-finalized token counts (e.g. ZCode) land correctly.
///
/// One writer connection plus a small pool of readers. The database is in
/// WAL mode, so a query never queues behind a sync's write batches — the
/// background sync can commit while UI reads run right past it.
pub struct Store {
    writer: Mutex<Connection>,
    path: PathBuf,
    readers: Mutex<Vec<PooledConn>>,
    /// Bumped whenever ingest actually changes stored data. A sync compares it
    /// before and after its pass, so a pass that only re-read what was already
    /// stored (collectors overlap their windows on purpose) doesn't make every
    /// page re-run its queries.
    generation: AtomicU64,
    /// `Connection::total_changes()` observed after the last write through this
    /// store's writer connection, used by `cache_key()` for O(1) cache validation.
    writer_changes: AtomicU64,
    /// Bumped whenever a pooled reader observes a commit from another connection
    /// (`PRAGMA data_version`) or a write performed directly through a `PooledRead`.
    ext_epoch: AtomicU64,
    /// `aggregate::daily_standings`: every visible model's tokens per day, which
    /// the Big-6, leaderboard, podium, champion badges and family lists all read.
    pub standings: Memo,
    /// `rollup::RollupCache`: compact in-memory projection of `usage_rollup`.
    pub(crate) rollup: Memo,
    /// What every name costs. Swapped whole when a newer price list comes in
    /// (`take_prices`).
    pricing: RwLock<Arc<Pricing>>,
}

/// Version key for store-level memos (`standings`, `rollup`).
pub type CacheKey = (u64, u64);

/// One cached value, recomputed when its key changes.
///
/// The lock is held while computing, so a page's parallel queries that all need
/// the value wait for one computation instead of each running it.
#[derive(Default)]
pub struct Memo(Mutex<Option<(CacheKey, Arc<dyn Any + Send + Sync>)>>);

impl Memo {
    pub fn get_or_compute<T, E>(
        &self,
        key: CacheKey,
        compute: impl FnOnce() -> Result<T, E>,
    ) -> Result<Arc<T>, E>
    where
        T: Any + Send + Sync,
    {
        let mut slot = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((cached_key, value)) = slot.as_ref() {
            if *cached_key == key {
                if let Ok(hit) = Arc::clone(value).downcast::<T>() {
                    return Ok(hit);
                }
            }
        }
        let value = Arc::new(compute()?);
        *slot = Some((key, Arc::clone(&value) as Arc<dyn Any + Send + Sync>));
        Ok(value)
    }
}

/// Open end of a `model_alias` segment. A sentinel rather than NULL so the
/// join stays a plain half-open range test.
pub const ALIAS_OPEN_END: i64 = i64::MAX;

/// Resolve `u.model` to its display name *at the time of the event*. A raw
/// name can map to different display names over time (a floating API name like
/// `deepseek-flash` that silently moves to each new release), so `model_alias`
/// rows are half-open `[from_ts, until_ts)` segments that never overlap for one
/// alias. Every query that displays model names joins exactly this (spelled
/// out inline in `aggregate.rs`; a test there holds every join to it), so the
/// non-overlap invariant is what keeps the join from duplicating rows.
#[cfg_attr(not(test), allow(dead_code))]
pub const MODEL_ALIAS_JOIN: &str =
    "LEFT JOIN model_alias a ON a.alias = u.model AND u.ts >= a.from_ts AND u.ts < a.until_ts";

/// Every table but the events: settings, aliases, projects, WackChatter
/// provenance and read cursors. The event layout lives in `schema.rs`.
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS wackchatter_library (
    path TEXT PRIMARY KEY, library_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS wackchatter_provenance (
    event_id TEXT PRIMARY KEY, rank INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wackchatter_membership (
    event_id TEXT NOT NULL, library_id TEXT NOT NULL, session_id TEXT NOT NULL DEFAULT '',
    character_id TEXT NOT NULL DEFAULT '', rank INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY(event_id, library_id, session_id, character_id)
);
CREATE TABLE IF NOT EXISTS ingest_state (
    source TEXT NOT NULL,
    path TEXT NOT NULL,
    offset INTEGER NOT NULL DEFAULT 0,
    watermark INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(source, path)
);
CREATE TABLE IF NOT EXISTS model_alias (
    alias TEXT NOT NULL,
    canonical TEXT NOT NULL,
    from_ts INTEGER NOT NULL DEFAULT 0,
    until_ts INTEGER NOT NULL DEFAULT 9223372036854775807,
    PRIMARY KEY(alias, from_ts)
);
-- models.dev's prices as last fetched ('list', with the prices they replaced, which
-- nothing else remembers) and the version tag that came with them ('tag').
CREATE TABLE IF NOT EXISTS price_list (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS hidden_model (
    name TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS suggestion_refused (
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    target TEXT NOT NULL DEFAULT '',
    PRIMARY KEY(kind, name, target)
);
CREATE TABLE IF NOT EXISTS project_color (
    project TEXT PRIMARY KEY,
    color TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_alias (
    alias TEXT PRIMARY KEY,
    canonical TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_stack (
    project TEXT NOT NULL,
    tag TEXT NOT NULL,
    ord INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(project, tag)
);
CREATE TABLE IF NOT EXISTS project_identity (
    kind TEXT NOT NULL,
    value TEXT NOT NULL,
    canonical TEXT NOT NULL,
    seen_ts INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(kind, value)
);
CREATE TABLE IF NOT EXISTS project_ignore (
    prefix TEXT PRIMARY KEY,
    builtin INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS project_auto_link (
    id INTEGER PRIMARY KEY,
    ts INTEGER NOT NULL,
    folder TEXT NOT NULL,
    from_canonical TEXT,
    to_canonical TEXT NOT NULL,
    reason TEXT NOT NULL,
    snapshot TEXT NOT NULL,
    undone INTEGER NOT NULL DEFAULT 0
);
-- A user's manual handover dates for a family, one per model. A row in
-- family_handover_custom means the family uses its manual list (even an
-- empty one); without one the automatic leadership handovers apply.
CREATE TABLE IF NOT EXISTS family_handover (
    family TEXT NOT NULL,
    model TEXT NOT NULL,
    date TEXT NOT NULL,
    PRIMARY KEY(family, model)
);
CREATE TABLE IF NOT EXISTS family_handover_custom (
    family TEXT PRIMARY KEY
);
"#;

/// Layout version of `usage_rollup` and its triggers, carried in the trigger
/// names. Bump it whenever either changes: `ensure_rollup` finds no triggers of
/// the current version and rebuilds the table from `event`.
const ROLLUP_VERSION: u32 = 3;

/// `usage_rollup`'s key: an event's UTC hour and everything a query may group
/// or filter it by, as dictionary ids (0 for none, so the key never holds a
/// NULL, which would never conflict). Whether it is priced is part of it, so a
/// bucket's cost is either every event's or none (as `SUM` over the events
/// would give), and "priced tokens" and "priced calls" stay exact.
const ROLLUP_KEY: &str = "hour, source_ref, model_ref, project_ref, session_ref, estimated, is_subagent, priced";

/// Where `row` (`new`, `old` or a table alias over `event`) sits: its exact
/// time and its bucket's other key parts. Unchanged place, changed sums is a
/// recount; anything else moves the row between buckets.
fn rollup_place(row: &str) -> String {
    format!(
        "({row}.ts, {row}.source_ref, {row}.model_ref, {row}.project_ref, {row}.session_ref, {row}.estimated, \
         {row}.is_subagent, {row}.cost_usd IS NOT NULL)"
    )
}

/// What `row` adds to its bucket.
fn rollup_sums(row: &str) -> String {
    format!(
        "({row}.input_tokens, {row}.output_tokens, {row}.cache_read_tokens, {row}.cache_write_tokens, \
         {row}.reasoning_tokens, {row}.cost_usd)"
    )
}

/// `row`'s bucket, as a test on `usage_rollup`'s key columns.
fn rollup_is(row: &str) -> String {
    format!(
        "hour = {row}.ts / 3600000 AND source_ref = {row}.source_ref AND model_ref = {row}.model_ref \
         AND project_ref = {row}.project_ref AND session_ref = {row}.session_ref \
         AND estimated = {row}.estimated AND is_subagent = {row}.is_subagent \
         AND priced = ({row}.cost_usd IS NOT NULL)"
    )
}

/// Every event summed into its bucket: what `usage_rollup` holds, laid out
/// afresh. Rows before 1970 stay out: `ts / 3600000` truncates toward zero, so
/// they would share hour 0 with rows after it, and `aggregate::usage_rows`
/// reads them from the events instead.
///
/// A bucket also stores its four names. They are the dictionaries' text for its
/// ids, which never changes, and having them in the row halves the cost of
/// reading the rollup (no join per bucket on every page query).
pub(crate) const ROLLUP_FRESH: &str = "SELECT g.hour, g.source_ref, g.model_ref, g.project_ref, g.session_ref,
        g.estimated, g.is_subagent, g.priced, ds.text, dm.text, df.text, dss.text,
        g.n, g.input_tokens, g.output_tokens, g.cache_read_tokens, g.cache_write_tokens, g.reasoning_tokens,
        g.cost_sum, g.min_ts, g.max_ts
    FROM (SELECT e.ts / 3600000 AS hour, e.source_ref, e.model_ref, e.project_ref, e.session_ref, e.estimated,
                 e.is_subagent, e.cost_usd IS NOT NULL AS priced, COUNT(*) AS n,
                 SUM(e.input_tokens) AS input_tokens, SUM(e.output_tokens) AS output_tokens,
                 SUM(e.cache_read_tokens) AS cache_read_tokens, SUM(e.cache_write_tokens) AS cache_write_tokens,
                 SUM(COALESCE(e.reasoning_tokens, 0)) AS reasoning_tokens, TOTAL(e.cost_usd) AS cost_sum,
                 MIN(e.ts) AS min_ts, MAX(e.ts) AS max_ts
          FROM event e WHERE e.ts >= 0
          GROUP BY 1, 2, 3, 4, 5, 6, 7, 8) g
    LEFT JOIN dict_source ds ON ds.id = g.source_ref
    LEFT JOIN dict_model dm ON dm.id = g.model_ref
    LEFT JOIN dict_folder df ON df.id = g.project_ref
    LEFT JOIN dict_session dss ON dss.id = g.session_ref";

/// Trigger body that counts `row` into its bucket (never a row before 1970;
/// see `ROLLUP_FRESH`).
fn rollup_add(row: &str) -> String {
    format!(
        "INSERT INTO usage_rollup ({ROLLUP_KEY}, source, model, project, session_id, n, input_tokens,
                                   output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
                                   cost_sum, min_ts, max_ts)
         SELECT {row}.ts / 3600000, {row}.source_ref, {row}.model_ref, {row}.project_ref, {row}.session_ref,
                {row}.estimated, {row}.is_subagent, {row}.cost_usd IS NOT NULL,
                (SELECT text FROM dict_source WHERE id = {row}.source_ref),
                (SELECT text FROM dict_model WHERE id = {row}.model_ref),
                (SELECT text FROM dict_folder WHERE id = {row}.project_ref),
                (SELECT text FROM dict_session WHERE id = {row}.session_ref), 1, {row}.input_tokens,
                {row}.output_tokens, {row}.cache_read_tokens, {row}.cache_write_tokens,
                COALESCE({row}.reasoning_tokens, 0), COALESCE({row}.cost_usd, 0.0), {row}.ts, {row}.ts
         WHERE {row}.ts >= 0
         ON CONFLICT({ROLLUP_KEY}) DO UPDATE SET
             n = n + 1,
             input_tokens = input_tokens + excluded.input_tokens,
             output_tokens = output_tokens + excluded.output_tokens,
             cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
             cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
             reasoning_tokens = reasoning_tokens + excluded.reasoning_tokens,
             cost_sum = cost_sum + excluded.cost_sum,
             min_ts = MIN(min_ts, excluded.min_ts),
             max_ts = MAX(max_ts, excluded.max_ts);"
    )
}

/// Trigger body that takes `row` back out of its bucket: the sums step down,
/// an emptied bucket goes, and if `row` was the bucket's first or last event
/// its time span is read again from the events still in it (one short walk of
/// `idx_event_session`). The fallbacks to the stored span only matter if the
/// table had drifted; a trigger must never fail an ingest over it.
fn rollup_remove(row: &str) -> String {
    let is = rollup_is(row);
    format!(
        "UPDATE usage_rollup SET
             n = n - 1,
             input_tokens = input_tokens - {row}.input_tokens,
             output_tokens = output_tokens - {row}.output_tokens,
             cache_read_tokens = cache_read_tokens - {row}.cache_read_tokens,
             cache_write_tokens = cache_write_tokens - {row}.cache_write_tokens,
             reasoning_tokens = reasoning_tokens - COALESCE({row}.reasoning_tokens, 0),
             cost_sum = cost_sum - COALESCE({row}.cost_usd, 0.0)
         WHERE {is} AND {row}.ts >= 0;
         DELETE FROM usage_rollup WHERE {is} AND {row}.ts >= 0 AND n <= 0;
         UPDATE usage_rollup SET (min_ts, max_ts) = (
             SELECT COALESCE(MIN(e.ts), usage_rollup.min_ts), COALESCE(MAX(e.ts), usage_rollup.max_ts)
             FROM event e
             WHERE e.source_ref = {row}.source_ref AND e.session_ref = {row}.session_ref
               AND e.ts >= {row}.ts / 3600000 * 3600000 AND e.ts < ({row}.ts / 3600000 + 1) * 3600000
               AND e.model_ref = {row}.model_ref AND e.project_ref = {row}.project_ref
               AND e.estimated = {row}.estimated AND e.is_subagent = {row}.is_subagent
               AND (e.cost_usd IS NOT NULL) = ({row}.cost_usd IS NOT NULL))
         WHERE {is} AND {row}.ts >= 0 AND (min_ts = {row}.ts OR max_ts = {row}.ts);"
    )
}

/// The triggers that keep `usage_rollup` equal to `event` summed by hour
/// bucket, through every write path — ingest upserts, WackChatter's repairs,
/// the startup cost repair, writes through the `usage_event` view and anything
/// added later — without the write path knowing about it.
fn rollup_triggers() -> String {
    let v = ROLLUP_VERSION;
    let (old_place, new_place) = (rollup_place("old"), rollup_place("new"));
    let (old_sums, new_sums) = (rollup_sums("old"), rollup_sums("new"));
    format!(
        "CREATE TRIGGER usage_rollup_v{v}_insert AFTER INSERT ON event
         BEGIN {add_new} END;
         CREATE TRIGGER usage_rollup_v{v}_delete AFTER DELETE ON event
         BEGIN {remove_old} END;
         -- Same row in the same place, new counts: a late-finalized reply or a
         -- reprice. The common update, so it is one step on the bucket's key.
         CREATE TRIGGER usage_rollup_v{v}_recount AFTER UPDATE ON event
         WHEN new.ts >= 0 AND {old_place} IS {new_place} AND {old_sums} IS NOT {new_sums}
         BEGIN
             UPDATE usage_rollup SET
                 input_tokens = input_tokens + new.input_tokens - old.input_tokens,
                 output_tokens = output_tokens + new.output_tokens - old.output_tokens,
                 cache_read_tokens = cache_read_tokens + new.cache_read_tokens - old.cache_read_tokens,
                 cache_write_tokens = cache_write_tokens + new.cache_write_tokens - old.cache_write_tokens,
                 reasoning_tokens = reasoning_tokens + COALESCE(new.reasoning_tokens, 0)
                                    - COALESCE(old.reasoning_tokens, 0),
                 cost_sum = cost_sum + COALESCE(new.cost_usd, 0.0) - COALESCE(old.cost_usd, 0.0)
             WHERE {new_is};
         END;
         -- Anything that moves the row (its time, model, project, session, whether
         -- it is priced…): out of the old bucket, into the new one.
         CREATE TRIGGER usage_rollup_v{v}_move AFTER UPDATE ON event
         WHEN {old_place} IS NOT {new_place}
         BEGIN {remove_old} {add_new} END;",
        add_new = rollup_add("new"),
        remove_old = rollup_remove("old"),
        new_is = rollup_is("new"),
    )
}

/// Every event whose stored cost is not what `pricing` makes it, with what it
/// should be. A price change moves one model's calls, not the history, so this
/// reads everything and leaves nearly all of it alone.
fn misprice_rows(conn: &Connection, pricing: &Pricing) -> rusqlite::Result<Vec<(i64, Option<f64>)>> {
    let models: std::collections::HashMap<i64, String> = conn
        .prepare("SELECT id, text FROM dict_model WHERE text <> ''")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut stmt = conn.prepare(
        "SELECT id, model_ref, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                cache_write_1h_tokens, cost_usd, estimated FROM event",
    )?;
    let mut rows = stmt.query([])?;
    let mut wrong = Vec::new();
    while let Some(r) = rows.next()? {
        let (ts, stored): (i64, Option<f64>) = (r.get(2)?, r.get(8)?);
        let cost = if r.get(9)? {
            None
        } else {
            let name = priced_name(conn, pricing, models.get(&r.get(1)?).map(String::as_str), ts)?;
            pricing.cost_for(name.as_deref(), ts, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)
        };
        if cost != stored {
            wrong.push((r.get(0)?, cost));
        }
    }
    Ok(wrong)
}

/// Correct the cost of every event that has the wrong one. Runs inside the
/// caller's transaction; a big correction lays the rollup out again at the end
/// instead of firing a trigger a row. Returns how many moved.
fn reprice_rows(conn: &Connection, pricing: &Pricing) -> rusqlite::Result<usize> {
    let wrong = misprice_rows(conn, pricing)?;
    let bulk = wrong.len() > BULK_ROWS;
    if bulk {
        drop_rollup_triggers(conn)?;
    }
    let mut update = conn.prepare_cached("UPDATE event SET cost_usd = ?2 WHERE id = ?1")?;
    for (id, cost) in &wrong {
        update.execute(params![id, cost])?;
    }
    if bulk {
        rebuild_rollup(conn)?;
    }
    Ok(wrong.len())
}


/// Version of the token-accounting invariant the stored rows satisfy. 0 rows
/// (anything written before v1) carry provider-shaped counts: Codex and ZCode
/// stored the total input side as `input_tokens` with the cache buckets inside
/// it, Gemini kept cached input inside input and thinking out of output, and
/// OpenCode/Antigravity stored output without its output-billable reasoning.
pub(crate) const ACCOUNTING_VERSION: i64 = 1;

/// Bring pre-fix rows to the v1 invariant (non-cached input; output includes
/// reasoning) in one transaction: the arithmetic is not idempotent, but the
/// transaction is — an interrupted migration rolls back whole and reruns, and
/// the version watermark only exists once every step has landed. Repricing and
/// the rollup rebuild ride the same transaction, so readers never see
/// normalized tokens at stale prices.
///
/// No loose `.bak` copy (TT1 left a full-size one beside the database): the
/// transaction is what protects the data, and a database imported from
/// TokenTrail 1 still has TT1's own file, never modified, behind it.
fn run_accounting_migration(conn: &Connection, pricing: &Pricing) -> rusqlite::Result<()> {
    let version: i64 = conn
        .query_row(
            "SELECT watermark FROM ingest_state WHERE source='accounting_version' AND path=''",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if version >= ACCOUNTING_VERSION {
        return Ok(());
    }

    let tx = conn.unchecked_transaction()?;
    // Triggers off first: the rebuild at the end makes their per-row work waste.
    drop_rollup_triggers(&tx)?;
    let sources = |names: &str| format!("source_ref IN (SELECT id FROM dict_source WHERE text IN ({names}))");
    // Inclusive-input sources: cached input was billed at the full input rate.
    // Codex cache writes bill at (or below) the input rate, so they leave input
    // with the reads; clamped at zero for hand-written or corrupt rows.
    tx.execute(
        &format!(
            "UPDATE event SET input_tokens = MAX(0, input_tokens - cache_read_tokens - cache_write_tokens)
             WHERE {}",
            sources("'codex','zcode'")
        ),
        [],
    )?;
    tx.execute(
        &format!(
            "UPDATE event SET input_tokens = MAX(0, input_tokens - cache_read_tokens) WHERE {}",
            sources("'gemini'")
        ),
        [],
    )?;
    // Output excluding its output-billable reasoning: fold it back. The
    // reasoning column stays informational, so this is exact, and token totals
    // for these sources do not move.
    tx.execute(
        &format!(
            "UPDATE event SET output_tokens = output_tokens + COALESCE(reasoning_tokens, 0) WHERE {}",
            sources("'opencode','antigravity','gemini'")
        ),
        [],
    )?;
    reprice_rows(&tx, pricing)?;
    rebuild_rollup(&tx)?;
    // Re-read what only the sources still know: Claude's 5m/1h write split
    // (never stored before) and Gemini's subagent files (never globbed before).
    // The other collectors' rows are already repaired in place; the re-reads
    // upsert identical normalized rows and change nothing. Event identity is
    // built from raw provider values everywhere, so this never duplicates.
    tx.execute(
        "DELETE FROM ingest_state WHERE source IN ('claude_code','gemini') OR source LIKE 'opencode:%'",
        [],
    )?;
    tx.execute(
        "INSERT INTO ingest_state(source,path,watermark,updated_at) VALUES('accounting_version','',?1,strftime('%s','now'))
         ON CONFLICT(source,path) DO UPDATE SET watermark=excluded.watermark",
        [ACCOUNTING_VERSION],
    )?;
    tx.commit()
}

/// Drop every rollup trigger of any version, on whichever table it sits
/// (`usage_event` before storage v2, `event` after).
pub(crate) fn drop_rollup_triggers(conn: &Connection) -> rusqlite::Result<()> {
    let names: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'trigger' AND name LIKE 'usage\\_rollup\\_%' ESCAPE '\\'",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for name in names {
        conn.execute(&format!("DROP TRIGGER IF EXISTS \"{name}\""), [])?;
    }
    Ok(())
}

/// Lay `usage_rollup` out again from every event and install the triggers that
/// keep it current. Run inside the caller's transaction, so readers see the old
/// table or the new one, never a half-built one.
///
/// Keyed on its bucket (`ROLLUP_KEY`) with no rowid: the key leads with the
/// hour, so a window's buckets are one range of the table itself.
pub(crate) fn rebuild_rollup(conn: &Connection) -> rusqlite::Result<()> {
    drop_rollup_triggers(conn)?;
    conn.execute_batch(&format!(
        "DROP TABLE IF EXISTS usage_rollup;
         CREATE TABLE usage_rollup (
             hour INTEGER NOT NULL,
             source_ref INTEGER NOT NULL,
             model_ref INTEGER NOT NULL,
             project_ref INTEGER NOT NULL,
             session_ref INTEGER NOT NULL,
             estimated INTEGER NOT NULL,
             is_subagent INTEGER NOT NULL,
             priced INTEGER NOT NULL,
             source TEXT NOT NULL,
             model TEXT,
             project TEXT,
             session_id TEXT,
             n INTEGER NOT NULL,
             input_tokens INTEGER NOT NULL,
             output_tokens INTEGER NOT NULL,
             cache_read_tokens INTEGER NOT NULL,
             cache_write_tokens INTEGER NOT NULL,
             reasoning_tokens INTEGER NOT NULL,
             cost_sum REAL NOT NULL,
             min_ts INTEGER NOT NULL,
             max_ts INTEGER NOT NULL,
             PRIMARY KEY ({ROLLUP_KEY})
         ) WITHOUT ROWID;
         CREATE INDEX idx_rollup_model ON usage_rollup(model_ref, hour);
         CREATE INDEX idx_rollup_project ON usage_rollup(project_ref, hour);
         INSERT INTO usage_rollup {ROLLUP_FRESH};"
    ))?;
    conn.execute_batch(&rollup_triggers())
}

/// Make sure `usage_rollup` exists, is this build's layout and agrees with
/// `event`. The triggers keep it exact on their own; the count check is a
/// cheap tripwire (one walk of `idx_event_ts`) for a database that was ever
/// written without them.
fn ensure_rollup(conn: &Connection) -> rusqlite::Result<()> {
    let current = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'trigger' AND name = ?1")?
        .exists([format!("usage_rollup_v{ROLLUP_VERSION}_insert")])?;
    if current {
        let (rolled, events): (i64, i64) = conn.query_row(
            "SELECT (SELECT COALESCE(SUM(n), 0) FROM usage_rollup),
                    (SELECT COUNT(*) FROM event WHERE ts >= 0)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if rolled == events {
            return Ok(());
        }
    }
    let tx = conn.unchecked_transaction()?;
    rebuild_rollup(&tx)?;
    tx.commit()
}

/// Columns TokenTrail 1 added to `usage_event` over its releases. A database
/// from an older TT1 gets them before storage v2 copies the table.
fn add_legacy_columns(conn: &Connection) -> rusqlite::Result<()> {
    for (column, kind) in [
        ("purpose", "TEXT"),
        ("outcome", "TEXT"),
        ("workspace", "TEXT"),
        ("subagent_id", "TEXT"),
        ("provider_name", "TEXT"),
        ("mode", "TEXT"),
        ("estimated", "INTEGER NOT NULL DEFAULT 0"),
        ("cache_write_1h_tokens", "INTEGER"),
    ] {
        let exists = conn
            .prepare("SELECT name FROM pragma_table_info('usage_event') WHERE name=?1")?
            .exists([column])?;
        if !exists {
            conn.execute(&format!("ALTER TABLE usage_event ADD COLUMN {column} {kind}"), [])?;
        }
    }
    Ok(())
}

/// Per-pass write caches kept alongside `Batch` so dictionary lookups, pricing
/// quotes and already-folded project folders do not repeat across flushes.
#[derive(Default)]
struct UpsertCache {
    ids: Interner,
    quotes: HashMap<String, Option<Arc<Quote>>>,
    folded_projects: HashSet<String>,
}

type ModelAliasMap = HashMap<String, Vec<(i64, i64, String)>>;

fn load_model_aliases(tx: &Connection) -> rusqlite::Result<ModelAliasMap> {
    let mut map: ModelAliasMap = HashMap::new();
    let mut stmt = tx.prepare_cached(
        "SELECT alias, from_ts, until_ts, canonical FROM model_alias ORDER BY alias, from_ts",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (alias, from_ts, until_ts, canonical) = row?;
        map.entry(alias).or_default().push((from_ts, until_ts, canonical));
    }
    Ok(map)
}

/// Upsert `events` on `tx` (already inside a transaction), with WackChatter's
/// `contexts` alongside when there are any. Returns (events inserted or actually
/// changed — what a collector reports as processed — and everything else really
/// changed: WackChatter identity repairs and bookkeeping, and project folding,
/// which feeds `generation` but not the processed count).
fn upsert_rows(
    tx: &Connection,
    cache: &mut UpsertCache,
    pricing: &Pricing,
    events: &[UsageEvent],
    contexts: &[Option<WackContext>],
) -> rusqlite::Result<(usize, usize)> {
    let mut n = 0;
    let mut side = 0;
    let mut model_aliases: Option<ModelAliasMap> = None;
    {
        // The WHERE makes re-ingesting an identical row a no-op that reports zero
        // changes: collectors re-read overlapping windows on purpose (OpenCode's
        // five minutes, WackChatter's transcripts), and only a real change should
        // count as processed or make the pages refresh.
        let mut stmt = tx.prepare_cached(
            "INSERT INTO event (source_ref, source_event_id, ts, session_ref, project_ref, provider_ref,
                provider_name_ref, model_ref, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens,
                cache_write_tokens, cache_write_1h_tokens, duration_ms, ttft_ms, is_subagent, cost_usd, estimated,
                purpose_ref, outcome_ref, workspace_ref, subagent_ref, mode_ref)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)
             ON CONFLICT(source_ref, source_event_id) DO UPDATE SET
                ts=excluded.ts, session_ref=excluded.session_ref, project_ref=excluded.project_ref,
                provider_ref=excluded.provider_ref, provider_name_ref=excluded.provider_name_ref,
                model_ref=excluded.model_ref, input_tokens=excluded.input_tokens,
                output_tokens=excluded.output_tokens, reasoning_tokens=excluded.reasoning_tokens,
                cache_read_tokens=excluded.cache_read_tokens, cache_write_tokens=excluded.cache_write_tokens,
                cache_write_1h_tokens=excluded.cache_write_1h_tokens,
                duration_ms=excluded.duration_ms, ttft_ms=excluded.ttft_ms,
                is_subagent=excluded.is_subagent, cost_usd=excluded.cost_usd,
                estimated=excluded.estimated, purpose_ref=excluded.purpose_ref, outcome_ref=excluded.outcome_ref,
                workspace_ref=excluded.workspace_ref, subagent_ref=excluded.subagent_ref, mode_ref=excluded.mode_ref
             WHERE (ts, session_ref, project_ref, provider_ref, provider_name_ref, model_ref,
                    input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens,
                    cache_write_1h_tokens, duration_ms, ttft_ms, is_subagent, cost_usd, estimated, purpose_ref,
                    outcome_ref, workspace_ref, subagent_ref, mode_ref)
                IS NOT (excluded.ts, excluded.session_ref, excluded.project_ref, excluded.provider_ref,
                    excluded.provider_name_ref, excluded.model_ref, excluded.input_tokens, excluded.output_tokens,
                    excluded.reasoning_tokens, excluded.cache_read_tokens, excluded.cache_write_tokens,
                    excluded.cache_write_1h_tokens, excluded.duration_ms, excluded.ttft_ms, excluded.is_subagent,
                    excluded.cost_usd, excluded.estimated, excluded.purpose_ref, excluded.outcome_ref,
                    excluded.workspace_ref, excluded.subagent_ref, excluded.mode_ref)",
        )?;
        // One string, one id: an identical re-read stores identical refs, so the
        // WHERE above still turns it into a no-op.
        for (index, incoming) in events.iter().enumerate() {
            let mut merged_owned: Option<UsageEvent> = None;
            if let Some(ctx) = contexts.get(index).and_then(Option::as_ref) {
                let wc = cache.ids.id(tx, Dict::Source, Some(Source::WackChatter.as_str()))?;
                // Repair pre-library fallback identities in place, never duplicate them.
                if let Some(old) = &ctx.legacy_id {
                    side += tx
                        .prepare_cached("UPDATE OR IGNORE event SET source_event_id=?1 WHERE source_ref=?3 AND source_event_id=?2")?
                        .execute(params![incoming.source_event_id, old, wc])?;
                    side += tx
                        .prepare_cached("DELETE FROM event WHERE source_ref=?3 AND source_event_id=?1 AND EXISTS(SELECT 1 FROM event WHERE source_ref=?3 AND source_event_id=?2)")?
                        .execute(params![old, incoming.source_event_id, wc])?;
                }
                // Direct lookup on event(source_ref, source_event_id) uses the unique index
                // instead of scanning the usage_event view by source string.
                let previous = tx
                    .prepare_cached(
                        "SELECT e.ts, js.text, jf.text, jp.text, jpn.text, jm.text,
                                e.input_tokens, e.output_tokens, e.reasoning_tokens,
                                e.cache_read_tokens, e.cache_write_tokens, e.cache_write_1h_tokens,
                                e.duration_ms, e.ttft_ms, e.is_subagent, e.estimated,
                                jpu.text, jo.text,
                                COALESCE((SELECT rank FROM wackchatter_provenance WHERE event_id=e.source_event_id),0)
                         FROM event e
                         LEFT JOIN dict_session js ON js.id = e.session_ref
                         LEFT JOIN dict_folder jf ON jf.id = e.project_ref
                         LEFT JOIN dict_label jp ON jp.id = e.provider_ref
                         LEFT JOIN dict_label jpn ON jpn.id = e.provider_name_ref
                         LEFT JOIN dict_model jm ON jm.id = e.model_ref
                         LEFT JOIN dict_label jpu ON jpu.id = e.purpose_ref
                         LEFT JOIN dict_label jo ON jo.id = e.outcome_ref
                         WHERE e.source_ref = ?1 AND e.source_event_id = ?2",
                    )?
                    .query_row(params![wc, &incoming.source_event_id], |r| {
                        Ok((
                            UsageEvent {
                                source: Source::WackChatter,
                                source_event_id: incoming.source_event_id.clone(),
                                ts: r.get(0)?,
                                session_id: r.get(1)?,
                                project: r.get(2)?,
                                provider: r.get(3)?,
                                provider_name: r.get(4)?,
                                model: r.get(5)?,
                                input_tokens: r.get(6)?,
                                output_tokens: r.get(7)?,
                                reasoning_tokens: r.get(8)?,
                                cache_read_tokens: r.get(9)?,
                                cache_write_tokens: r.get(10)?,
                                cache_write_1h_tokens: r.get(11)?,
                                duration_ms: r.get(12)?,
                                ttft_ms: r.get(13)?,
                                is_subagent: r.get(14)?,
                                estimated: r.get(15)?,
                                purpose: r.get(16)?,
                                outcome: r.get(17)?,
                                workspace: None,
                                subagent_id: None,
                                mode: None,
                            },
                            r.get::<_, i64>(18)?,
                        ))
                    })
                    .optional()?;
                let mut rank = ctx.rank;
                if let Some((old, old_rank)) = previous {
                    let keep_old = (!old.estimated && incoming.estimated)
                        || (old.estimated == incoming.estimated && old_rank > ctx.rank);
                    let (mut winner, loser) = if keep_old {
                        rank = old_rank;
                        (old, incoming.clone())
                    } else {
                        (incoming.clone(), old)
                    };
                    winner.session_id = winner.session_id.or(loser.session_id);
                    winner.provider = winner.provider.or(loser.provider);
                    winner.provider_name = winner.provider_name.or(loser.provider_name);
                    winner.model = winner.model.or(loser.model);
                    winner.purpose = winner.purpose.or(loser.purpose);
                    winner.outcome = winner.outcome.or(loser.outcome);
                    winner.duration_ms = winner.duration_ms.or(loser.duration_ms);
                    winner.ttft_ms = winner.ttft_ms.or(loser.ttft_ms);
                    if winner.estimated == loser.estimated {
                        winner.reasoning_tokens =
                            winner.reasoning_tokens.or(loser.reasoning_tokens);
                    }
                    merged_owned = Some(winner);
                }
                side += tx
                    .prepare_cached("INSERT INTO wackchatter_provenance(event_id,rank) VALUES(?1,?2) ON CONFLICT(event_id) DO UPDATE SET rank=excluded.rank WHERE rank IS NOT excluded.rank")?
                    .execute(params![incoming.source_event_id, rank])?;
                if let Some(library) = &ctx.library_id {
                    side += tx
                        .prepare_cached("INSERT INTO wackchatter_membership(event_id,library_id,session_id,character_id,rank) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(event_id,library_id,session_id,character_id) DO UPDATE SET rank=MAX(rank,excluded.rank) WHERE excluded.rank > rank")?
                        .execute(params![
                            incoming.source_event_id,
                            library,
                            incoming.session_id.as_deref().unwrap_or(""),
                            ctx.character_id.as_deref().unwrap_or(""),
                            ctx.rank,
                        ])?;
                }
            }
            let e = merged_owned.as_ref().unwrap_or(incoming);
            // An estimated count is not a measured one: it never gets a price.
            let cost = if e.estimated {
                None
            } else if let Some(raw) = e.model.as_deref() {
                if !cache.quotes.contains_key(raw) {
                    cache.quotes.insert(raw.to_owned(), pricing.quote(raw));
                }
                if let Some(quote) = cache.quotes.get(raw).and_then(|o| o.as_deref()) {
                    Some(quote.cost_usd(e))
                } else {
                    let aliases = match &mut model_aliases {
                        Some(map) => map,
                        None => model_aliases.insert(load_model_aliases(tx)?),
                    };
                    let canonical = aliases.get(raw).and_then(|segs| {
                        segs.iter()
                            .find(|(from_ts, until_ts, _)| *from_ts <= e.ts && *until_ts > e.ts)
                            .map(|(_, _, c)| c.as_str())
                    });
                    if let Some(canon) = canonical {
                        if !cache.quotes.contains_key(canon) {
                            cache.quotes.insert(canon.to_owned(), pricing.quote(canon));
                        }
                        cache
                            .quotes
                            .get(canon)
                            .and_then(|o| o.as_deref())
                            .map(|q| q.cost_usd(e))
                    } else {
                        None
                    }
                }
            } else {
                None
            };
            let ids = &mut cache.ids;
            let mut id = |dict: Dict, text: Option<&str>| ids.id(tx, dict, text);
            let refs = [
                id(Dict::Source, Some(e.source.as_str()))?,
                id(Dict::Session, e.session_id.as_deref())?,
                id(Dict::Folder, e.project.as_deref())?,
                id(Dict::Label, e.provider.as_deref())?,
                id(Dict::Label, e.provider_name.as_deref())?,
                id(Dict::Model, e.model.as_deref())?,
                id(Dict::Label, e.purpose.as_deref())?,
                id(Dict::Label, e.outcome.as_deref())?,
                id(Dict::Folder, e.workspace.as_deref())?,
                id(Dict::Session, e.subagent_id.as_deref())?,
                id(Dict::Label, e.mode.as_deref())?,
            ];
            n += stmt.execute(params![
                refs[0],
                e.source_event_id,
                e.ts,
                refs[1],
                refs[2],
                refs[3],
                refs[4],
                refs[5],
                e.input_tokens,
                e.output_tokens,
                e.reasoning_tokens,
                e.cache_read_tokens,
                e.cache_write_tokens,
                e.cache_write_1h_tokens,
                e.duration_ms,
                e.ttft_ms,
                e.is_subagent as i64,
                cost,
                e.estimated as i64,
                refs[6],
                refs[7],
                refs[8],
                refs[9],
                refs[10],
            ])?;
        }
    }
    // Fold freshly seen folders into their project right away: a subdirectory
    // recorded mid-sync must never render as its own project.
    let mut projects: HashSet<&str> = HashSet::new();
    for e in events {
        if let Some(p) = e.project.as_deref() {
            if !p.is_empty() && !cache.folded_projects.contains(p) {
                projects.insert(p);
            }
        }
    }
    if !projects.is_empty() {
        let ignore_rules = load_ignore_rules(tx)?;
        let home = project_id::home_dir();
        for p in projects {
            side += fold_project_alias_with(tx, p, &ignore_rules, &home)?;
            cache.folded_projects.insert(p.to_owned());
        }
    }
    Ok((n, side))
}

/// How often `Store::snapshot_if_due` copies the database: weekly.
const SNAPSHOT_EVERY_SECS: i64 = 7 * 24 * 60 * 60;

/// Events upserted per write. Small enough that a pass's buffer stays a few MB,
/// large enough that a whole-history read commits a handful of times, not once
/// per file.
const FLUSH_ROWS: usize = 5_000;

/// A pass that pushes more than this many events is a whole-history read (a first
/// launch, a collector's one-time re-read). From then on it keeps one transaction,
/// writes with a larger page cache and lays the rollup out once at the end
/// instead of stepping a trigger per row.
const BULK_ROWS: usize = 20_000;

/// Page cache while a bulk pass writes, in KiB: the indexes of a big ingest stop
/// spilling mid-transaction. Back to `CACHE_KIB` (and the memory released) after.
const BULK_CACHE_KIB: i64 = 32 * 1024;

/// One collector pass on the write connection; see [`Store::ingest`]. Holds the
/// writer for the whole pass, so inside it read and move cursors through the
/// batch, never through the `Store` (whose writer is taken).
pub struct Batch<'s> {
    store: &'s Store,
    conn: WriterGuard<'s>,
    cache: UpsertCache,
    pricing: Arc<Pricing>,
    pending: Vec<UsageEvent>,
    /// WackChatter's provenance for each pending event (None for every other source).
    contexts: Vec<Option<WackContext>>,
    /// Events inserted or actually changed this pass.
    processed: usize,
    /// Changes committed (or, in bulk, written) since `generation` last moved.
    changed: usize,
    pushed: usize,
    bulk: bool,
    /// Whether `BEGIN IMMEDIATE` has been issued on `conn`. Started lazily on
    /// the first write so an idle sync pass never takes a write lock or commits.
    in_tx: bool,
}

impl<'s> Batch<'s> {
    fn begin(store: &'s Store) -> rusqlite::Result<Self> {
        let conn = store.writer();
        Ok(Self {
            store,
            conn,
            cache: UpsertCache::default(),
            pricing: store.pricing(),
            pending: Vec::new(),
            contexts: Vec::new(),
            processed: 0,
            changed: 0,
            pushed: 0,
            bulk: false,
            in_tx: false,
        })
    }

    fn ensure_tx(&mut self) -> rusqlite::Result<()> {
        if !self.in_tx {
            self.conn.execute_batch("BEGIN IMMEDIATE")?;
            self.in_tx = true;
        }
        Ok(())
    }

    pub fn push(&mut self, event: UsageEvent) {
        self.pending.push(event);
        self.contexts.push(None);
        self.pushed += 1;
    }

    /// Push a WackChatter event with its delivery provenance. Copies of one
    /// generation (the ledger's and the transcript's) are all upserted, in push
    /// order, so the provenance merge weighs each of them.
    pub fn push_with_context(&mut self, event: UsageEvent, context: WackContext) {
        self.pending.push(event);
        self.contexts.push(Some(context));
        self.pushed += 1;
    }

    /// Events pushed and not yet written.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Write and commit once `FLUSH_ROWS` events are waiting. Safe anywhere: a
    /// flush only ever stores events ahead of their cursor (a re-read upserts them
    /// again), never a cursor ahead of its events.
    pub fn flush_if_full(&mut self) -> rusqlite::Result<()> {
        if self.pending.len() >= FLUSH_ROWS {
            self.flush()?;
        }
        Ok(())
    }

    /// Write (and, outside a bulk pass, commit) everything pushed so far.
    pub fn flush(&mut self) -> rusqlite::Result<()> {
        self.ensure_tx()?;
        if !self.bulk && self.pushed > BULK_ROWS {
            self.bulk = true;
            self.conn.pragma_update(None, "cache_size", -BULK_CACHE_KIB)?;
            drop_rollup_triggers(&self.conn)?;
        }
        let (events, contexts) = dedupe_last(std::mem::take(&mut self.pending), std::mem::take(&mut self.contexts));
        let (n, side) = upsert_rows(&self.conn, &mut self.cache, &self.pricing, &events, &contexts)?;
        self.processed += n;
        self.changed += n + side;
        if !self.bulk {
            self.conn.execute_batch("COMMIT")?;
            self.in_tx = false;
            self.store.writer_changes.store(self.conn.total_changes(), Ordering::Release);
            self.bump();
        }
        Ok(())
    }

    fn bump(&mut self) {
        if self.changed > 0 {
            self.store.generation.fetch_add(1, Ordering::SeqCst);
            self.changed = 0;
        }
    }

    fn finish(mut self) -> rusqlite::Result<usize> {
        let written = self.flush_final();
        if written.is_err() {
            if self.in_tx {
                let _ = self.conn.execute_batch("ROLLBACK");
                self.in_tx = false;
            }
            self.restore_cache();
            return written.map(|()| 0);
        }
        self.restore_cache();
        Ok(self.processed)
    }

    fn flush_final(&mut self) -> rusqlite::Result<()> {
        let (events, contexts) = dedupe_last(std::mem::take(&mut self.pending), std::mem::take(&mut self.contexts));
        if !events.is_empty() {
            self.ensure_tx()?;
            let (n, side) = upsert_rows(&self.conn, &mut self.cache, &self.pricing, &events, &contexts)?;
            self.processed += n;
            self.changed += n + side;
        }
        if self.bulk {
            self.ensure_tx()?;
            rebuild_rollup(&self.conn)?;
        }
        if self.in_tx {
            self.conn.execute_batch("COMMIT")?;
            self.in_tx = false;
            self.store.writer_changes.store(self.conn.total_changes(), Ordering::Release);
            self.bump();
        }
        Ok(())
    }

    fn restore_cache(&mut self) {
        if self.bulk {
            self.bulk = false;
            let _ = self.conn.pragma_update(None, "cache_size", -CACHE_KIB);
            let _ = self.conn.execute_batch("PRAGMA shrink_memory");
        }
    }

    /// The stored offset for one file of `source`, as [`Store::get_offset`].
    pub fn offset(&self, source: &str, path: &str) -> Option<u64> {
        read_offset(&self.conn, source, path)
    }

    /// Every stored file offset for `source` in one range query.
    pub fn offsets(&self, source: &str) -> HashMap<String, u64> {
        let mut out = HashMap::new();
        let Ok(mut stmt) = self
            .conn
            .prepare_cached("SELECT path, offset FROM ingest_state WHERE source = ?1 AND path <> ''")
        else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([source], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        }) {
            for (path, off) in rows.flatten() {
                out.insert(path, off as u64);
            }
        }
        out
    }

    /// Move a file's offset; stored with the events pushed before it.
    pub fn set_offset(&mut self, source: &str, path: &str, offset: u64) -> rusqlite::Result<()> {
        self.ensure_tx()?;
        write_offset(&self.conn, source, path, offset)
    }

    pub fn watermark(&self, key: &str) -> i64 {
        read_watermark(&self.conn, key)
    }

    /// Every stored watermark whose key starts with `prefix`, in one indexed range scan.
    pub fn watermarks_prefix(&self, prefix: &str) -> HashMap<String, i64> {
        let mut out = HashMap::new();
        let bytes = prefix.as_bytes();
        if let Some(&last) = bytes.last() {
            if last < 0x7f {
                let mut end = bytes.to_vec();
                *end.last_mut().unwrap() = last + 1;
                if let Ok(end_str) = String::from_utf8(end) {
                    if let Ok(mut stmt) = self.conn.prepare_cached(
                        "SELECT source, watermark FROM ingest_state WHERE source >= ?1 AND source < ?2 AND path = ''",
                    ) {
                        if let Ok(rows) = stmt.query_map(params![prefix, end_str], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                        }) {
                            for (k, v) in rows.flatten() {
                                out.insert(k, v);
                            }
                        }
                        return out;
                    }
                }
            }
        }
        let pattern = format!("{prefix}%");
        if let Ok(mut stmt) = self.conn.prepare_cached(
            "SELECT source, watermark FROM ingest_state WHERE source LIKE ?1 AND path = ''",
        ) {
            if let Ok(rows) = stmt.query_map([pattern], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            }) {
                for (k, v) in rows.flatten() {
                    out.insert(k, v);
                }
            }
        }
        out
    }

    pub fn set_watermark(&mut self, key: &str, watermark: i64) -> rusqlite::Result<()> {
        self.ensure_tx()?;
        write_watermark(&self.conn, key, watermark)
    }

    /// Record a place this source reads from, as [`Store::remember_path`].
    /// Skips starting a write transaction when already recorded.
    pub fn remember_path(&mut self, source: &str, path: &str) -> rusqlite::Result<()> {
        let already = self
            .conn
            .prepare_cached("SELECT 1 FROM ingest_state WHERE source=?1 AND path=?2")?
            .exists(params![source, path])?;
        if already {
            return Ok(());
        }
        self.ensure_tx()?;
        remember_path(&self.conn, source, path)
    }

    /// Every place this source has read from, as [`Store::known_paths`].
    pub fn known_paths(&self, source: &str) -> Vec<String> {
        known_paths(&self.conn, source)
    }

    /// As [`Store::remember_wackchatter_library`]. Skips starting a write
    /// transaction when the mapping is already current.
    pub fn remember_wackchatter_library(&mut self, path: &str, id: &str) -> rusqlite::Result<()> {
        let current: Option<String> = self
            .conn
            .prepare_cached("SELECT library_id FROM wackchatter_library WHERE path=?1")?
            .query_row([path], |r| r.get(0))
            .optional()?;
        if current.as_deref() == Some(id) {
            return Ok(());
        }
        self.ensure_tx()?;
        remember_wackchatter_library(&self.conn, path, id)
    }

    /// Drop the cursors whose key matches the LIKE `pattern`, as
    /// [`Store::clear_watermarks`].
    pub fn clear_cursors(&mut self, pattern: &str) -> rusqlite::Result<()> {
        self.ensure_tx()?;
        self.conn.execute("DELETE FROM ingest_state WHERE source LIKE ?1", params![pattern]).map(|_| ())
    }

    /// The model of the newest stored event in a session, as
    /// [`Store::latest_session_model`], counting everything pushed this pass.
    pub fn latest_session_model(&mut self, source: &str, session_id: &str) -> Option<String> {
        if !self.pending.is_empty() {
            self.flush().ok()?;
        }
        latest_session_model(&self.conn, source, session_id)
    }

    /// Read-only view of this pass's connection.
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The write connection inside this pass's transaction, for a collector's
    /// own one-time repairs (a re-key). Written rows commit with the next flush.
    pub(crate) fn write_conn(&mut self) -> rusqlite::Result<&Connection> {
        self.ensure_tx()?;
        Ok(&self.conn)
    }
}

impl Drop for Batch<'_> {
    /// A pass that panicked leaves nothing half-written behind.
    fn drop(&mut self) {
        if self.in_tx {
            let _ = self.conn.execute_batch("ROLLBACK");
            self.in_tx = false;
        }
        self.restore_cache();
    }
}

/// Keep the last copy of each `(source, source_event_id)`, in push order. A
/// harness that writes one call on several lines (Claude Code writes one per
/// content block) is then one upsert, and the stored value is the one the last
/// line's upsert would have left.
///
/// Events pushed with a WackChatter context are never dropped: the ledger's and
/// the transcript's copies of a generation are weighed against each other by
/// the provenance merge, which has to see each of them, in order.
fn dedupe_last(
    events: Vec<UsageEvent>,
    contexts: Vec<Option<WackContext>>,
) -> (Vec<UsageEvent>, Vec<Option<WackContext>>) {
    let mut seen = std::collections::HashSet::new();
    let mut keep = vec![true; events.len()];
    for (i, (e, c)) in events.iter().zip(&contexts).enumerate().rev() {
        if c.is_none() {
            keep[i] = seen.insert((e.source.as_str(), e.source_event_id.as_str()));
        }
    }
    drop(seen);
    events
        .into_iter()
        .zip(contexts)
        .zip(keep)
        .filter_map(|(pair, k)| k.then_some(pair))
        .unzip()
}

fn remember_path(conn: &Connection, source: &str, path: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO ingest_state(source,path,updated_at) VALUES(?1,?2,strftime('%s','now'))",
        params![source, path],
    )
    .map(|_| ())
}

fn known_paths(conn: &Connection, source: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare("SELECT path FROM ingest_state WHERE source=?1 AND path<>'' ORDER BY path") else {
        return Vec::new();
    };
    stmt.query_map(params![source], |r| r.get(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Which library a folder holds. Written only when it changes, so an idle
/// sync writes nothing.
fn remember_wackchatter_library(conn: &Connection, path: &str, id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO wackchatter_library(path,library_id) VALUES(?1,?2)
         ON CONFLICT(path) DO UPDATE SET library_id=excluded.library_id WHERE library_id IS NOT excluded.library_id",
        params![path, id],
    )
    .map(|_| ())
}

// Cursor reads run once or twice per file on every sync (hundreds of files),
// so their statements are cached like the writes'.
fn read_offset(conn: &Connection, source: &str, path: &str) -> Option<u64> {
    conn.prepare_cached("SELECT offset FROM ingest_state WHERE source=?1 AND path=?2")
        .and_then(|mut st| st.query_row(params![source, path], |r| r.get::<_, i64>(0)))
        .ok()
        .map(|v| v as u64)
}

fn write_offset(conn: &Connection, source: &str, path: &str, offset: u64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO ingest_state(source,path,offset,updated_at) VALUES(?1,?2,?3,strftime('%s','now'))
         ON CONFLICT(source,path) DO UPDATE SET offset=excluded.offset, updated_at=excluded.updated_at",
    )?
    .execute(params![source, path, offset as i64])
    .map(|_| ())
}

fn read_watermark(conn: &Connection, key: &str) -> i64 {
    conn.prepare_cached("SELECT watermark FROM ingest_state WHERE source=?1 AND path=''")
        .and_then(|mut st| st.query_row(params![key], |r| r.get(0)))
        .unwrap_or(0)
}

fn write_watermark(conn: &Connection, key: &str, watermark: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO ingest_state(source,path,watermark,updated_at) VALUES(?1,'',?2,strftime('%s','now'))
         ON CONFLICT(source,path) DO UPDATE SET watermark=excluded.watermark, updated_at=excluded.updated_at",
    )?
    .execute(params![key, watermark])
    .map(|_| ())
}

fn latest_session_model(conn: &Connection, source: &str, session_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT m.text FROM event e JOIN dict_model m ON m.id = e.model_ref
         WHERE e.source_ref = (SELECT id FROM dict_source WHERE text = ?1)
           AND e.session_ref = (SELECT id FROM dict_session WHERE text = ?2)
         ORDER BY e.ts DESC LIMIT 1",
        params![source, session_id],
        |r| r.get(0),
    )
    .ok()
}

/// Free pages kept before `Store::checkpoint` hands them back to the disk:
/// 2 MiB at 4 KiB pages. Below it, they are reused by the next writes anyway.
const FREE_PAGES_KEPT: i64 = 512;

/// For `dict_model d`: some event still names the model. Dictionaries never
/// drop a string, so a list of what is in use checks (one index probe each).
const USED_MODEL: &str = "EXISTS (SELECT 1 FROM event e WHERE e.model_ref = d.id)";

/// Every folder some event records as its project (not only as a workspace):
/// what `SELECT DISTINCT project FROM usage_event` gave, from the dictionary.
const USED_FOLDERS: &str = "SELECT text FROM dict_folder d WHERE text <> ''
     AND EXISTS (SELECT 1 FROM event e WHERE e.project_ref = d.id)";

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        // A new file starts incremental, which only works before its first table.
        let pages: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        if pages == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT)?;
        tune(&conn)?;
        conn.execute_batch(SCHEMA)?;
        migrate_model_alias_segments(&conn)?;
        if !conn
            .prepare(
                "SELECT name FROM pragma_table_info('wackchatter_membership') WHERE name='rank'",
            )?
            .exists([])?
        {
            conn.execute(
                "ALTER TABLE wackchatter_membership ADD COLUMN rank INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        match schema::layout(&conn)? {
            schema::Layout::Missing => schema::create(&conn)?,
            schema::Layout::Legacy => {
                add_legacy_columns(&conn)?;
                migrate::migrate_v2(&conn)?;
            }
            schema::Layout::V2 => {}
        }
        let pricing = Pricing::new(prices::current(read_price_list(&conn)));
        // The accounting migration rebuilds the rollup itself when it runs.
        run_accounting_migration(&conn, &pricing)?;
        ensure_rollup(&conn)?;
        // Repair estimates priced by an older reprice_all implementation. Idempotent,
        // and independent of whether the bundled pricing fingerprint changed.
        // Check the hourly rollup first (sub-millisecond) instead of scanning the
        // entire event table on every launch.
        let has_priced_estimated: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM usage_rollup WHERE estimated=1 AND priced=1)
                 OR EXISTS(SELECT 1 FROM event WHERE ts < 0 AND estimated=1 AND cost_usd IS NOT NULL)",
            [],
            |r| r.get(0),
        )?;
        if has_priced_estimated {
            conn.execute(
                "UPDATE event SET cost_usd=NULL WHERE estimated=1 AND cost_usd IS NOT NULL",
                [],
            )?;
        }
        if path != Path::new(":memory:") {
            migrate::compact(&conn);
        }
        let initial_changes = conn.total_changes();
        Ok(Self {
            writer: Mutex::new(conn),
            path: path.to_path_buf(),
            readers: Mutex::new(Vec::new()),
            generation: AtomicU64::new(0),
            writer_changes: AtomicU64::new(initial_changes),
            ext_epoch: AtomicU64::new(0),
            standings: Memo::default(),
            rollup: Memo::default(),
            pricing: RwLock::new(Arc::new(pricing)),
        })
    }

    /// Whether opening the database at `path` will move it to storage v2
    /// first, which takes a few seconds on a large history. Read-only.
    pub fn needs_upgrade(path: &Path) -> bool {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|c| schema::layout(&c))
            .is_ok_and(|layout| layout == schema::Layout::Legacy)
    }

    /// Changes to stored usage since the store opened; see the field. Only
    /// compared for equality — the value itself means nothing.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Note a change made outside the ingest path (a merge from TokenTrail 1),
    /// so the UI re-reads.
    pub(crate) fn bump_generation(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Where the database lives (`:memory:` for an in-memory store).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Fold the WAL back into the database and truncate it. Run after a sync
    /// pass that wrote: the WAL then never grows past one pass's worth of
    /// pages. Waits on readers through the busy timeout, so call it off the UI
    /// thread; a checkpoint that cannot finish is retried next pass.
    ///
    /// Free pages past `FREE_PAGES_KEPT` (left by a reprice or a rollup
    /// rebuild) go back to the disk first, so the file never keeps dead space.
    pub fn checkpoint(&self) {
        let conn = self.writer();
        let free: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0)).unwrap_or(0);
        if free > FREE_PAGES_KEPT {
            let _ = conn.execute_batch("PRAGMA incremental_vacuum");
        }
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }

    /// Where the weekly snapshot lives: beside the database, as
    /// `<name>-backup.db`. None for an in-memory store.
    pub fn snapshot_path(&self) -> Option<PathBuf> {
        if self.path == Path::new(":memory:") {
            return None;
        }
        let stem = self.path.file_stem()?.to_str()?;
        Some(self.path.with_file_name(format!("{stem}-backup.db")))
    }

    /// Copy the database to its snapshot when the last copy is a week old (or
    /// there is none). Harnesses delete their own logs, so for most of the
    /// history this database is the only copy; the snapshot is the one restore
    /// point, replaced whole each week. Returns whether a copy was written.
    pub fn snapshot_if_due(&self, now_secs: i64) -> Result<bool, String> {
        let Some(dest) = self.snapshot_path() else { return Ok(false) };
        let last = self.get_watermark("backup_at");
        if last > 0 && now_secs - last < SNAPSHOT_EVERY_SECS && dest.exists() {
            return Ok(false);
        }
        self.snapshot(&dest)?;
        self.set_watermark("backup_at", now_secs);
        Ok(true)
    }

    /// Write a compact copy of the database to `dest` (`VACUUM INTO`, on a
    /// connection of its own), check it, then rename it over the previous one.
    /// A copy that fails or does not pass `quick_check` is removed and the
    /// previous snapshot stays as it was.
    pub fn snapshot(&self, dest: &Path) -> Result<(), String> {
        let tmp = dest.with_extension("db.tmp");
        let _ = std::fs::remove_file(&tmp);
        let made = (|| {
            let conn = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            conn.busy_timeout(BUSY_TIMEOUT)?;
            conn.execute("VACUUM INTO ?1", [tmp.to_string_lossy()])?;
            drop(conn);
            let copy = Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            copy.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
        })();
        let failed = |why: String| {
            let _ = std::fs::remove_file(&tmp);
            Err(why)
        };
        match made {
            Ok(check) if check == "ok" => std::fs::rename(&tmp, dest).or_else(|e| failed(format!("snapshot: {e}"))),
            Ok(check) => failed(format!("snapshot failed its check: {check}")),
            Err(e) => failed(format!("snapshot: {e}")),
        }
    }

    /// Run `f` on the single write connection. For whole-database operations
    /// (`tt1_import::merge_from_tt1`) that need `ATTACH` and one transaction.
    pub(crate) fn with_writer<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        f(&self.writer())
    }

    /// The single write connection, for ingest state and all mutations. Poison
    /// is recovered from rather than propagated: a panicking thread must not
    /// turn the app's storage into a brick.
    fn writer(&self) -> WriterGuard<'_> {
        WriterGuard {
            conn: self.writer.lock().unwrap_or_else(|p| p.into_inner()),
            writer_changes: &self.writer_changes,
        }
    }

    /// Cheap version token for cached in-memory projections (`RollupCache`,
    /// `Standings`). Changes whenever any write lands through this store or
    /// through another SQLite connection on the same file.
    pub(crate) fn cache_key(&self) -> rusqlite::Result<CacheKey> {
        let wc = self.writer_changes.load(Ordering::Acquire);
        if self.path == Path::new(":memory:") {
            return Ok((wc, self.ext_epoch.load(Ordering::Acquire)));
        }
        let mut pool = self.readers.lock().unwrap_or_else(|p| p.into_inner());
        if pool.is_empty() {
            drop(pool);
            let pc = open_reader(&self.path)?;
            let mut pool = self.readers.lock().unwrap_or_else(|p| p.into_inner());
            if pool.len() < MAX_POOLED_READERS {
                pool.push(pc);
            }
            return Ok((
                self.writer_changes.load(Ordering::Acquire),
                self.ext_epoch.load(Ordering::Acquire),
            ));
        }
        let pc = pool.last_mut().expect("non-empty");
        let dv: i64 = pc.conn.pragma_query_value(None, "data_version", |r| r.get(0))?;
        if dv != pc.data_version {
            pc.data_version = dv;
            self.ext_epoch.fetch_add(1, Ordering::AcqRel);
        }
        drop(pool);
        Ok((
            self.writer_changes.load(Ordering::Acquire),
            self.ext_epoch.load(Ordering::Acquire),
        ))
    }

    /// A connection to run read-only queries against: a pooled reader when the
    /// store is file-backed, the writer connection itself for in-memory stores
    /// (a second connection to `:memory:` would be a different, empty database).
    pub fn read_conn(&self) -> ReadConn<'_> {
        if self.path == Path::new(":memory:") {
            return ReadConn::Writer(self.writer());
        }
        let pooled = self.readers.lock().unwrap_or_else(|p| p.into_inner()).pop();
        match pooled {
            Some(pc) => {
                let initial_changes = pc.conn.total_changes();
                ReadConn::Pooled(PooledRead {
                    conn: Some(pc),
                    pool: &self.readers,
                    ext_epoch: &self.ext_epoch,
                    initial_changes,
                })
            }
            None => match open_reader(&self.path) {
                Ok(pc) => {
                    let initial_changes = pc.conn.total_changes();
                    ReadConn::Pooled(PooledRead {
                        conn: Some(pc),
                        pool: &self.readers,
                        ext_epoch: &self.ext_epoch,
                        initial_changes,
                    })
                }
                // Unreachable in practice (Store::open created the file), but a
                // query should degrade to the writer rather than fail outright.
                Err(_) => ReadConn::Writer(self.writer()),
            },
        }
    }

    pub fn remember_wackchatter_library(&self, path: &str, id: &str) -> rusqlite::Result<()> {
        remember_wackchatter_library(&self.writer(), path, id)
    }
    pub fn wackchatter_library_id(&self, path: &str) -> Option<String> {
        self.read_conn()
            .query_row(
                "SELECT library_id FROM wackchatter_library WHERE path=?1",
                [path],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn insert_events(&self, events: &[UsageEvent]) -> rusqlite::Result<usize> {
        self.insert_with_context(events, &[])
    }

    pub fn insert_wackchatter(
        &self,
        events: &[UsageEvent],
        contexts: &[WackContext],
    ) -> rusqlite::Result<usize> {
        self.insert_with_context(events, contexts)
    }

    fn insert_with_context(
        &self,
        events: &[UsageEvent],
        contexts: &[WackContext],
    ) -> rusqlite::Result<usize> {
        if events.is_empty() {
            return Ok(0);
        }
        // One transaction per batch. Each row used to commit on its own, so a
        // large sync spent most of its time in per-row WAL commits.
        let conn = self.writer();
        let tx = conn.unchecked_transaction()?;
        let contexts: Vec<Option<WackContext>> = contexts.iter().cloned().map(Some).collect();
        let (n, side) = upsert_rows(&tx, &mut UpsertCache::default(), &self.pricing(), events, &contexts)?;
        tx.commit()?;
        if n + side > 0 {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        Ok(n)
    }

    /// Run one collector pass through a single write session: `f` pushes events
    /// and moves cursors on the [`Batch`], which upserts every `FLUSH_ROWS` events
    /// and commits them together with the cursors moved so far. Push a file's
    /// events before moving its cursor: a commit then never holds a cursor ahead
    /// of its events. Returns how many events were inserted or actually changed.
    ///
    /// When `f` fails, what it already pushed is still stored (with the cursors
    /// it moved) before the error is returned, as a per-file collector would.
    pub fn ingest(
        &self,
        f: impl FnOnce(&mut Batch<'_>) -> Result<(), String>,
    ) -> Result<usize, String> {
        let mut batch = Batch::begin(self).map_err(|e| format!("begin ingest: {e}"))?;
        let outcome = f(&mut batch);
        let processed = batch.finish().map_err(|e| format!("store events: {e}"))?;
        outcome.map(|()| processed)
    }

    /// What names cost, as of now.
    pub fn pricing(&self) -> Arc<Pricing> {
        Arc::clone(&self.pricing.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// The version tag models.dev gave the list last fetched, to ask only for
    /// a newer one.
    pub fn price_list_tag(&self) -> Option<String> {
        read_price_row(&self.writer(), "tag")
    }

    /// Take in a list just fetched from models.dev: what the last one knew is
    /// carried into it, and the calls whose price moved are priced again.
    /// A list with the same prices writes its tag and nothing else. Returns
    /// how many calls moved.
    pub fn take_prices(&self, mut fresh: Prices, tag: Option<&str>) -> rusqlite::Result<usize> {
        let before = self.pricing();
        fresh.carry(before.list());
        let moved = fresh.names != before.list().names || fresh.weights != before.list().weights;
        {
            let conn = self.writer();
            let tx = conn.unchecked_transaction()?;
            if moved {
                write_price_row(&tx, "list", Some(&fresh.to_json()))?;
            }
            write_price_row(&tx, "tag", tag)?;
            tx.commit()?;
        }
        if !moved {
            return Ok(0);
        }
        *self.pricing.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(Pricing::new(fresh));
        self.reprice_if_changed()
    }

    /// Whether a model first used at or after `since` (epoch ms) has no price
    /// of its own: none at all, or only a broader name's.
    pub fn new_model_without_a_price(&self, since: i64) -> bool {
        let pricing = self.pricing();
        let new = |conn: &Connection| -> rusqlite::Result<Vec<String>> {
            conn.prepare_cached(
                "SELECT text FROM dict_model d WHERE text <> ''
                   AND (SELECT MIN(e.ts) FROM event e WHERE e.model_ref = d.id) >= ?1",
            )?
            .query_map([since], |r| r.get(0))?
            .collect()
        };
        let new = new(&self.read_conn()).unwrap_or_default();
        new.iter().any(|model| !pricing.quote(model).is_some_and(|quote| quote.exact))
    }

    /// Price history again if anything a price depends on has changed since it
    /// last was: `pricing.json`, models.dev's list, or the rules.
    pub fn reprice_if_changed(&self) -> rusqlite::Result<usize> {
        let fingerprint = self.pricing().fingerprint() as i64;
        if self.get_watermark("pricing_fingerprint") == fingerprint {
            return Ok(0);
        }
        let n = self.reprice_all()?;
        self.set_watermark("pricing_fingerprint", fingerprint);
        Ok(n)
    }

    /// Give every stored event the cost it has at current prices. Returns how
    /// many were wrong; the rest aren't written.
    pub fn reprice_all(&self) -> rusqlite::Result<usize> {
        let pricing = self.pricing();
        let conn = self.writer();
        let tx = conn.unchecked_transaction()?;
        let n = reprice_rows(&tx, &pricing)?;
        tx.commit()?;
        if n > 0 {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        Ok(n)
    }

    pub fn get_offset(&self, source: &str, path: &str) -> Option<u64> {
        read_offset(&self.writer(), source, path)
    }

    pub fn set_offset(&self, source: &str, path: &str, offset: u64) {
        let _ = write_offset(&self.writer(), source, path, offset);
    }

    /// Record that `path` is somewhere this source reads from, and list them back.
    ///
    /// For sources whose target can be swapped underneath them: a collector that only
    /// ever looks at wherever it is pointed *now* stops keeping the others current the
    /// moment the pointer moves. Remembering is what makes several of them one source.
    ///
    /// A path is never forgotten. One that has gone missing is skipped, not dropped —
    /// an external drive comes back, and a library on it should still be there when it
    /// does. The cost of keeping a genuinely dead entry is one `exists()` per sync.
    pub fn remember_path(&self, source: &str, path: &str) {
        let _ = remember_path(&self.writer(), source, path);
    }

    pub fn known_paths(&self, source: &str) -> Vec<String> {
        known_paths(&self.writer(), source)
    }

    pub fn get_watermark(&self, key: &str) -> i64 {
        read_watermark(&self.writer(), key)
    }

    pub fn set_watermark(&self, key: &str, watermark: i64) {
        let _ = write_watermark(&self.writer(), key, watermark);
    }

    /// Drop every watermark whose key matches the LIKE `pattern` (e.g.
    /// "antigravity:%"). Collectors use this to force a full re-read after a
    /// parser fix: rows the old parser skipped still advanced their
    /// watermarks, and re-ingesting is safe because events upsert on
    /// (source, source_event_id).
    pub fn clear_watermarks(&self, pattern: &str) {
        let conn = self.writer();
        let _ = conn.execute(
            "DELETE FROM ingest_state WHERE source LIKE ?1",
            params![pattern],
        );
    }

    pub fn latest_session_model(&self, source: &str, session_id: &str) -> Option<String> {
        latest_session_model(&self.writer(), source, session_id)
    }

    pub fn get_raw_models(&self) -> rusqlite::Result<Vec<String>> {
        let conn = self.read_conn();
        let mut stmt = conn
            .prepare_cached(&format!("SELECT text FROM dict_model d WHERE text <> '' AND {USED_MODEL} ORDER BY text"))?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_model_aliases(&self) -> rusqlite::Result<Vec<ModelAlias>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT alias, canonical, from_ts, until_ts FROM model_alias
             ORDER BY canonical, alias, from_ts",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ModelAlias {
                    alias: r.get(0)?,
                    canonical: r.get(1)?,
                    from_ts: r.get(2)?,
                    until_ts: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every naming decision: renames, merges, dates, hidden names and the
    /// suggestions turned down.
    pub fn model_names(&self) -> rusqlite::Result<ModelNames> {
        read_model_names(&self.read_conn())
    }

    /// Make one change to how models are named and write what moved. Events
    /// keep their raw names; only the estimates of names with no list price of
    /// their own follow (see `price_unlisted`).
    pub fn change_names(&self, change: &NameChange) -> Result<(), String> {
        let conn = self.writer();
        let tx = conn.unchecked_transaction().map_err(|e| format!("change model names: {e}"))?;
        let before = read_model_names(&tx).map_err(|e| format!("read model names: {e}"))?;
        let mut names = before.clone();
        names.apply(change)?;
        write_model_names(&tx, &before, &names)
            .and_then(|()| price_unlisted(&tx, &self.pricing()))
            .and_then(|_| tx.commit())
            .map_err(|e| format!("write model names: {e}"))
    }

    /// Price the calls whose raw name no list price covers as the model they
    /// are shown as. Run at startup and after every naming change; only rows
    /// whose estimate really moves are written. Returns how many.
    pub fn price_unlisted(&self) -> rusqlite::Result<usize> {
        let conn = self.writer();
        let tx = conn.unchecked_transaction()?;
        let n = price_unlisted(&tx, &self.pricing())?;
        tx.commit()?;
        Ok(n)
    }

    /// Every row the user's own changes can touch, to tell afterwards what one
    /// of them did (`changed_since`).
    pub fn settings(&self) -> Result<Settings, String> {
        Settings::read(&self.writer()).map_err(|e| format!("read settings: {e}"))
    }

    /// What has changed since `before` was read: what `undo` puts back.
    pub fn changed_since(&self, before: &Settings) -> Result<Undo, String> {
        Ok(Undo(before.diff(&self.settings()?)))
    }

    /// Put back exactly the rows a change touched, and nothing written since.
    pub fn undo(&self, undo: &Undo) -> Result<(), String> {
        let conn = self.writer();
        let put_back = || -> rusqlite::Result<()> {
            let tx = conn.unchecked_transaction()?;
            for pass in [false, true] {
                for (table, key, row) in &undo.0 {
                    let (name, keys) = SETTINGS[*table];
                    if !pass {
                        let test: Vec<String> = keys.iter().enumerate().map(|(i, k)| format!("{k} = ?{}", i + 1)).collect();
                        tx.execute(&format!("DELETE FROM {name} WHERE {}", test.join(" AND ")), rusqlite::params_from_iter(key))?;
                    } else if let Some(row) = row {
                        let holes = vec!["?"; row.len()].join(",");
                        tx.execute(&format!("INSERT OR REPLACE INTO {name} VALUES ({holes})"), rusqlite::params_from_iter(row))?;
                    }
                }
            }
            price_unlisted(&tx, &self.pricing())?;
            tx.commit()
        };
        put_back().map_err(|e| format!("undo: {e}"))
    }

    /// Merge `names` into `canonical`, which must be one of them.
    pub fn merge_models(&self, names: &[String], canonical: &str) -> Result<(), String> {
        if names.len() < 2 || !names.iter().any(|n| n == canonical) {
            return Err("merge needs two model names, one of them the name to keep".to_string());
        }
        self.change_names(&NameChange::Merge { names: names.to_vec(), into: canonical.to_string() })
    }

    /// Show the model shown as `current` as `new` instead.
    pub fn rename_model(&self, current: &str, new: &str) -> Result<(), String> {
        self.change_names(&NameChange::Merge { names: vec![current.to_string()], into: new.to_string() })
    }

    /// From `at_ms` onward, show raw model `alias` as `canonical`, up to the
    /// next date already set. `canonical == alias` goes back to the raw name.
    pub fn split_model_alias(&self, alias: &str, at_ms: i64, canonical: &str) -> Result<(), String> {
        self.change_names(&NameChange::Split { raw: alias.to_string(), at: at_ms, name: canonical.to_string() })
    }

    pub fn get_hidden_models(&self) -> rusqlite::Result<Vec<String>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached("SELECT name FROM hidden_model ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Hide `names` from every aggregate. Their events stay stored.
    pub fn hide_models(&self, names: &[String]) -> Result<(), String> {
        names.iter().try_for_each(|name| self.change_names(&NameChange::Hide { name: name.clone() }))
    }

    pub fn unhide_model(&self, name: &str) -> Result<(), String> {
        self.change_names(&NameChange::Unhide { name: name.to_string() })
    }

    /// A family's manual handover markers and whether they replace the
    /// automatic leadership handovers.
    pub fn family_handovers(&self, family: &str) -> rusqlite::Result<StoredHandovers> {
        let conn = self.read_conn();
        let custom = conn
            .query_row(
                "SELECT 1 FROM family_handover_custom WHERE family = ?1",
                [family],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !custom {
            return Ok(StoredHandovers::default());
        }
        let mut stmt = conn.prepare_cached(
            "SELECT model, date FROM family_handover WHERE family = ?1 ORDER BY date, model",
        )?;
        let rows = stmt
            .query_map([family], |r| {
                Ok(StoredHandover {
                    model: r.get(0)?,
                    date: r.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(StoredHandovers { custom, rows })
    }

    /// Replace a family's manual handovers and its mode in one transaction.
    /// `custom = false` clears the list and returns the family to automatic.
    pub fn set_family_handovers(
        &self,
        family: &str,
        custom: bool,
        rows: &[StoredHandover],
    ) -> Result<(), String> {
        let family = family.trim();
        if family.is_empty() {
            return Err("cannot set handovers for an empty family".into());
        }
        let mut seen = HashSet::new();
        let mut clean = Vec::new();
        for row in rows {
            let model = row.model.trim();
            if model.is_empty() {
                return Err("a handover needs a model".into());
            }
            let date = row
                .date
                .trim()
                .parse::<jiff::civil::Date>()
                .map_err(|_| format!("invalid handover date {:?}", row.date))?
                .to_string();
            if seen.insert(model.to_string()) {
                clean.push(StoredHandover {
                    model: model.to_string(),
                    date,
                });
            }
        }
        let conn = self.writer();
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("begin handovers transaction: {e}"))?;
        tx.execute(
            "DELETE FROM family_handover WHERE family = ?1",
            params![family],
        )
        .map_err(|e| format!("clear handovers: {e}"))?;
        tx.execute(
            "DELETE FROM family_handover_custom WHERE family = ?1",
            params![family],
        )
        .map_err(|e| format!("clear handover mode: {e}"))?;
        if custom {
            tx.execute(
                "INSERT INTO family_handover_custom(family) VALUES(?1)",
                params![family],
            )
            .map_err(|e| format!("set handover mode: {e}"))?;
            for row in &clean {
                tx.execute(
                    "INSERT INTO family_handover(family, model, date) VALUES(?1, ?2, ?3)",
                    params![family, row.model, row.date],
                )
                .map_err(|e| format!("write handover: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("commit handovers: {e}"))
    }

    pub fn get_project_colors(&self) -> rusqlite::Result<Vec<ProjectColor>> {
        let conn = self.read_conn();
        let mut stmt =
            conn.prepare_cached("SELECT project, color FROM project_color ORDER BY project")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProjectColor {
                    project: r.get(0)?,
                    color: r.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Pin `project` to `color` (a `#rrggbb` hex, stored lowercase). Purely a display
    /// annotation: no aggregate reads this table. "unknown" is the bucket for events
    /// with no project, not a project, so it can't be colored.
    pub fn set_project_color(&self, project: &str, color: &str) -> Result<(), String> {
        let project = project.trim();
        if project.is_empty() || project == "unknown" {
            return Err(format!("cannot color project {project:?}"));
        }
        let color = normalize_hex(color).ok_or_else(|| format!("invalid color {color:?}"))?;
        let conn = self.writer();
        conn.execute(
            "INSERT INTO project_color(project, color) VALUES(?1, ?2)
             ON CONFLICT(project) DO UPDATE SET color = excluded.color",
            params![project, color],
        )
        .map(|_| ())
        .map_err(|e| format!("set project color: {e}"))
    }

    pub fn clear_project_color(&self, project: &str) -> rusqlite::Result<usize> {
        let conn = self.writer();
        conn.execute(
            "DELETE FROM project_color WHERE project = ?1",
            params![project.trim()],
        )
    }

    pub fn get_project_stacks(&self) -> rusqlite::Result<Vec<ProjectStack>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT project, tag FROM project_stack ORDER BY project, ord, tag",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out: Vec<ProjectStack> = Vec::new();
        for (project, tag) in rows {
            if let Some(last) = out.last_mut().filter(|p| p.project == project) {
                if !last.stack.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                    last.stack.push(tag);
                }
            } else {
                out.push(ProjectStack {
                    project,
                    stack: vec![tag],
                });
            }
        }
        Ok(out)
    }

    /// Replace a project's tech stack tags (preserving order, deduplicated
    /// case-insensitively). Passing an empty list clears the project's stack.
    pub fn set_project_stack(&self, project: &str, stack: &[String]) -> Result<(), String> {
        let project = project.trim();
        if project.is_empty() || project == "unknown" {
            return Err(format!("cannot tag project {project:?}"));
        }
        let mut cleaned: Vec<String> = Vec::new();
        for raw in stack {
            let tag = raw.trim();
            if tag.is_empty() {
                continue;
            }
            if !cleaned.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                cleaned.push(tag.to_string());
            }
        }
        let conn = self.writer();
        let canonical = project_canonical(&conn, project);
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("begin project stack transaction: {e}"))?;
        tx.execute(
            "DELETE FROM project_stack WHERE project = ?1",
            params![canonical],
        )
        .map_err(|e| format!("clear project stack: {e}"))?;
        for (ord, tag) in cleaned.iter().enumerate() {
            tx.execute(
                "INSERT INTO project_stack(project, tag, ord) VALUES(?1, ?2, ?3)",
                params![canonical, tag, ord as i64],
            )
            .map_err(|e| format!("insert project stack tag: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("commit project stack: {e}"))?;
        Ok(())
    }

    /// The project a recorded folder counts under: its mapped target if one exists,
    /// else the folder itself. Flat by construction — writers never map a folder
    /// onto another mapped folder, so one join is always enough.
    pub fn project_canonical(&self, name: &str) -> String {
        let conn = self.read_conn();
        project_canonical(&conn, name)
    }

    /// Map every recorded folder to its project. Idempotent and sticky: a decision
    /// once recorded is never recomputed, so history stays grouped the way it was
    /// seen and repositories that moved stay whole.
    pub fn ensure_project_aliases(&self) -> rusqlite::Result<usize> {
        let conn = self.writer();
        let tx = conn.unchecked_transaction()?;
        seed_project_ignores(&tx)?;
        let projects: Vec<String> = {
            let mut stmt = tx.prepare_cached(USED_FOLDERS)?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let ignore_rules = load_ignore_rules(&tx)?;
        let home = project_id::home_dir();
        let mut n = 0;
        for p in &projects {
            n += fold_project_alias_with(&tx, p, &ignore_rules, &home)?;
        }
        remap_project_colors(&tx)?;
        remap_project_stacks(&tx)?;
        tx.commit()?;
        Ok(n)
    }

    /// Run the resolution pass on demand (startup and the Settings "Re-check"
    /// button). Cheap: folders that already have a mapping are only re-inspected
    /// for identity, never re-decided.
    pub fn refresh_project_links(&self) -> Result<usize, String> {
        self.ensure_project_aliases()
            .map_err(|e| format!("resolve project folders: {e}"))
    }

    pub fn get_project_aliases(&self) -> rusqlite::Result<Vec<ProjectAlias>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT alias, canonical FROM project_alias ORDER BY canonical, alias",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProjectAlias {
                    alias: r.get(0)?,
                    canonical: r.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every folder recorded in `usage_event.project`, the project it counts under
    /// and whether it still exists on disk. The merge list needs the last two to
    /// tell a live project from one whose folder was moved away.
    pub fn get_project_paths(&self) -> rusqlite::Result<Vec<ProjectPathRow>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT u.project, COALESCE(pj.canonical, u.project, 'unknown'),
                    COUNT(*), MAX(u.ts)
             FROM usage_event u LEFT JOIN project_alias pj ON pj.alias = u.project
             WHERE u.project IS NOT NULL AND u.project != ''
             GROUP BY u.project ORDER BY MAX(u.ts) DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let path: String = r.get(0)?;
                // Synthetic names are not filesystem paths, so they are never missing.
                let exists = !project_id::is_folder(&path) || Path::new(&path).is_dir();
                Ok(ProjectPathRow {
                    path,
                    canonical: r.get(1)?,
                    exists,
                    events: r.get(2)?,
                    last_ts: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Automatic links newest first, as shown in Settings.
    pub fn get_project_auto_links(&self, limit: i64) -> rusqlite::Result<Vec<ProjectAutoLink>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT id, ts, folder, from_canonical, to_canonical, reason, undone
             FROM project_auto_link ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.max(1)], |r| {
                Ok(ProjectAutoLink {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    folder: r.get(2)?,
                    from_canonical: r.get(3)?,
                    to_canonical: r.get(4)?,
                    reason: r.get(5)?,
                    undone: r.get::<_, i64>(6)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Undo the automatic links from `through_id` upward, newest first. Each link's
    /// snapshot is restored exactly, the folder it linked is pinned as its own
    /// project, and the entries are marked undone so the next pass cannot re-link
    /// them. Returns how many links were undone.
    pub fn undo_project_auto_links(&self, through_id: i64) -> Result<usize, String> {
        let conn = self.writer();
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("begin undo transaction: {e}"))?;
        let rows: Vec<(i64, String, Option<String>, String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, folder, from_canonical, to_canonical, snapshot
                     FROM project_auto_link WHERE undone=0 AND id>=?1 ORDER BY id DESC",
                )
                .map_err(|e| format!("read auto links: {e}"))?;
            let rows = stmt
                .query_map(params![through_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .map_err(|e| format!("read auto links: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("read auto links: {e}"))?;
            rows
        };
        if rows.is_empty() {
            return Err("nothing to undo".to_string());
        }
        for (id, folder, from, to, snapshot) in &rows {
            let snap: ProjectSnapshot =
                serde_json::from_str(snapshot).unwrap_or_default();
            // Drop the rows this link wrote, then put the snapshot back verbatim.
            for (alias, _) in &snap.aliases {
                tx.execute("DELETE FROM project_alias WHERE alias=?1", params![alias])
                    .map_err(|e| format!("clear alias: {e}"))?;
            }
            let mut keys = vec![folder.clone()];
            let normalized = project_id::normalize_project_path(folder);
            if !normalized.is_empty() && normalized != *folder {
                keys.push(normalized);
            }
            for key in &keys {
                tx.execute("DELETE FROM project_alias WHERE alias=?1", params![key])
                    .map_err(|e| format!("clear alias: {e}"))?;
            }
            // The repoint also aliased the old name onto the new one; undo drops that
            // too, so the old name is a project again rather than an alias of its
            // replacement.
            if let Some(from) = from {
                tx.execute("DELETE FROM project_alias WHERE alias=?1", params![from])
                    .map_err(|e| format!("clear alias: {e}"))?;
            }
            for (alias, canonical) in &snap.aliases {
                tx.execute(
                    "INSERT INTO project_alias(alias, canonical) VALUES(?1,?2)
                     ON CONFLICT(alias) DO UPDATE SET canonical=excluded.canonical",
                    params![alias, canonical],
                )
                .map_err(|e| format!("restore alias: {e}"))?;
            }
            // Pins and stacks are restored from the same snapshot, so a colored
            // project keeps the color it had before the link moved it.
            for project in [from.as_deref(), Some(to.as_str())].into_iter().flatten() {
                tx.execute("DELETE FROM project_color WHERE project=?1", params![project])
                    .map_err(|e| format!("clear color: {e}"))?;
                tx.execute("DELETE FROM project_stack WHERE project=?1", params![project])
                    .map_err(|e| format!("clear stack: {e}"))?;
            }
            for (project, color) in &snap.colors {
                tx.execute(
                    "INSERT OR REPLACE INTO project_color(project, color) VALUES(?1,?2)",
                    params![project, color],
                )
                .map_err(|e| format!("restore color: {e}"))?;
            }
            for (project, tag, ord) in &snap.stacks {
                tx.execute(
                    "INSERT OR REPLACE INTO project_stack(project, tag, ord) VALUES(?1,?2,?3)",
                    params![project, tag, ord],
                )
                .map_err(|e| format!("restore stack: {e}"))?;
            }
            if let Some(from) = from {
                tx.execute(
                    "UPDATE project_identity SET canonical=?1 WHERE canonical=?2",
                    params![from, to],
                )
                .map_err(|e| format!("restore identity: {e}"))?;
            }
            // Keep it undone: a plain delete would hand the folder straight back
            // to the same identity match on the next pass.
            for key in &keys {
                tx.execute(
                    "INSERT INTO project_alias(alias, canonical) VALUES(?1,?1)
                     ON CONFLICT(alias) DO UPDATE SET canonical=excluded.canonical",
                    params![key],
                )
                .map_err(|e| format!("pin folder: {e}"))?;
            }
            tx.execute("UPDATE project_auto_link SET undone=1 WHERE id=?1", params![id])
                .map_err(|e| format!("mark undone: {e}"))?;
        }
        let n = rows.len();
        tx.commit().map_err(|e| format!("commit undo: {e}"))?;
        Ok(n)
    }

    pub fn get_project_ignores(&self) -> rusqlite::Result<Vec<ProjectIgnore>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached("SELECT prefix, builtin FROM project_ignore ORDER BY builtin DESC, prefix")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProjectIgnore {
                    prefix: r.get(0)?,
                    builtin: r.get::<_, i64>(1)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Hide a folder subtree from Projects. Events under it keep counting in every
    /// total — they land in the shared 'unknown' bucket instead of a project. The
    /// rule also rewrites folders that were already recorded.
    pub fn add_project_ignore(&self, prefix: &str) -> Result<usize, String> {
        let prefix = prefix.trim();
        if prefix.is_empty() || prefix == "/" {
            return Err("enter a folder path to ignore".to_string());
        }
        let conn = self.writer();
        conn.execute(
            "INSERT INTO project_ignore(prefix, builtin) VALUES(?1, 0) ON CONFLICT(prefix) DO NOTHING",
            params![prefix],
        )
        .map_err(|e| format!("add ignore rule: {e}"))?;
        apply_ignore_rule(&conn, prefix).map_err(|e| format!("apply ignore rule: {e}"))
    }

    /// Hand an ignored subtree back: its folders resolve again through the ladder.
    pub fn remove_project_ignore(&self, prefix: &str) -> Result<usize, String> {
        let prefix = prefix.trim();
        let conn = self.writer();
        conn.execute("DELETE FROM project_ignore WHERE prefix=?1", params![prefix])
            .map_err(|e| format!("remove ignore rule: {e}"))?;
        let home = project_id::home_dir();
        let rules = vec![prefix.to_string()];
        let paths: Vec<String> = {
            let mut stmt = conn
                .prepare(USED_FOLDERS)
                .map_err(|e| format!("read projects: {e}"))?;
            let paths = stmt
                .query_map([], |r| r.get(0))
                .map_err(|e| format!("read projects: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("read projects: {e}"))?;
            paths
        };
        let mut n = 0;
        for path in &paths {
            let repo = project_id::inspect(path);
            let target = repo.root.clone().unwrap_or_else(|| repo.alias_key.clone());
            if !project_id::ignore_matches(&rules, &target, &home) {
                continue;
            }
            for key in ignore_keys(&repo, path) {
                conn.execute(
                    "DELETE FROM project_alias WHERE alias=?1 AND canonical='unknown'",
                    params![key],
                )
                .map_err(|e| format!("clear ignored alias: {e}"))?;
            }
            n += fold_project_alias(&conn, path).map_err(|e| format!("re-resolve folder: {e}"))?;
        }
        remap_project_colors(&conn).map_err(|e| format!("remap project colors: {e}"))?;
        remap_project_stacks(&conn).map_err(|e| format!("remap project stacks: {e}"))?;
        Ok(n)
    }

    /// Merge projects `names` into one project `canonical` (which must be one of the
    /// names). Folders already folded into an absorbed name follow it, so the table
    /// never forms alias -> alias chains. Idempotent.
    pub fn merge_projects(&self, names: &[String], canonical: &str) -> Result<usize, String> {
        let conn = self.writer();
        // Names may be projects or any folder folded into one: the merge list can
        // only offer what it knows, and after a move the folder is often an alias.
        let mut resolved: Vec<String> = Vec::new();
        for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
            let project = project_canonical(&conn, name);
            if !resolved.contains(&project) {
                resolved.push(project);
            }
        }
        let canonical = project_canonical(&conn, canonical.trim());
        if resolved.len() < 2 {
            return Err("merge needs at least two projects".to_string());
        }
        if canonical.is_empty() || canonical == "unknown" {
            return Err(format!("cannot merge into project {canonical:?}"));
        }
        if !resolved.contains(&canonical) {
            return Err("canonical project must be one of the merged names".to_string());
        }
        if resolved.iter().any(|n| n == "unknown") {
            return Err("the 'unknown' bucket cannot be merged".to_string());
        }
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("begin merge transaction: {e}"))?;
        // A canonical kept separate from its own root must not keep that row.
        tx.execute(
            "DELETE FROM project_alias WHERE alias = ?1",
            params![canonical],
        )
        .map_err(|e| format!("clear canonical mapping: {e}"))?;
        let mut n = 0usize;
        for name in resolved.iter().filter(|n| **n != canonical) {
            // Folders already folded into an absorbed name follow it to the new canonical.
            n += tx
                .execute(
                    "UPDATE project_alias SET canonical = ?1 WHERE canonical = ?2 AND alias <> ?1",
                    params![canonical, name],
                )
                .map_err(|e| format!("repoint folders: {e}"))?;
            n += tx
                .execute(
                    "INSERT INTO project_alias(alias, canonical) VALUES(?1, ?2)
                     ON CONFLICT(alias) DO UPDATE SET canonical = excluded.canonical",
                    params![name, canonical],
                )
                .map_err(|e| format!("set mapping: {e}"))?;
            // The repositories that named the absorbed project now name the merged one,
            // so the next move of either side links here instead of resurrecting it.
            tx.execute(
                "UPDATE project_identity SET canonical = ?1 WHERE canonical = ?2",
                params![canonical, name],
            )
            .map_err(|e| format!("repoint project identity: {e}"))?;
        }
        for name in &resolved {
            let repo = project_id::inspect(name);
            record_identity(&tx, &repo, &canonical)
                .map_err(|e| format!("record project identity: {e}"))?;
        }
        // Re-key pinned colors and tech stacks inside the transaction so a merge
        // moves folders and their annotations together or not at all.
        remap_project_colors(&tx).map_err(|e| format!("remap project colors: {e}"))?;
        remap_project_stacks(&tx).map_err(|e| format!("remap project stacks: {e}"))?;
        tx.commit().map_err(|e| format!("commit merge: {e}"))?;
        Ok(n)
    }

    /// Pin each folder as its own project — "no, keep this one separate". The row
    /// maps the folder to itself on purpose: a plain delete would hand it straight
    /// back to automatic root-folding on the next pass.
    ///
    /// A pinned folder also owns its own checkout: its inode identity points at it,
    /// and the remote only moves when the folder *is* the repository's main worktree
    /// — otherwise one pinned worktree would capture the next worktree of the same
    /// repository.
    pub fn unmerge_projects(&self, names: &[String]) -> Result<usize, String> {
        let conn = self.writer();
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("begin unmerge transaction: {e}"))?;
        let mut n = 0usize;
        let mut seen = std::collections::HashSet::new();
        for name in names.iter().filter(|n| !n.is_empty() && **n != "unknown") {
            let repo = project_id::inspect(name);
            let key = if repo.alias_key.is_empty() {
                name.clone()
            } else {
                repo.alias_key.clone()
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            n += force_alias(&tx, name, name).map_err(|e| format!("keep project separate: {e}"))?;
            if key != *name {
                n += force_alias(&tx, &key, &key)
                    .map_err(|e| format!("keep project separate: {e}"))?;
            }
            // Only a folder that *is* a repository's main checkout may claim that
            // repository's identity: a pinned worktree (or a pinned subfolder) shares
            // it with the project it was split from, and must not capture the next
            // checkout of the same repository. Its self-mapping is what keeps it apart.
            if repo.root.as_deref() == Some(key.as_str()) {
                record_identity_force(&tx, &repo, &key, &["remote", "inode"])
                    .map_err(|e| format!("record project identity: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("commit unmerge: {e}"))?;
        Ok(n)
    }

    /// Make one change to how folders are grouped, coloured or ignored.
    pub fn change_folders(&self, change: &FolderChange) -> Result<(), String> {
        match change {
            FolderChange::Merge { projects, into } => self.merge_projects(projects, into).map(|_| ()),
            FolderChange::Separate { folder } => self.separate_folder(folder),
            FolderChange::Regroup { project } => self.regroup_projects(std::slice::from_ref(project)).map(|_| ()),
            FolderChange::Pin { project, color: Some(color) } => self.set_project_color(project, color),
            FolderChange::Pin { project, color: None } => {
                self.clear_project_color(project).map(|_| ()).map_err(|e| format!("clear project color: {e}"))
            }
            FolderChange::Ignore { folder } => self.add_project_ignore(&ignore_rule(folder)?).map(|_| ()),
            FolderChange::Unignore { rule } => self.remove_project_ignore(rule).map(|_| ()),
            FolderChange::Answer { offer, yes } => match (offer.why, yes) {
                // It already counts here; saying so only stops the question.
                (Why::Moved, true) => self
                    .writer()
                    .execute(
                        "INSERT OR IGNORE INTO suggestion_refused(kind, name, target) VALUES('moved', ?1, ?2)",
                        params![offer.from, offer.to],
                    )
                    .map(|_| ())
                    .map_err(|e| format!("keep moved project: {e}")),
                (Why::Moved, false) => self.separate_folder(&offer.from),
                (_, true) => self.merge_projects(&[offer.from.clone(), offer.to.clone()], &offer.to).map(|_| ()),
                (_, false) => self.unmerge_projects(std::slice::from_ref(&offer.from)).map(|_| ()),
            },
        }
    }

    /// Make `folder` a project of its own, with every folder recorded beneath
    /// it that counted under the same project.
    pub fn separate_folder(&self, folder: &str) -> Result<(), String> {
        let home = {
            let conn = self.writer();
            let key = project_id::normalize_project_path(folder);
            let from = project_canonical(&conn, folder);
            let beneath: Vec<String> = aliases_of(&conn, &from)
                .map_err(|e| format!("read folders: {e}"))?
                .into_iter()
                .filter(|alias| project_id::is_within(&project_id::normalize_project_path(alias), &key))
                .collect();
            force_keys(&conn, &beneath, &key).map_err(|e| format!("separate folder: {e}"))?;
            key
        };
        self.unmerge_projects(&[home]).map(|_| ())
    }

    /// Hand each project back to automatic resolution: drop the decisions
    /// recorded for it and the folders beneath it, and let the ladder
    /// (identity, ignore rules, repository root) decide again. Folders merged
    /// into it from elsewhere follow it to wherever it now counts.
    pub fn regroup_projects(&self, names: &[String]) -> Result<usize, String> {
        let conn = self.writer();
        let failed = |e: rusqlite::Error| format!("regroup project: {e}");
        let mut n = 0usize;
        let mut seen = std::collections::HashSet::new();
        for name in names.iter().filter(|n| !n.is_empty() && **n != "unknown") {
            if !seen.insert(name.clone()) {
                continue;
            }
            let key = project_id::normalize_project_path(name);
            let (own, merged): (Vec<String>, Vec<String>) = aliases_of(&conn, name)
                .map_err(failed)?
                .into_iter()
                .filter(|alias| alias != name)
                .partition(|alias| project_id::is_within(&project_id::normalize_project_path(alias), &key));
            for alias in own.iter().chain([name, &key]) {
                conn.execute("DELETE FROM project_alias WHERE alias = ?1", params![alias]).map_err(failed)?;
            }
            n += fold_project_alias(&conn, name).map_err(failed)?;
            for alias in &own {
                n += fold_project_alias(&conn, alias).map_err(failed)?;
            }
            n += force_keys(&conn, &merged, &project_canonical(&conn, name)).map_err(failed)?;
        }
        remap_project_colors(&conn).map_err(failed)?;
        remap_project_stacks(&conn).map_err(failed)?;
        Ok(n)
    }
}

/// Every recorded spelling that counts under `canonical`.
fn aliases_of(conn: &Connection, canonical: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached("SELECT alias FROM project_alias WHERE canonical = ?1 ORDER BY alias")?
        .query_map([canonical], |r| r.get(0))?
        .collect()
}

/// Milliseconds since the epoch; audit rows and identity freshness only.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The mapping recorded for `name`, if any.
fn alias_lookup(conn: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached("SELECT canonical FROM project_alias WHERE alias = ?1")?
        .query_row(params![name], |r| r.get::<_, String>(0))
        .optional()
}

/// The project a recorded folder counts under: its mapped target if one exists,
/// else the folder itself. Queried by the spelling a harness wrote as well as by
/// the normalised key rows are stored under, so a caller holding either finds it.
fn project_canonical(conn: &Connection, name: &str) -> String {
    let name = name.trim();
    if let Ok(Some(canonical)) = alias_lookup(conn, name) {
        return canonical;
    }
    let key = project_id::normalize_project_path(name);
    if key != name {
        if let Ok(Some(canonical)) = alias_lookup(conn, &key) {
            return canonical;
        }
    }
    name.to_string()
}

/// Write `alias -> canonical` unless the row already exists. Self-mappings are
/// skipped: a project that counts under itself needs no row, and one would show
/// up in the UI as "kept separate".
fn write_alias(conn: &Connection, alias: &str, canonical: &str) -> rusqlite::Result<usize> {
    if alias.is_empty() || canonical.is_empty() || alias == canonical {
        return Ok(0);
    }
    conn.prepare_cached(
        "INSERT INTO project_alias(alias, canonical) VALUES(?1, ?2) ON CONFLICT(alias) DO NOTHING",
    )?
    .execute(params![alias, canonical])
}

/// Write `alias -> canonical` even if a different mapping exists — used by pins and
/// by ignore rules, which are explicit instructions rather than guesses.
fn force_alias(conn: &Connection, alias: &str, canonical: &str) -> rusqlite::Result<usize> {
    if alias.is_empty() || canonical.is_empty() {
        return Ok(0);
    }
    conn.prepare_cached(
        "INSERT INTO project_alias(alias, canonical) VALUES(?1, ?2)
         ON CONFLICT(alias) DO UPDATE SET canonical = excluded.canonical
         WHERE project_alias.canonical <> excluded.canonical",
    )?
    .execute(params![alias, canonical])
}

/// Write the same mapping for every spelling of one folder.
fn write_keys(conn: &Connection, keys: &[String], canonical: &str) -> rusqlite::Result<usize> {
    let mut n = 0;
    for key in keys {
        n += write_alias(conn, key, canonical)?;
    }
    Ok(n)
}

/// Force the same mapping for every spelling of one folder.
fn force_keys(conn: &Connection, keys: &[String], canonical: &str) -> rusqlite::Result<usize> {
    let mut n = 0;
    for key in keys {
        n += force_alias(conn, key, canonical)?;
    }
    Ok(n)
}

/// Fold `folder` into its project.
///
/// The ladder, in order: a recorded decision, the repository's stable identity
/// (the same remote or the same `.git` on disk, however the folder moved), an
/// ignore rule, the nearest repository root, and finally the folder itself.
/// Runs on the caller's connection so ingest can fold inside its own transaction.
fn fold_project_alias(conn: &Connection, folder: &str) -> rusqlite::Result<usize> {
    let ignore_rules = load_ignore_rules(conn)?;
    fold_project_alias_with(conn, folder, &ignore_rules, &project_id::home_dir())
}

fn fold_project_alias_with(
    conn: &Connection,
    folder: &str,
    ignore_rules: &[String],
    home: &Path,
) -> rusqlite::Result<usize> {
    // Fast path for already-ignored folders: `record_identity` is a no-op for
    // `"unknown"`, so avoid walking the filesystem for `.git` metadata.
    let direct_recorded = alias_lookup(conn, folder)?;
    if direct_recorded.as_deref() == Some("unknown") {
        let alias_key = project_id::normalize_project_path(folder);
        if !alias_key.is_empty() && alias_key != folder {
            write_alias(conn, &alias_key, "unknown")?;
        }
        return Ok(0);
    }

    let repo = project_id::inspect(folder);
    // Rows are keyed by what `usage_event.project` actually stores, so the join
    // matches; the normalised spelling is written alongside it when it differs.
    let mut keys: Vec<String> = vec![folder.to_string()];
    if !repo.alias_key.is_empty() && repo.alias_key != folder {
        keys.push(repo.alias_key.clone());
    }

    // 1. A decision once recorded (by hand or by an earlier pass) is never
    //    recomputed. Look it up by the exact string the harness wrote, then by the
    //    normalised key, self-healing rows written before normalisation.
    let recorded = direct_recorded.or({
        if repo.alias_key != folder {
            alias_lookup(conn, &repo.alias_key)?
        } else {
            None
        }
    });
    if let Some(canonical) = recorded {
        write_keys(conn, &keys, &canonical)?;
        record_identity(conn, &repo, &canonical)?;
        return Ok(0);
    }

    let key = repo.alias_key.clone();

    // 2. Stable identity. When the project's old home is gone and the repository is
    //    here now, the project follows the live path so its history, color and stack
    //    move with it; a still-existing home wins, so parallel checkouts stay put
    //    instead of flipping back and forth.
    if let Some((reason, canonical)) = identity_match(conn, &repo)? {
        if let Some(root) = repo.root.as_deref() {
            if root != canonical && Path::new(root).is_dir() && !Path::new(&canonical).is_dir() {
                let n = repoint_project(conn, folder, &canonical, root, &reason)?;
                let n = n + write_keys(conn, &keys, root)?;
                record_identity(conn, &repo, root)?;
                return Ok(n);
            }
        }
        if key == canonical && folder == canonical {
            record_identity(conn, &repo, &canonical)?;
            return Ok(0);
        }
        let n = write_keys(conn, &keys, &canonical)?;
        if n > 0 {
            record_auto_link(conn, folder, None, &canonical, &reason)?;
        }
        record_identity(conn, &repo, &canonical)?;
        return Ok(n);
    }

    // 3. Folders the ignore list covers count as Unknown: the usage is kept, it just
    //    is not a project. Matched against the resolved target, so a scratch
    //    repository inside a temp tree is caught by the temp tree's rule.
    let target = repo.root.as_deref().unwrap_or(&key);
    if project_id::ignore_matches(ignore_rules, target, home) {
        return force_keys(conn, &keys, "unknown");
    }

    // 4. Inside a repository: count under its root, which is already the main
    //    checkout when the folder is a linked worktree.
    if let Some(root) = repo.root.as_deref() {
        let canonical = match alias_lookup(conn, root)? {
            Some(canonical) => canonical,
            None => root.to_string(),
        };
        record_identity(conn, &repo, &canonical)?;
        if root == key && folder == key {
            return Ok(0);
        }
        return write_keys(conn, &keys, &canonical);
    }

    // 5. Nothing above it: the folder is its own project. Harnesses on Windows
    //    spell one folder several ways (`c:\x`, `C:/x`), so there it goes by one.
    if cfg!(windows) {
        return write_alias(conn, folder, &key);
    }
    Ok(0)
}

/// Identity of `repo` from the `project_identity` table, strongest signal first.
fn identity_match(conn: &Connection, repo: &Repo) -> rusqlite::Result<Option<(String, String)>> {
    let mut stmt = conn.prepare_cached("SELECT canonical FROM project_identity WHERE kind=?1 AND value=?2")?;
    for (kind, value) in repo.identities() {
        let found = stmt.query_row(params![kind, value], |r| r.get::<_, String>(0)).optional()?;
        if let Some(canonical) = found {
            let reason = if repo.worktree { "worktree" } else { kind };
            return Ok(Some((reason.to_string(), canonical)));
        }
    }
    Ok(None)
}

/// Remember that `canonical` is this repository, so a later move can be recognised.
/// A conflict is only settled in favour of a live location over a dead one: two live
/// checkouts of one remote stay grouped under the project that already owns it.
fn record_identity(conn: &Connection, repo: &Repo, canonical: &str) -> rusqlite::Result<()> {
    let identities = repo.identities();
    if identities.is_empty() || canonical.is_empty() || canonical == "unknown" {
        return Ok(());
    }
    let now = now_ms();
    let mut sel = conn.prepare_cached("SELECT canonical, seen_ts FROM project_identity WHERE kind=?1 AND value=?2")?;
    for (kind, value) in identities {
        let existing = sel
            .query_row(params![kind, value], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .optional()?;
        match existing {
            None => {
                conn.prepare_cached(
                    "INSERT INTO project_identity(kind, value, canonical, seen_ts) VALUES(?1,?2,?3,?4)",
                )?
                .execute(params![kind, value, canonical, now])?;
            }
            Some((current, seen_ts)) if current == canonical => {
                // Freshness, not a heartbeat: every ingest pass folds the same
                // folders, and rewriting these rows each time buys nothing.
                if seen_ts < now - 3_600_000 {
                    conn.prepare_cached(
                        "UPDATE project_identity SET seen_ts=?1 WHERE kind=?2 AND value=?3",
                    )?
                    .execute(params![now, kind, value])?;
                }
            }
            Some((current, _)) => {
                if !Path::new(&current).is_dir() && Path::new(canonical).is_dir() {
                    conn.prepare_cached(
                        "UPDATE project_identity SET canonical=?1, seen_ts=?2 WHERE kind=?3 AND value=?4",
                    )?
                    .execute(params![canonical, now, kind, value])?;
                }
            }
        }
    }
    Ok(())
}

/// Write identities regardless of what they pointed at — an explicit "this folder
/// is its own project" has to win over an earlier automatic link.
fn record_identity_force(
    conn: &Connection,
    repo: &Repo,
    canonical: &str,
    kinds: &[&str],
) -> rusqlite::Result<()> {
    for (kind, value) in repo.identities() {
        if !kinds.contains(&kind) {
            continue;
        }
        conn.execute(
            "INSERT INTO project_identity(kind, value, canonical, seen_ts) VALUES(?1,?2,?3,?4)
             ON CONFLICT(kind, value) DO UPDATE SET canonical=excluded.canonical, seen_ts=excluded.seen_ts",
            params![kind, value, canonical, now_ms()],
        )?;
    }
    Ok(())
}

/// `project_alias`, `project_color` and `project_stack` rows a repoint is about to
/// change, kept as JSON so undo can put them back exactly.
#[derive(Default, serde::Deserialize, serde::Serialize)]
struct ProjectSnapshot {
    #[serde(default)]
    aliases: Vec<(String, String)>,
    #[serde(default)]
    colors: Vec<(String, String)>,
    #[serde(default)]
    stacks: Vec<(String, String, i64)>,
}

fn snapshot_projects(conn: &Connection, from: &str, to: &str) -> rusqlite::Result<String> {
    let mut snap = ProjectSnapshot::default();
    {
        let mut stmt = conn.prepare_cached(
            "SELECT alias, canonical FROM project_alias
             WHERE canonical IN (?1, ?2) OR alias IN (?1, ?2) ORDER BY alias",
        )?;
        snap.aliases = stmt
            .query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
    }
    {
        let mut stmt = conn.prepare_cached(
            "SELECT project, color FROM project_color WHERE project IN (?1, ?2) ORDER BY project",
        )?;
        snap.colors = stmt
            .query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
    }
    {
        let mut stmt = conn.prepare_cached(
            "SELECT project, tag, ord FROM project_stack WHERE project IN (?1, ?2) ORDER BY project, ord",
        )?;
        snap.stacks = stmt
            .query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(serde_json::to_string(&snap).unwrap_or_else(|_| "{}".to_string()))
}

/// Move a project from a path that no longer exists to the one that does now.
/// Every folder folded into the old canonical follows, pinned colors and stacks
/// are re-keyed, the repositories that named it now name the new path, and the
/// whole change is snapshotted so it can be undone.
fn repoint_project(
    conn: &Connection,
    folder: &str,
    from: &str,
    to: &str,
    reason: &str,
) -> rusqlite::Result<usize> {
    // Log first: the undo snapshot has to hold the rows as they were *before* this.
    record_auto_link(conn, folder, Some(from), to, reason)?;
    let mut n = conn.execute(
        "UPDATE project_alias SET canonical=?1 WHERE canonical=?2 AND alias<>?1",
        params![to, from],
    )?;
    // The old path keeps resolving, so a Project page open on it still works.
    write_alias(conn, from, to)?;
    conn.execute(
        "UPDATE project_identity SET canonical=?1, seen_ts=?2 WHERE canonical=?3",
        params![to, now_ms(), from],
    )?;
    remap_project_colors(conn)?;
    remap_project_stacks(conn)?;
    n += 1;
    Ok(n)
}

/// Append an entry to the automatic-link log, pruning to the newest 200.
fn record_auto_link(
    conn: &Connection,
    folder: &str,
    from: Option<&str>,
    to: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    let snapshot = match from {
        Some(from) => snapshot_projects(conn, from, to)?,
        None => "{}".to_string(),
    };
    conn.execute(
        "INSERT INTO project_auto_link(ts, folder, from_canonical, to_canonical, reason, snapshot, undone)
         VALUES(?1,?2,?3,?4,?5,?6,0)",
        params![now_ms(), folder, from, to, reason, snapshot],
    )?;
    conn.execute(
        "DELETE FROM project_auto_link WHERE id NOT IN
         (SELECT id FROM project_auto_link ORDER BY id DESC LIMIT 200)",
        [],
    )?;
    Ok(())
}

/// Rules that keep temp dirs, harness sandboxes and app data folders out of
/// Projects. Seeded once; the user can remove or add rules afterwards.
const DEFAULT_PROJECT_IGNORES: &[&str] = &[
    "~",
    "/private/tmp/",
    "/tmp/",
    "~/Library/Application Support/",
    "~/.zcode/workspace/",
    "~/Documents/Codex/",
];

/// Built-in ignores added after the first seed, with the generation that
/// introduced each. The seed above runs once, so rules that arrive later need
/// their own step — and are replayed by generation, never as a whole list: a
/// built-in the user deleted must not come back when a later release adds another.
const PROJECT_IGNORE_ADDITIONS: &[(i64, &str)] = &[
    // DeepSeek Harness keeps its own workspaces here; chats with no folder
    // chosen land in the default workspace under it.
    (2, "~/Documents/deepseek-harness/"),
    // macOS's per-user temp folders, where test runs and scripts land.
    (3, "/private/var/folders/"),
    (3, "/var/folders/"),
    // Windows keeps both its temp folder and app data here.
    #[cfg(windows)]
    (4, "~/AppData/"),
    // WorkBuddy opens a dated workspace folder here for a chat started
    // without a project.
    (5, "~/WorkBuddy AI/"),
];

fn seed_project_ignores(conn: &Connection) -> rusqlite::Result<()> {
    let seeded: Option<i64> = conn
        .query_row(
            "SELECT watermark FROM ingest_state WHERE source='project_ignore' AND path=''",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if seeded.unwrap_or(0) == 0 {
        for rule in DEFAULT_PROJECT_IGNORES {
            insert_builtin_ignore(conn, rule)?;
        }
        conn.execute(
            "INSERT INTO ingest_state(source, path, watermark, updated_at) VALUES('project_ignore','',1,strftime('%s','now'))
             ON CONFLICT(source, path) DO UPDATE SET watermark=1, updated_at=excluded.updated_at",
            [],
        )?;
    }
    let applied: i64 = conn
        .query_row(
            "SELECT watermark FROM ingest_state WHERE source='project_ignore_version' AND path=''",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let latest = PROJECT_IGNORE_ADDITIONS.iter().map(|(v, _)| *v).max().unwrap_or(0);
    if applied < latest {
        for (generation, rule) in PROJECT_IGNORE_ADDITIONS {
            if *generation > applied {
                insert_builtin_ignore(conn, rule)?;
            }
        }
        conn.execute(
            "INSERT INTO ingest_state(source, path, watermark, updated_at) VALUES('project_ignore_version','',?1,strftime('%s','now'))
             ON CONFLICT(source, path) DO UPDATE SET watermark=excluded.watermark, updated_at=excluded.updated_at",
            params![latest],
        )?;
    }
    Ok(())
}

fn insert_builtin_ignore(conn: &Connection, rule: &str) -> rusqlite::Result<()> {
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO project_ignore(prefix, builtin) VALUES(?1, 1)",
        params![rule],
    )?;
    if inserted > 0 {
        apply_ignore_rule(conn, rule)?;
    }
    Ok(())
}

/// Every spelling of a folder that an ignore rule has to touch: the recorded string,
/// its normalised key and the repository root it resolves to (an ignored project is
/// ignored whole, so a subfolder recorded later folds into the same bucket).
fn ignore_keys(repo: &Repo, path: &str) -> Vec<String> {
    let mut keys = vec![path.to_string()];
    if !repo.alias_key.is_empty() && repo.alias_key != *path {
        keys.push(repo.alias_key.clone());
    }
    if let Some(root) = repo.root.as_deref() {
        if !keys.iter().any(|k| k == root) {
            keys.push(root.to_string());
        }
    }
    keys
}

/// Rewrite already-recorded folders a rule covers to the shared 'unknown' bucket.
fn apply_ignore_rule(conn: &Connection, rule: &str) -> rusqlite::Result<usize> {
    let home = project_id::home_dir();
    let rules = vec![rule.to_string()];
    let paths: Vec<String> = {
        let mut stmt = conn.prepare_cached(
            USED_FOLDERS,
        )?;
        let paths = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        paths
    };
    let mut n = 0;
    for path in &paths {
        let repo = project_id::inspect(path);
        let target = repo.root.clone().unwrap_or_else(|| repo.alias_key.clone());
        if !project_id::ignore_matches(&rules, &target, &home) {
            continue;
        }
        n += force_keys(conn, &ignore_keys(&repo, path), "unknown")?;
    }
    Ok(n)
}

fn load_ignore_rules(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare_cached("SELECT prefix FROM project_ignore")?;
    let rules = stmt.query_map([], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rules)
}

/// Re-key pinned colors through the mapping table, so a color pinned on a folder
/// follows it into the project it counts under. `OR IGNORE` keeps one pin when
/// two pinned folders land on the same project.
fn remap_project_colors(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE OR IGNORE project_color
         SET project = (SELECT canonical FROM project_alias WHERE alias = project_color.project)
         WHERE project IN (SELECT alias FROM project_alias)",
        [],
    )
}

fn remap_project_stacks(conn: &Connection) -> rusqlite::Result<usize> {
    let n = conn.execute(
        "UPDATE OR IGNORE project_stack
         SET project = (SELECT canonical FROM project_alias WHERE alias = project_stack.project)
         WHERE project IN (SELECT alias FROM project_alias WHERE alias != canonical)",
        [],
    )?;
    conn.execute(
        "DELETE FROM project_stack
         WHERE project IN (SELECT alias FROM project_alias WHERE alias != canonical)",
        [],
    )?;
    Ok(n)
}

/// `#RRGGBB` → `#rrggbb`; anything else (short hex, names, rgba) → None.
fn normalize_hex(color: &str) -> Option<String> {
    let hex = color.trim().strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_ascii_lowercase()))
}

/// The project a recorded folder belongs to: the nearest enclosing repository
/// (the main checkout for a linked worktree), else the folder itself. The ladder
/// that decides what a folder *counts under* lives in `fold_project_alias`; this is
/// the filesystem half of it, re-exported so callers and tests keep one name.
#[cfg(test)]
pub use crate::project_id::resolve_project_root;

struct PooledConn {
    conn: Connection,
    data_version: i64,
}

/// Guard over the single write connection; publishes `total_changes()` on drop
/// so `Store::cache_key()` detects any mutation without querying SQLite.
pub struct WriterGuard<'a> {
    conn: MutexGuard<'a, Connection>,
    writer_changes: &'a AtomicU64,
}

impl Drop for WriterGuard<'_> {
    fn drop(&mut self) {
        self.writer_changes.store(self.conn.total_changes(), Ordering::Release);
    }
}

impl std::ops::Deref for WriterGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn
    }
}

/// A checked-out read connection, returned to the pool on drop.
pub struct PooledRead<'a> {
    conn: Option<PooledConn>,
    pool: &'a Mutex<Vec<PooledConn>>,
    ext_epoch: &'a AtomicU64,
    initial_changes: u64,
}

impl Drop for PooledRead<'_> {
    fn drop(&mut self) {
        if let Some(pc) = self.conn.take() {
            if pc.conn.total_changes() != self.initial_changes {
                self.ext_epoch.fetch_add(1, Ordering::AcqRel);
            }
            let mut pool = self.pool.lock().unwrap_or_else(|p| p.into_inner());
            if pool.len() < MAX_POOLED_READERS {
                pool.push(pc);
            }
        }
    }
}

impl std::ops::Deref for PooledRead<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn.as_ref().expect("connection present until drop").conn
    }
}

/// A connection to run read-only queries against. Deref's to `Connection`.
pub enum ReadConn<'a> {
    /// A pooled (or freshly opened) dedicated reader — file-backed stores.
    Pooled(PooledRead<'a>),
    /// The writer connection itself: in-memory stores have no second
    /// connection to hand out, and a failed reader open degrades to this.
    Writer(WriterGuard<'a>),
}

impl std::ops::Deref for ReadConn<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            ReadConn::Pooled(c) => c,
            ReadConn::Writer(c) => c,
        }
    }
}

/// The tables the user's own changes write to, with their keys.
const SETTINGS: [(&str, &[&str]); 9] = [
    ("model_alias", &["alias", "from_ts"]),
    ("hidden_model", &["name"]),
    ("suggestion_refused", &["kind", "name", "target"]),
    ("project_alias", &["alias"]),
    ("project_color", &["project"]),
    ("project_stack", &["project", "tag"]),
    ("project_identity", &["kind", "value"]),
    ("project_ignore", &["prefix"]),
    ("project_auto_link", &["id"]),
];

type Row = Vec<rusqlite::types::Value>;

/// Every row of the settings tables at one moment, a few hundred in all.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings(Vec<Vec<(Row, Row)>>);

/// The rows one change touched, as they were before it: (table, key, row).
#[derive(Debug, Clone, PartialEq)]
pub struct Undo(Vec<(usize, Row, Option<Row>)>);

impl Settings {
    fn read(conn: &Connection) -> rusqlite::Result<Self> {
        SETTINGS
            .iter()
            .map(|(table, keys)| {
                let mut stmt = conn.prepare_cached(&format!("SELECT {0}, * FROM {table} ORDER BY {0}", keys.join(", ")))?;
                let (k, n) = (keys.len(), stmt.column_count());
                let rows = stmt.query_map([], |r| {
                    let read = |range: std::ops::Range<usize>| range.map(|i| r.get(i)).collect::<rusqlite::Result<Row>>();
                    Ok((read(0..k)?, read(k..n)?))
                })?;
                rows.collect()
            })
            .collect::<rusqlite::Result<_>>()
            .map(Settings)
    }

    fn diff(&self, after: &Settings) -> Vec<(usize, Row, Option<Row>)> {
        let mut out = Vec::new();
        for (table, (was, now)) in self.0.iter().zip(&after.0).enumerate() {
            // Values have no order of their own; their debug form is one.
            let index = |rows: &'_ [(Row, Row)]| -> std::collections::HashMap<String, usize> {
                rows.iter().enumerate().map(|(i, (key, _))| (format!("{key:?}"), i)).collect()
            };
            let (in_was, in_now) = (index(was), index(now));
            for (key, row) in was {
                let same = in_now.get(&format!("{key:?}")).is_some_and(|&i| now[i].1 == *row);
                if !same {
                    out.push((table, key.clone(), Some(row.clone())));
                }
            }
            for (key, _) in now {
                if !in_was.contains_key(&format!("{key:?}")) {
                    out.push((table, key.clone(), None));
                }
            }
        }
        out
    }
}

fn read_model_names(conn: &Connection) -> rusqlite::Result<ModelNames> {
    let rows = conn
        .prepare_cached("SELECT alias, canonical, from_ts, until_ts FROM model_alias")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut names = ModelNames::new(rows);
    names.hidden = conn
        .prepare_cached("SELECT name FROM hidden_model")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    names.refused = conn
        .prepare_cached("SELECT name, target FROM suggestion_refused WHERE kind = 'model'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(names)
}

/// Write what changed between two sets of names. The one writer of
/// `model_alias`: stretches come out of `ModelNames` in order, so one raw
/// name's rows never overlap, which is what `MODEL_ALIAS_JOIN` relies on.
/// Time shown under the raw name itself has no row.
fn write_model_names(conn: &Connection, before: &ModelNames, after: &ModelNames) -> rusqlite::Result<()> {
    let was: std::collections::BTreeMap<_, _> = before.renamed().collect();
    let now: std::collections::BTreeMap<_, _> = after.renamed().collect();
    for raw in was.keys().chain(now.keys().filter(|raw| !was.contains_key(*raw))) {
        if was.get(raw) == now.get(raw) {
            continue;
        }
        conn.execute("DELETE FROM model_alias WHERE alias = ?1", [raw])?;
        for s in now.get(raw).into_iter().flatten().filter(|s| s.name != **raw) {
            conn.execute(
                "INSERT INTO model_alias(alias, canonical, from_ts, until_ts) VALUES(?1, ?2, ?3, ?4)",
                params![raw, s.name, s.from, s.until],
            )?;
        }
    }
    for name in before.hidden.difference(&after.hidden) {
        conn.execute("DELETE FROM hidden_model WHERE name = ?1", [name])?;
    }
    for name in after.hidden.difference(&before.hidden) {
        conn.execute("INSERT INTO hidden_model(name) VALUES(?1)", [name])?;
    }
    for (name, into) in after.refused.difference(&before.refused) {
        conn.execute("INSERT OR IGNORE INTO suggestion_refused(kind, name, target) VALUES('model', ?1, ?2)", [name, into])?;
    }
    Ok(())
}

/// What `raw` is shown as at `ts`, when it is renamed there.
fn shown_as(conn: &Connection, raw: &str, ts: i64) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached("SELECT canonical FROM model_alias WHERE alias = ?1 AND from_ts <= ?2 AND until_ts > ?2")?
        .query_row(params![raw, ts], |r| r.get(0))
        .optional()
}

/// The name a call is priced by: its own, or, when no list price covers that
/// (`beam:cloud`, a provider's private label), the model it is shown as.
fn priced_name(conn: &Connection, pricing: &Pricing, raw: Option<&str>, ts: i64) -> rusqlite::Result<Option<String>> {
    match raw {
        Some(raw) if !pricing.is_priced(raw) => Ok(shown_as(conn, raw, ts)?.or(Some(raw.to_string()))),
        raw => Ok(raw.map(String::from)),
    }
}

/// See `Store::price_unlisted`.
fn price_unlisted(conn: &Connection, pricing: &Pricing) -> rusqlite::Result<usize> {
    let raws: Vec<(i64, String)> = conn
        .prepare_cached(&format!("SELECT id, text FROM dict_model d WHERE text <> '' AND {USED_MODEL}"))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut aliases: std::collections::HashMap<String, Vec<(i64, i64, String)>> = std::collections::HashMap::new();
    {
        let mut stmt = conn.prepare_cached("SELECT alias, from_ts, until_ts, canonical FROM model_alias ORDER BY alias, from_ts")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?))
        })?;
        for row in rows {
            let (alias, from_ts, until_ts, canonical) = row?;
            aliases.entry(alias).or_default().push((from_ts, until_ts, canonical));
        }
    }
    let mut n = 0;
    let mut wrong: Vec<(i64, Option<f64>)> = Vec::new();
    for (id, raw) in raws.iter().filter(|(_, raw)| !pricing.is_priced(raw)) {
        let segs = aliases.get(raw.as_str());
        let any_priced_alias = segs.is_some_and(|s| s.iter().any(|(_, _, c)| pricing.is_priced(c)));
        if !any_priced_alias {
            // Neither the raw name nor any alias segment has a price, so every
            // call should have `cost_usd IS NULL`. Check the rollup first so
            // already-unpriced models skip scanning `event` entirely.
            let any_stale: bool = conn
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM usage_rollup WHERE model_ref = ?1 AND estimated = 0 AND priced = 1)
                         OR EXISTS(SELECT 1 FROM event WHERE model_ref = ?1 AND ts < 0 AND estimated = 0 AND cost_usd IS NOT NULL)",
                )?
                .query_row([id], |r| r.get(0))?;
            if any_stale {
                n += conn
                    .prepare_cached(
                        "UPDATE event SET cost_usd = NULL WHERE model_ref = ?1 AND estimated = 0 AND cost_usd IS NOT NULL",
                    )?
                    .execute([id])?;
            }
            continue;
        }
        let segs = segs.expect("checked above");
        wrong.clear();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT id, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        cache_write_1h_tokens, cost_usd FROM event WHERE model_ref = ?1 AND estimated = 0",
            )?;
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                let ts: i64 = r.get(1)?;
                let name = segs
                    .iter()
                    .find(|(from, until, _)| ts >= *from && ts < *until)
                    .map(|(_, _, c)| c.as_str());
                let stored: Option<f64> = r.get(7)?;
                let cost = pricing.cost_for(name, ts, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?);
                if cost != stored {
                    wrong.push((r.get(0)?, cost));
                }
            }
        }
        if !wrong.is_empty() {
            let mut upd = conn.prepare_cached("UPDATE event SET cost_usd = ?2 WHERE id = ?1")?;
            for &(event, cost) in &wrong {
                n += upd.execute(params![event, cost])?;
            }
        }
    }
    Ok(n)
}

/// The price list last fetched. A copy this build can't read counts as none.
fn read_price_list(conn: &Connection) -> Option<Prices> {
    Prices::parse(&read_price_row(conn, "list")?)
}

fn read_price_row(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM price_list WHERE key = ?1", [key], |r| r.get(0)).ok()
}

fn write_price_row(conn: &Connection, key: &str, value: Option<&str>) -> rusqlite::Result<()> {
    match value {
        Some(value) => conn.execute(
            "INSERT INTO price_list(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE value IS NOT excluded.value",
            [key, value],
        ),
        None => conn.execute("DELETE FROM price_list WHERE key = ?1", [key]),
    }
    .map(|_| ())
}

/// Databases from before dated aliases keyed `model_alias` on `alias` alone.
/// The primary key changes, so `ALTER TABLE` cannot do it: rebuild the table,
/// turning every existing rename into one all-time segment. Idempotent.
fn migrate_model_alias_segments(conn: &Connection) -> rusqlite::Result<()> {
    let migrated = conn
        .prepare("SELECT name FROM pragma_table_info('model_alias') WHERE name='from_ts'")?
        .exists([])?;
    if migrated {
        return Ok(());
    }
    conn.execute_batch(&format!(
        "BEGIN;
         CREATE TABLE model_alias_new (
             alias TEXT NOT NULL,
             canonical TEXT NOT NULL,
             from_ts INTEGER NOT NULL DEFAULT 0,
             until_ts INTEGER NOT NULL DEFAULT {ALIAS_OPEN_END},
             PRIMARY KEY(alias, from_ts)
         );
         INSERT INTO model_alias_new(alias, canonical, from_ts, until_ts)
             SELECT alias, canonical, 0, {ALIAS_OPEN_END} FROM model_alias;
         DROP TABLE model_alias;
         ALTER TABLE model_alias_new RENAME TO model_alias;
         COMMIT;"
    ))
}

/// Open an additional read connection to TokenTrail's own store. WAL mode is a
/// persistent property of the database file, so this reader never blocks the
/// writer and vice versa. Plain read-write flags on purpose: a read-only
/// connection cannot create a WAL's shared-memory index, and the `immutable=1`
/// fallback `open_readonly` uses for harness files would ignore the WAL and
/// read stale data.
fn open_reader(path: &Path) -> rusqlite::Result<PooledConn> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    tune(&conn)?;
    let data_version: i64 = conn.pragma_query_value(None, "data_version", |r| r.get(0))?;
    Ok(PooledConn { conn, data_version })
}

/// Open a harness-owned SQLite database strictly read-only.
pub fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_URI;
    let conn = match Connection::open_with_flags(path, flags) {
        Ok(c) => c,
        Err(_) => {
            Connection::open_with_flags(format!("file:{}?immutable=1", path.display()), flags)?
        }
    };
    // Harness databases can use 32 KiB pages (Antigravity), where SQLite's
    // default 2000-page cache would claim 64 MiB for a single sequential pass.
    let _ = conn.pragma_update(None, "cache_size", -CACHE_KIB);
    Ok(conn)
}

/// The stored rollup against one laid out afresh from the events.
#[cfg(test)]
pub(crate) fn assert_rollup_exact(store: &Store) {
    use rusqlite::types::Value;
    let conn = store.read_conn();
    let read = |sql: &str| -> Vec<Vec<Value>> {
        let mut st = conn.prepare(sql).unwrap();
        let n = st.column_count();
        st.query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect::<Result<Vec<_>, _>>())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let stored = read(&format!("SELECT * FROM usage_rollup ORDER BY {ROLLUP_KEY}"));
    let fresh = read(&format!("{ROLLUP_FRESH} ORDER BY 1, 2, 3, 4, 5, 6, 7, 8"));
    assert_eq!(stored.len(), fresh.len(), "buckets: {stored:?} vs {fresh:?}");
    for (s, f) in stored.iter().zip(&fresh) {
        for (a, b) in s.iter().zip(f) {
            match (a, b) {
                (Value::Real(a), Value::Real(b)) => assert!((a - b).abs() < 1e-9, "{s:?} vs {f:?}"),
                _ => assert_eq!(a, b, "{s:?} vs {f:?}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixtures' repositories live in the OS temp folder, which is ignored
    /// out of the box; lifting that rule, as a user could, makes them projects.
    fn test_store() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.ensure_project_aliases().unwrap();
        store.remove_project_ignore("/private/var/folders/").unwrap();
        store.remove_project_ignore("/var/folders/").unwrap();
        store.remove_project_ignore("~/AppData/").unwrap();
        store
    }

    fn segs(store: &Store, alias: &str) -> Vec<(i64, i64, String)> {
        store
            .get_model_aliases()
            .unwrap()
            .into_iter()
            .filter(|a| a.alias == alias)
            .map(|a| (a.from_ts, a.until_ts, a.canonical))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    #[test]
    fn split_keeps_earlier_name_and_remove_rejoins() {
        let store = test_store();
        store.rename_model("deepseek-flash", "V4.1").unwrap();
        store.split_model_alias("deepseek-flash", 1000, "V4.2").unwrap();
        assert_eq!(
            segs(&store, "deepseek-flash"),
            vec![(0, 1000, "V4.1".into()), (1000, ALIAS_OPEN_END, "V4.2".into())]
        );
        // A second split inside the open segment leaves the first cutover alone.
        store.split_model_alias("deepseek-flash", 2000, "V4.3").unwrap();
        assert_eq!(
            segs(&store, "deepseek-flash"),
            vec![
                (0, 1000, "V4.1".into()),
                (1000, 2000, "V4.2".into()),
                (2000, ALIAS_OPEN_END, "V4.3".into())
            ]
        );
        // Splitting at an existing boundary relabels that segment.
        store.split_model_alias("deepseek-flash", 2000, "V4.2").unwrap();
        assert_eq!(
            segs(&store, "deepseek-flash"),
            vec![(0, 1000, "V4.1".into()), (1000, ALIAS_OPEN_END, "V4.2".into())]
        );
        store.change_names(&NameChange::Unsplit { raw: "deepseek-flash".into(), at: 1000 }).unwrap();
        assert_eq!(segs(&store, "deepseek-flash"), vec![(0, ALIAS_OPEN_END, "V4.1".into())]);
        assert!(store.change_names(&NameChange::Unsplit { raw: "deepseek-flash".into(), at: 1000 }).is_err());
    }

    #[test]
    fn split_without_rename_leaves_earlier_history_raw() {
        let store = test_store();
        store.split_model_alias("deepseek-flash", 1000, "V4.2").unwrap();
        assert_eq!(segs(&store, "deepseek-flash"), vec![(1000, ALIAS_OPEN_END, "V4.2".into())]);
        // Renaming what still shows as the raw name fills only that gap.
        store.rename_model("deepseek-flash", "V4.1").unwrap();
        assert_eq!(
            segs(&store, "deepseek-flash"),
            vec![(0, 1000, "V4.1".into()), (1000, ALIAS_OPEN_END, "V4.2".into())]
        );
        // Splitting at the start hands that range back to the raw name.
        store.split_model_alias("deepseek-flash", 0, "deepseek-flash").unwrap();
        assert_eq!(segs(&store, "deepseek-flash"), vec![(1000, ALIAS_OPEN_END, "V4.2".into())]);
        // Splitting back to the raw name truncates without a new row.
        store.split_model_alias("deepseek-flash", 1500, "deepseek-flash").unwrap();
        assert_eq!(segs(&store, "deepseek-flash"), vec![(1000, 1500, "V4.2".into())]);
    }

    #[test]
    fn renaming_display_name_touches_only_its_segments() {
        let store = test_store();
        store.rename_model("deepseek-flash", "V4.1").unwrap();
        store.split_model_alias("deepseek-flash", 1000, "V4.2").unwrap();
        store.rename_model("V4.1", "DeepSeek V4.1 Flash").unwrap();
        assert_eq!(
            segs(&store, "deepseek-flash"),
            vec![(0, 1000, "DeepSeek V4.1 Flash".into()), (1000, ALIAS_OPEN_END, "V4.2".into())]
        );
        // Merging into the floating raw name keeps its dated segments.
        store
            .merge_models(&["deepseek-flash".into(), "deepseek-v4.2-flash".into()], "deepseek-flash")
            .unwrap();
        assert_eq!(segs(&store, "deepseek-flash").len(), 2);
        assert_eq!(
            segs(&store, "deepseek-v4.2-flash"),
            vec![(0, ALIAS_OPEN_END, "deepseek-flash".into())]
        );
    }

    /// A name with no list price takes the price of the model it is shown as,
    /// at ingest and when the merge comes later; undo takes it back.
    #[test]
    fn unlisted_names_are_priced_as_shown_and_undo_restores_both() {
        let store = test_store();
        let call = |id: &str, model: &str| UsageEvent { model: Some(model.into()), input_tokens: 1_000_000, ..ev(id, None) };
        let cost = |id: &str| -> Option<f64> {
            store
                .read_conn()
                .query_row("SELECT cost_usd FROM usage_event WHERE source_event_id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        store.insert_events(&[call("a", "nobody-knows:cloud"), call("b", "claude-opus-5")]).unwrap();
        assert!(cost("a").is_none() && cost("b").is_some());
        store.change_names(&NameChange::Hide { name: "other".into() }).unwrap();

        let before = store.settings().unwrap();
        store.merge_models(&["nobody-knows:cloud".into(), "claude-opus-5".into()], "claude-opus-5").unwrap();
        let undo = store.changed_since(&before).unwrap();
        assert_eq!(cost("a"), cost("b"));
        store.insert_events(&[call("c", "nobody-knows:cloud")]).unwrap();
        assert_eq!(cost("c"), cost("b"), "a later call is priced the same way");
        assert_rollup_exact(&store);
        assert_eq!(store.price_unlisted().unwrap(), 0, "nothing left to correct");

        // Something else changed since: undo leaves it alone.
        store.change_names(&NameChange::Hide { name: "later".into() }).unwrap();
        store.undo(&undo).unwrap();
        assert!(store.get_model_aliases().unwrap().is_empty());
        assert!(cost("a").is_none() && cost("c").is_none() && cost("b").is_some());
        assert_eq!(store.get_hidden_models().unwrap(), ["later", "other"]);
        assert_rollup_exact(&store);
    }

    #[test]
    fn open_migrates_single_key_model_alias() {
        let dir = tmp_dir("alias-migrate");
        let path = dir.join("usage.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE model_alias (alias TEXT PRIMARY KEY, canonical TEXT NOT NULL);
                 INSERT INTO model_alias VALUES ('glm-5.3', 'GLM-5.3');",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(segs(&store, "glm-5.3"), vec![(0, ALIAS_OPEN_END, "GLM-5.3".into())]);
        store.split_model_alias("glm-5.3", 5, "GLM-5.4").unwrap();
        drop(store);
        // Reopening is a no-op for an already migrated table.
        let store = Store::open(&path).unwrap();
        assert_eq!(segs(&store, "glm-5.3").len(), 2);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_round_trip() {
        let store = test_store();
        store
            .merge_models(&["GLM-5.3".into(), "glm-5.3".into()], "GLM-5.3")
            .unwrap();
        let aliases = store.get_model_aliases().unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(
            aliases[0],
            ModelAlias {
                alias: "glm-5.3".into(),
                canonical: "GLM-5.3".into(),
                from_ts: 0,
                until_ts: ALIAS_OPEN_END,
            }
        );

        store.change_names(&NameChange::Separate { raw: "glm-5.3".into() }).unwrap();
        assert!(store.get_model_aliases().unwrap().is_empty());
    }

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let dir = crate::collectors::test_root().join(format!("tt-repo-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        project_id::canonicalize(&dir).unwrap()
    }

    fn ev(id: &str, project: Option<&str>) -> UsageEvent {
        UsageEvent {
            source: Source::Zcode,
            source_event_id: id.to_string(),
            ts: 1_700_000_000_000,
            session_id: None,
            project: project.map(String::from),
            provider: None,
            provider_name: None,
            model: Some("gpt-5".to_string()),
            input_tokens: 1,
            output_tokens: 1,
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
        }
    }

    /// "Never derive a cost from an estimated row" holds at ingest, not only
    /// after the startup repair.
    #[test]
    fn estimated_rows_are_never_priced_on_ingest() {
        let store = test_store();
        let mut est = ev("est", None);
        est.estimated = true;
        let mut batched = est.clone();
        batched.source_event_id = "est-batch".into();
        store.insert_events(&[est, ev("measured", None)]).unwrap();
        store
            .ingest(|b| {
                b.push(batched);
                Ok(())
            })
            .unwrap();
        let priced: Vec<(String, bool)> = store
            .read_conn()
            .prepare("SELECT source_event_id, cost_usd IS NOT NULL FROM usage_event ORDER BY source_event_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            priced,
            vec![("est".into(), false), ("est-batch".into(), false), ("measured".into(), true)]
        );
    }

    /// A harness that writes one call on several lines is one upsert, holding
    /// the last line's values: what the last of several upserts left before.
    #[test]
    fn a_batch_keeps_the_last_copy_of_a_call() {
        let store = test_store();
        let first = ev("call", None);
        let mut last = ev("call", None);
        last.ts += 2_000;
        last.output_tokens = 40;
        let n = store
            .ingest(|b| {
                b.push(first);
                b.push(ev("other", None));
                b.push(last);
                Ok(())
            })
            .unwrap();
        assert_eq!(n, 2);
        let (ts, out): (i64, i64) = store
            .read_conn()
            .query_row("SELECT ts, output_tokens FROM usage_event WHERE source_event_id = 'call'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((ts, out), (1_700_000_002_000, 40));
    }

    /// The ledger's and the transcript's copies of one WackChatter generation in
    /// one batch are both weighed: the measured ledger row keeps its values, and
    /// the transcript still records its library membership.
    #[test]
    fn a_batch_lets_the_ledger_outrank_the_transcript() {
        let store = test_store();
        let mut ledger = ev("gen-1", None);
        ledger.source = Source::WackChatter;
        ledger.input_tokens = 8421;
        let mut transcript = ledger.clone();
        transcript.input_tokens = 8000;
        transcript.estimated = true;
        store
            .ingest(|b| {
                b.push_with_context(ledger, WackContext { rank: 2, ..Default::default() });
                b.push_with_context(
                    transcript,
                    WackContext { rank: 1, library_id: Some("lib".into()), ..Default::default() },
                );
                Ok(())
            })
            .unwrap();
        let conn = store.read_conn();
        let (input, estimated): (i64, bool) = conn
            .query_row("SELECT input_tokens, estimated FROM usage_event WHERE source_event_id = 'gen-1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((input, estimated), (8421, false));
        let member: i64 = conn
            .query_row("SELECT COUNT(*) FROM wackchatter_membership WHERE event_id = 'gen-1' AND library_id = 'lib'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(member, 1);
    }

    /// A whole-history pass drops the rollup triggers, writes in one transaction
    /// and lays the rollup out once: it must come out exact, with the triggers,
    /// the cursors and the page cache all back where they belong. A pass that
    /// fails still stores what it pushed.
    #[test]
    fn a_bulk_pass_lays_the_rollup_out_exactly() {
        let dir = crate::collectors::test_home("bulk-pass");
        let store = Store::open(&dir.join("usage.db")).unwrap();
        store.insert_events(&[ev("before", Some("/p/a"))]).unwrap();
        let generation = store.generation();
        let n = store
            .ingest(|b| {
                for i in 0..60_000i64 {
                    let mut e = ev(&format!("bulk-{i}"), Some(["/p/a", "/p/b", "/p/c"][(i % 3) as usize]));
                    e.ts = 1_700_000_000_000 + i * 97_000;
                    e.model = Some(["gpt-5", "claude-opus-5", "gemini-4"][(i % 7 % 3) as usize].into());
                    e.input_tokens = i % 500;
                    b.push(e);
                    b.flush_if_full().map_err(|e| e.to_string())?;
                }
                b.set_offset("zcode", "file", 99).map_err(|e| e.to_string())?;
                Ok(())
            })
            .unwrap();
        assert_eq!(n, 60_000);
        assert!(store.generation() != generation);
        assert_rollup_exact(&store);
        assert_eq!(store.get_offset("zcode", "file"), Some(99));
        let trigger = format!("usage_rollup_v{ROLLUP_VERSION}_insert");
        let has_trigger = store
            .writer()
            .prepare("SELECT 1 FROM sqlite_master WHERE type = 'trigger' AND name = ?1")
            .unwrap()
            .exists([trigger])
            .unwrap();
        assert!(has_trigger, "triggers are back after the pass");
        let cache: i64 = store.writer().pragma_query_value(None, "cache_size", |r| r.get(0)).unwrap();
        assert_eq!(cache, -CACHE_KIB);
        // A later ordinary write still keeps the rollup exact through the triggers.
        store.insert_events(&[ev("after", Some("/p/b"))]).unwrap();
        assert_rollup_exact(&store);

        let failed = store.ingest(|b| {
            b.push(ev("pushed-then-failed", None));
            Err("harness file vanished".into())
        });
        assert_eq!(failed.unwrap_err(), "harness file vanished");
        let kept: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event WHERE source_event_id = 'pushed-then-failed'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 1);
    }

    /// One snapshot, checked before it replaces the last, rewritten weekly. A
    /// copy that cannot be made never touches the last good one.
    #[test]
    fn a_weekly_snapshot_is_checked_and_replaced_whole() {
        let dir = crate::collectors::test_home("snapshot");
        let store = Store::open(&dir.join("tokentrail2.db")).unwrap();
        let dest = dir.join("tokentrail2-backup.db");
        assert_eq!(store.snapshot_path(), Some(dest.clone()));
        let rows = |p: &Path| -> i64 {
            let c = Connection::open_with_flags(p, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
            c.query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0)).unwrap()
        };
        let (t0, day) = (1_800_000_000, 86_400);
        store.insert_events(&[ev("a", None)]).unwrap();
        assert!(store.snapshot_if_due(t0).unwrap());
        assert_eq!(rows(&dest), 1);
        store.insert_events(&[ev("b", None)]).unwrap();
        assert!(!store.snapshot_if_due(t0 + 6 * day).unwrap());
        assert_eq!(rows(&dest), 1);
        assert!(store.snapshot_if_due(t0 + 7 * day).unwrap());
        assert_eq!(rows(&dest), 2);
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.contains("backup"))
            .collect();
        files.sort();
        assert_eq!(files, vec!["tokentrail2-backup.db"]);

        // The copy's target is blocked: the snapshot fails and the old one stays.
        let tmp = dest.with_extension("db.tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        store.insert_events(&[ev("c", None)]).unwrap();
        assert!(store.snapshot_if_due(t0 + 14 * day).is_err());
        assert_eq!(rows(&dest), 2);
        assert_eq!(store.get_watermark("backup_at"), t0 + 7 * day);
        std::fs::remove_dir_all(&tmp).unwrap();

        assert_eq!(test_store().snapshot_if_due(t0), Ok(false));
    }

    #[test]
    fn resolve_project_root_folds_subfolders_to_nearest_git_root() {
        let repo = tmp_dir("root");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let deep = repo.join("node_modules/pkg/dist/core");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(
            resolve_project_root(&deep.to_string_lossy()),
            repo.to_string_lossy()
        );

        // a nested repository stays its own project
        let inner = repo.join("vendor").join("inner");
        std::fs::create_dir_all(inner.join(".git")).unwrap();
        std::fs::create_dir_all(inner.join("src")).unwrap();
        assert_eq!(
            resolve_project_root(&inner.join("src").to_string_lossy()),
            inner.to_string_lossy()
        );

        // deleted deep folders still land on the repository above them
        assert_eq!(
            resolve_project_root(&repo.join("gone/long/ago").to_string_lossy()),
            repo.to_string_lossy()
        );

        // outside any repository: unchanged
        let loose = tmp_dir("loose");
        let scripts = loose.join("notes").join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        assert_eq!(
            resolve_project_root(&scripts.to_string_lossy()),
            scripts.to_string_lossy()
        );

        // synthetic non-path names are never rewritten
        assert_eq!(
            resolve_project_root("WackChatter · Lyra"),
            "WackChatter · Lyra"
        );
    }

    #[test]
    fn project_folders_fold_and_decisions_stay_sticky() {
        let store = test_store();
        let repo = tmp_dir("sticky");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let sub = repo.join("worker").join("src");
        std::fs::create_dir_all(&sub).unwrap();
        let sub_s = sub.to_string_lossy().to_string();
        let repo_s = repo.to_string_lossy().to_string();

        store.insert_events(&[ev("1", Some(&sub_s))]).unwrap();
        // ingest folds the subfolder into its repository immediately
        assert_eq!(store.project_canonical(&sub_s), repo_s);

        // a decision made by hand is never recomputed away
        store.unmerge_projects(&[sub_s.clone()]).unwrap();
        store.ensure_project_aliases().unwrap();
        store.insert_events(&[ev("2", Some(&sub_s))]).unwrap();
        assert_eq!(store.project_canonical(&sub_s), sub_s);

        // handing it back to automatic folding restores the repository grouping
        store.regroup_projects(&[sub_s.clone()]).unwrap();
        assert_eq!(store.project_canonical(&sub_s), repo_s);
    }

    #[test]
    fn merged_projects_stay_flat() {
        let store = test_store();
        store
            .merge_projects(&["/a".into(), "/b".into()], "/a")
            .unwrap();
        assert_eq!(store.project_canonical("/b"), "/a");

        // absorbing a project carries its folded folders along, no chains
        store
            .merge_projects(&["/a".into(), "/c".into()], "/c")
            .unwrap();
        assert_eq!(store.project_canonical("/a"), "/c");
        assert_eq!(store.project_canonical("/b"), "/c");

        // the unknown bucket is not a project and cannot be merged
        assert!(store
            .merge_projects(&["/c".into(), "unknown".into()], "/c")
            .is_err());

        store.unmerge_projects(&["/b".into()]).unwrap();
        assert_eq!(store.project_canonical("/b"), "/b");
    }

    #[test]
    fn project_colors_follow_merged_folders() {
        let store = test_store();
        store.set_project_color("/repo/sub", "#FF0000").unwrap();
        store
            .merge_projects(&["/repo/sub".into(), "/repo".into()], "/repo")
            .unwrap();
        assert_eq!(
            store.get_project_colors().unwrap(),
            vec![ProjectColor {
                project: "/repo".into(),
                color: "#ff0000".into()
            }]
        );
    }

    #[test]
    fn merge_repoints_existing_aliases() {
        let store = test_store();
        // A and B become group "B", then that group is merged under "C":
        // A -> B must follow the group and become A -> C (no chains).
        store.merge_models(&["A".into(), "B".into()], "B").unwrap();
        store.merge_models(&["B".into(), "C".into()], "C").unwrap();
        let mut map: std::collections::HashMap<String, String> = store
            .get_model_aliases()
            .unwrap()
            .into_iter()
            .map(|a| (a.alias, a.canonical))
            .collect();
        assert_eq!(map.remove("A"), Some("C".into()));
        assert_eq!(map.remove("B"), Some("C".into()));
        assert!(map.is_empty());
    }

    #[test]
    fn merge_validates_input() {
        let store = test_store();
        // need at least two names
        assert!(store.merge_models(&["A".into()], "A").is_err());
        // canonical must be one of the names
        assert!(store.merge_models(&["A".into(), "B".into()], "C").is_err());
    }

    #[test]
    fn merge_is_idempotent() {
        let store = test_store();
        store.merge_models(&["A".into(), "B".into()], "A").unwrap();
        store.merge_models(&["A".into(), "B".into()], "A").unwrap();
        let aliases = store.get_model_aliases().unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].alias, "B");
    }

    #[test]
    fn remove_single_alias() {
        let store = test_store();
        store
            .merge_models(&["A".into(), "B".into(), "C".into()], "A")
            .unwrap();
        store.change_names(&NameChange::Separate { raw: "B".into() }).unwrap();
        let aliases = store.get_model_aliases().unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].alias, "C");
        assert_eq!(aliases[0].canonical, "A");
    }

    #[test]
    fn hide_round_trip() {
        let store = test_store();
        assert!(store.get_hidden_models().unwrap().is_empty());

        store.hide_models(&["codex-auto-review".into()]).unwrap();
        assert_eq!(
            store.get_hidden_models().unwrap(),
            vec!["codex-auto-review"]
        );

        // Re-hiding is a no-op, and multiple names are kept sorted.
        store
            .hide_models(&["codex-auto-review".into(), "gpt-5".into()])
            .unwrap();
        assert_eq!(
            store.get_hidden_models().unwrap(),
            vec!["codex-auto-review", "gpt-5"]
        );

        store.unhide_model("codex-auto-review").unwrap();
        assert_eq!(store.get_hidden_models().unwrap(), vec!["gpt-5"]);
    }

    #[test]
    fn project_color_round_trip() {
        let store = test_store();
        assert!(store.get_project_colors().unwrap().is_empty());

        store.set_project_color("/code/beta", "#FF4D00").unwrap();
        store.set_project_color("/code/alpha", "#00c2c2").unwrap();
        // stored lowercase, listed by project
        assert_eq!(
            store.get_project_colors().unwrap(),
            vec![
                ProjectColor {
                    project: "/code/alpha".into(),
                    color: "#00c2c2".into()
                },
                ProjectColor {
                    project: "/code/beta".into(),
                    color: "#ff4d00".into()
                },
            ]
        );

        // setting again overwrites rather than adding a second row
        store.set_project_color("/code/beta", "#7c5cff").unwrap();
        let colors = store.get_project_colors().unwrap();
        assert_eq!(colors.len(), 2);
        assert_eq!(colors[1].color, "#7c5cff");

        store.clear_project_color("/code/alpha").unwrap();
        assert_eq!(
            store.get_project_colors().unwrap(),
            vec![ProjectColor {
                project: "/code/beta".into(),
                color: "#7c5cff".into()
            }]
        );
    }

    #[test]
    fn project_color_validates_input() {
        let store = test_store();
        for bad in [
            "",
            "ff4d00",
            "#f40",
            "#ff4d0",
            "#ff4d00aa",
            "#gg4d00",
            "red",
            "rgba(0,0,0,1)",
        ] {
            assert!(
                store.set_project_color("/code/a", bad).is_err(),
                "accepted {bad:?}"
            );
        }
        assert!(store.set_project_color("unknown", "#ff4d00").is_err());
        assert!(store.set_project_color("  ", "#ff4d00").is_err());
        assert!(store.get_project_colors().unwrap().is_empty());
    }

    #[test]
    fn family_handovers_round_trip_and_modes() {
        let store = test_store();
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            StoredHandovers::default()
        );

        let rows = vec![
            StoredHandover {
                model: "claude-b".into(),
                date: "2026-02-01".into(),
            },
            StoredHandover {
                model: "claude-a".into(),
                date: "2026-01-01".into(),
            },
            // A duplicate model is written once.
            StoredHandover {
                model: "claude-a".into(),
                date: "2026-01-02".into(),
            },
        ];
        store.set_family_handovers("Claude", true, &rows).unwrap();
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            StoredHandovers {
                custom: true,
                rows: vec![
                    StoredHandover {
                        model: "claude-a".into(),
                        date: "2026-01-01".into()
                    },
                    StoredHandover {
                        model: "claude-b".into(),
                        date: "2026-02-01".into()
                    },
                ],
            }
        );

        // An intentionally empty manual list is still manual.
        store.set_family_handovers("Claude", true, &[]).unwrap();
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            StoredHandovers {
                custom: true,
                rows: Vec::new()
            }
        );

        // Back to automatic clears the list and the mode.
        store.set_family_handovers("Claude", false, &rows).unwrap();
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            StoredHandovers::default()
        );

        assert!(store
            .set_family_handovers(
                "Claude",
                true,
                &[StoredHandover {
                    model: "claude-a".into(),
                    date: "not-a-date".into(),
                }]
            )
            .is_err());
        assert!(store
            .set_family_handovers(
                "Claude",
                true,
                &[StoredHandover {
                    model: "  ".into(),
                    date: "2026-01-01".into(),
                }]
            )
            .is_err());
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            StoredHandovers::default()
        );
    }

    #[test]
    fn project_stack_round_trip() {
        let store = test_store();
        assert!(store.get_project_stacks().unwrap().is_empty());

        store
            .set_project_stack(
                "/code/beta",
                &[
                    "Tauri".into(),
                    "SvelteKit".into(),
                    "tauri".into(),
                    "  ".into(),
                    "Rust".into(),
                ],
            )
            .unwrap();
        store
            .set_project_stack("/code/alpha", &["Electron".into(), "React".into()])
            .unwrap();

        assert_eq!(
            store.get_project_stacks().unwrap(),
            vec![
                ProjectStack {
                    project: "/code/alpha".into(),
                    stack: vec!["Electron".into(), "React".into()],
                },
                ProjectStack {
                    project: "/code/beta".into(),
                    stack: vec!["Tauri".into(), "SvelteKit".into(), "Rust".into()],
                },
            ]
        );

        // Updating replaces the list in the new order
        store
            .set_project_stack("/code/beta", &["Rust".into(), "SQLite".into()])
            .unwrap();
        assert_eq!(
            store.get_project_stacks().unwrap()[1].stack,
            vec!["Rust".to_string(), "SQLite".to_string()]
        );

        // Empty list clears the project's stack
        store.set_project_stack("/code/alpha", &[]).unwrap();
        assert_eq!(
            store.get_project_stacks().unwrap(),
            vec![ProjectStack {
                project: "/code/beta".into(),
                stack: vec!["Rust".into(), "SQLite".into()],
            }]
        );
    }

    #[test]
    fn project_stack_validates_input() {
        let store = test_store();
        assert!(store
            .set_project_stack("unknown", &["Tauri".into()])
            .is_err());
        assert!(store.set_project_stack("   ", &["Tauri".into()]).is_err());
        assert!(store.get_project_stacks().unwrap().is_empty());
    }

    #[test]
    fn project_stacks_follow_merged_folders() {
        let store = test_store();
        store
            .set_project_stack("/repo/sub", &["Rust".into(), "Tauri".into()])
            .unwrap();
        store
            .set_project_stack("/repo", &["SvelteKit".into(), "Rust".into()])
            .unwrap();
        store
            .merge_projects(&["/repo/sub".into(), "/repo".into()], "/repo")
            .unwrap();
        assert_eq!(
            store.get_project_stacks().unwrap(),
            vec![ProjectStack {
                project: "/repo".into(),
                stack: vec!["SvelteKit".into(), "Rust".into(), "Tauri".into()],
            }]
        );
    }

    /// Collectors re-read overlapping windows every pass. An identical re-read must
    /// count zero and leave `generation` alone, or every 30-second sync would make
    /// the open page re-run all its queries for nothing.
    #[test]
    fn identical_reingest_is_not_a_change() {
        let store = test_store();
        let g0 = store.generation();
        assert_eq!(store.insert_events(&[ev("a", None), ev("b", None)]).unwrap(), 2);
        let g1 = store.generation();
        assert_ne!(g1, g0, "new events are a change");

        assert_eq!(store.insert_events(&[ev("a", None), ev("b", None)]).unwrap(), 0);
        assert_eq!(store.generation(), g1, "identical re-read is not a change");

        // A late-finalized count (ZCode) is a change, and only that row counts.
        let mut grown = ev("a", None);
        grown.output_tokens = 40;
        assert_eq!(store.insert_events(&[grown, ev("b", None)]).unwrap(), 1);
        let g2 = store.generation();
        assert_ne!(g2, g1);

        // NULL -> value and value -> NULL are changes too (IS NOT, not <>).
        let mut timed = ev("b", None);
        timed.duration_ms = Some(1200);
        assert_eq!(store.insert_events(&[timed]).unwrap(), 1);
        assert_eq!(store.insert_events(&[ev("b", None)]).unwrap(), 1);
        assert_ne!(store.generation(), g2);
        let duration: Option<i64> = store
            .read_conn()
            .query_row("SELECT duration_ms FROM usage_event WHERE source_event_id='b'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(duration, None);
    }

    /// WackChatter's bookkeeping is a change even when the event's numbers are not:
    /// the ledger outranking a transcript copy alters provenance, not the row.
    #[test]
    fn wackchatter_provenance_upgrade_is_a_change_but_not_processed() {
        let store = test_store();
        let mut e = ev("gen-1", None);
        e.source = Source::WackChatter;
        let transcript = WackContext { rank: 1, library_id: Some("lib".into()), ..Default::default() };
        assert_eq!(store.insert_wackchatter(std::slice::from_ref(&e), &[transcript]).unwrap(), 1);

        let g = store.generation();
        let again = WackContext { rank: 1, library_id: Some("lib".into()), ..Default::default() };
        assert_eq!(store.insert_wackchatter(std::slice::from_ref(&e), &[again]).unwrap(), 0);
        assert_eq!(store.generation(), g, "same event, same rank: nothing changed");

        let ledger = WackContext { rank: 2, library_id: Some("lib".into()), ..Default::default() };
        assert_eq!(store.insert_wackchatter(std::slice::from_ref(&e), &[ledger]).unwrap(), 0);
        assert_ne!(store.generation(), g, "rank upgrade changes provenance");
        let rank: i64 = store
            .read_conn()
            .query_row("SELECT rank FROM wackchatter_provenance WHERE event_id='gen-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rank, 2);
    }


    /// Seed pre-fix shaped rows straight into a fresh file-backed store, drop
    /// the version watermark, reopen: the migration must normalize buckets,
    /// reprice and be invisible to a second open.
    fn seed_prefix_store(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tt-mig-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.db");
        {
            // TokenTrail 1's layout from before the accounting fix: no version watermark.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(crate::migrate::tt1::SCHEMA).unwrap();
            conn.execute_batch(
                "INSERT INTO usage_event (source, source_event_id, ts, input_tokens, output_tokens, reasoning_tokens,
                        cache_read_tokens, cache_write_tokens, model, cost_usd) VALUES
                 -- codex pre-fix: input 50 carried cached 10 + write 5 inside it
                 ('codex','c1',1000,50,20,NULL,10,5,'gpt-5',NULL),
                 -- zcode pre-fix: input 800 carried creation 300 + read 400
                 ('zcode','z1',1000,800,200,NULL,400,300,'deepseek-v4-flash',NULL),
                 -- opencode pre-fix: output 50 excluded reasoning 20
                 ('opencode','o1',1000,100,50,20,0,0,'claude-sonnet-4.5',NULL),
                 -- claude rows pre-fix: correct already, must not move
                 ('claude_code','cl1',1000,10,100,NULL,300,200,'claude-sonnet-4.5',NULL)",
            ).unwrap();
        }
        path
    }

    #[test]
    fn accounting_migration_normalizes_reprices_and_is_once_only() {
        let path = seed_prefix_store("norm");
        let store = Store::open(&path).unwrap();
        let rows: Vec<(String, i64, i64, i64, i64)> = store
            .read_conn()
            .prepare("SELECT source, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens FROM usage_event ORDER BY source")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("claude_code".to_string(), 10, 100, 300, 200), // untouched
                ("codex".to_string(), 35, 20, 10, 5),           // 50 - 10 - 5
                ("opencode".to_string(), 100, 70, 0, 0),        // output + reasoning
                ("zcode".to_string(), 100, 200, 400, 300),      // 800 - 400 - 300
            ]
        );
        // repriced: codex row cost is non-null and reflects the shrunk input
        let cost: f64 = store
            .read_conn()
            .query_row("SELECT cost_usd FROM usage_event WHERE source_event_id='c1'", [], |r| r.get(0))
            .unwrap();
        // gpt-5: 35*1.25 + 20*10 + 10*0.125 + 5*1.25 per million
        let expected = (35.0 * 1.25 + 20.0 * 10.0 + 10.0 * 0.125 + 5.0 * 1.25) / 1e6;
        assert!((cost - expected).abs() < 1e-12, "{cost} vs {expected}");
        // the rollup agrees with the events after the rebuild
        let (rolled, events): (i64, i64) = store
            .read_conn()
            .query_row(
                "SELECT (SELECT COALESCE(SUM(n),0) FROM usage_rollup), (SELECT COUNT(*) FROM usage_event WHERE ts >= 0)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(rolled, events);
        // cursors for re-readable sources were cleared
        let claude_rows: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM ingest_state WHERE source='claude_code'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(claude_rows, 0);
        // second open is a no-op: arithmetic would corrupt if it ran again
        drop(store);
        let store = Store::open(&path).unwrap();
        let input: i64 = store
            .read_conn()
            .query_row("SELECT input_tokens FROM usage_event WHERE source_event_id='c1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(input, 35);
        let output: i64 = store
            .read_conn()
            .query_row("SELECT output_tokens FROM usage_event WHERE source_event_id='o1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(output, 70);
        // TT2 leaves no full-size `.bak` beside the database: the transaction
        // protects the data, and an imported TT1 database keeps TT1's own file.
        assert!(!path.with_extension("db.pre-accounting-v1.bak").exists());
    }

    #[test]
    fn re_ingest_after_migration_upserts_in_place() {
        // A collector that re-reads the same normalized history must not move
        // row count or cost: identity was built from raw provider values.
        let path = seed_prefix_store("upsert");
        let store = Store::open(&path).unwrap();
        let before: i64 = store.read_conn().query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0)).unwrap();
        let e = UsageEvent {
            source: Source::Codex,
            source_event_id: "c1".into(),
            ts: 1000,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some("gpt-5".into()),
            input_tokens: 35, // normalized, as the fixed collector writes it
            output_tokens: 20,
            reasoning_tokens: None,
            cache_read_tokens: 10,
            cache_write_tokens: 5,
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
        assert_eq!(store.insert_events(&[e]).unwrap(), 0); // identical: no-op
        let after: i64 = store.read_conn().query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0)).unwrap();
        assert_eq!(before, after);
    }

    /// Verification hook for a copy of a real database: TT_MIGRATION_CHECK_DB
    /// pointing at a usage.db copy makes this test open it (running the
    /// migration for real) and assert the invariants the migration promises.
    /// Unset, it passes trivially.
    #[test]
    fn migration_invariants_on_real_database_copy() {
        let Ok(path) = std::env::var("TT_MIGRATION_CHECK_DB") else { return };
        // Sums before opening: the input side of codex/zcode/gemini must shrink
        // (cached input stops counting twice — that shrinkage is the fix), and
        // output must grow by exactly the reasoning folded into it.
        let before = {
            let conn = Connection::open_with_flags(
                Path::new(&path),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            conn.query_row(
                "SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0),
                        COALESCE(SUM(CASE WHEN source IN ('opencode','antigravity','gemini')
                                          THEN COALESCE(reasoning_tokens,0) ELSE 0 END),0)
                 FROM usage_event WHERE source IN ('codex','zcode','gemini','opencode','antigravity')",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
            )
            .unwrap()
        };
        let store = Store::open(Path::new(&path)).unwrap();
        let conn = store.read_conn();
        let after: (i64, i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0),
                        COALESCE(SUM(CASE WHEN source IN ('opencode','antigravity','gemini')
                                          THEN COALESCE(reasoning_tokens,0) ELSE 0 END),0)
                 FROM usage_event WHERE source IN ('codex','zcode','gemini','opencode','antigravity')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(after.0 < before.0, "cached input was not removed from input");
        // output grew by exactly the reasoning that was folded in
        assert_eq!(after.1, before.1 + before.2, "output fold mismatch");
        let (rolled, events): (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COALESCE(SUM(n),0) FROM usage_rollup), (SELECT COUNT(*) FROM usage_event WHERE ts >= 0)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(rolled, events);
        let version: i64 = conn
            .query_row("SELECT watermark FROM ingest_state WHERE source='accounting_version'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, ACCOUNTING_VERSION);
        // estimated rows are still unpriced
        let priced_estimates: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage_event WHERE estimated=1 AND cost_usd IS NOT NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(priced_estimates, 0);
    }

    #[test]
    fn reprice_all_recomputes_stored_costs() {
        let store = test_store();
        let e = UsageEvent {
            source: Source::Zcode,
            source_event_id: "r1".into(),
            ts: 0,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some("claude-sonnet-4.5".into()),
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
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
        store.insert_events(&[e]).unwrap();
        // Insert priced it at $18 (1M in + 1M out at $3/$15).
        let before: f64 = store
            .read_conn()
            .query_row("SELECT cost_usd FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert!((before - 18.0).abs() < 1e-9);

        // Sabotage the stored cost, then reprice_all restores it.
        store
            .read_conn()
            .execute("UPDATE usage_event SET cost_usd = 1.0", [])
            .unwrap();
        assert_eq!(store.reprice_all().unwrap(), 1);
        let after: f64 = store
            .read_conn()
            .query_row("SELECT cost_usd FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert!((after - 18.0).abs() < 1e-9);
    }

    #[test]
    fn a_fetched_list_prices_only_what_it_changes_and_is_kept() {
        use wackcore_catalog::prices::{Listed, Price, Rates};
        let path = tmp_dir("take-prices").join("usage.db");
        let store = Store::open(&path).unwrap();
        let first = store.pricing().list().captured + 1;
        let day = 86_400_000;
        let call = |id: &str, model: &str, ts: u64| {
            UsageEvent { model: Some(model.into()), ts: ts as i64, input_tokens: 1_000_000, output_tokens: 0, ..ev(id, None) }
        };
        let cost = |store: &Store, id: &str| -> Option<f64> {
            store.read_conn().query_row("SELECT cost_usd FROM usage_event WHERE source_event_id = ?1", [id], |r| r.get(0)).unwrap()
        };
        // What models.dev would send: today's price, and nothing of the past.
        let list = |captured: u64, input: f64| {
            let mut list = store.pricing().list().clone();
            list.captured = captured;
            let now = Price { rates: Rates { input, output: 1.0, ..Rates::default() }, long: vec![] };
            list.names.insert("nova-9".into(), Listed { now, ..Listed::default() });
            list
        };
        let writes = |store: &Store| store.writer().total_changes();
        store.insert_events(&[call("new", "nova-9", first), call("known", "claude-sonnet-4.5", first)]).unwrap();
        assert_eq!((cost(&store, "new"), cost(&store, "known")), (None, Some(3.0)));

        assert_eq!(store.take_prices(list(first, 2.0), Some("a")).unwrap(), 1);
        assert_eq!((cost(&store, "new"), cost(&store, "known")), (Some(2.0), Some(3.0)));
        assert_eq!(store.price_list_tag().as_deref(), Some("a"));

        // The same prices under a new tag: one row, and no page asks again.
        let (generation, written) = (store.generation(), writes(&store));
        assert_eq!(store.take_prices(list(first + day, 2.0), Some("b")).unwrap(), 0);
        assert_eq!((store.generation(), writes(&store)), (generation, written + 1));
        assert_eq!(store.take_prices(list(first + day, 2.0), Some("b")).unwrap(), 0);
        assert_eq!(writes(&store), written + 1, "nothing new to write");

        // Whose weights are open is kept too, and moves no price.
        let mut opened = list(first + day, 2.0);
        opened.weights.insert("nova-9".into(), true);
        assert_eq!(store.take_prices(opened, Some("b")).unwrap(), 0);
        assert_eq!((store.generation(), cost(&store, "new")), (generation, Some(2.0)));
        assert_eq!(Store::open(&path).unwrap().pricing().list().open_weights("nova-9"), Some(true));

        // A price that changes later leaves the calls before it alone.
        let later = first + 40 * day;
        assert_eq!(store.take_prices(list(later, 5.0), Some("c")).unwrap(), 0);
        store.insert_events(&[call("after", "nova-9", later)]).unwrap();
        assert_eq!((cost(&store, "new"), cost(&store, "after")), (Some(2.0), Some(5.0)));

        // Both prices are still there next time, and nothing is priced again.
        drop(store);
        let store = Store::open(&path).unwrap();
        let quote = store.pricing().quote("nova-9").unwrap();
        assert_eq!((quote.at(first as i64).rates.input, quote.now().rates.input), (2.0, 5.0));
        let written = writes(&store);
        assert_eq!((store.reprice_if_changed().unwrap(), store.price_unlisted().unwrap()), (0, 0));
        assert_eq!(writes(&store), written);
    }

    /// The reader pool and the writer are separate connections, so reads must
    /// run while batches commit — never failing with SQLITE_BUSY or starving.
    #[test]
    fn reads_run_concurrently_with_writes() {
        use std::sync::Arc;
        use std::time::Instant;

        let store = Arc::new(Store::open(&tmp_dir("concurrent").join("usage.db")).unwrap());
        let batch: Vec<UsageEvent> = (0..200).map(|i| ev(&format!("w{i}"), None)).collect();

        let reader_store = store.clone();
        let writer = std::thread::spawn(move || {
            for chunk in batch.chunks(50) {
                reader_store.insert_events(chunk).unwrap();
            }
        });

        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut reads = 0;
        while !writer.is_finished() {
            let conn = store.read_conn();
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
                .unwrap();
            let _ = n;
            reads += 1;
            assert!(Instant::now() < deadline, "reads starved while writes ran");
        }
        writer.join().unwrap();
        assert!(reads > 0, "no read completed during the writes");

        let conn = store.read_conn();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n as usize, 200);
    }

    #[test]
    fn rename_round_trip() {
        let store = test_store();
        // Rename raw model to custom name
        store
            .rename_model("deepseek-v4-flash:0731", "DeepSeek V4 Flash")
            .unwrap();
        let aliases = store.get_model_aliases().unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].alias, "deepseek-v4-flash:0731");
        assert_eq!(aliases[0].canonical, "DeepSeek V4 Flash");

        // Renaming what it is shown as updates the alias
        store
            .rename_model("DeepSeek V4 Flash", "DeepSeek Flash")
            .unwrap();
        assert_eq!(segs(&store, "deepseek-v4-flash:0731"), vec![(0, ALIAS_OPEN_END, "DeepSeek Flash".into())]);

        // Renaming back to itself (raw name) removes the alias
        store.rename_model("DeepSeek Flash", "deepseek-v4-flash:0731").unwrap();
        assert!(segs(&store, "deepseek-v4-flash:0731").is_empty());
    }

    #[test]
    fn get_raw_models_returns_distinct_models() {
        let store = test_store();
        let e1 = UsageEvent {
            source: Source::Zcode,
            source_event_id: "r1".into(),
            ts: 1000,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some("gpt-4o".into()),
            input_tokens: 100,
            output_tokens: 100,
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
        let e2 = UsageEvent {
            source: Source::Zcode,
            source_event_id: "r2".into(),
            ts: 2000,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some("gpt-4o-2024-08-06".into()),
            input_tokens: 100,
            output_tokens: 100,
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
        let e3 = UsageEvent {
            source: Source::Zcode,
            source_event_id: "r3".into(),
            ts: 3000,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some("gpt-4o".into()),
            input_tokens: 100,
            output_tokens: 100,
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
        let e4 = UsageEvent {
            source: Source::Zcode,
            source_event_id: "r4".into(),
            ts: 4000,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: None,
            input_tokens: 100,
            output_tokens: 100,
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
        store.insert_events(&[e1, e2, e3, e4]).unwrap();

        let raw = store.get_raw_models().unwrap();
        assert_eq!(raw, vec!["gpt-4o", "gpt-4o-2024-08-06"]);
    }

    /// `event`'s secondary indexes, by name.
    fn event_indexes(conn: &Connection) -> Vec<String> {
        conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='event'
               AND name NOT LIKE 'sqlite_autoindex%' ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    }

    #[test]
    fn schema_creates_expected_indexes() {
        let store = test_store();
        let conn = store.read_conn();
        assert_eq!(
            event_indexes(&conn),
            ["idx_event_model", "idx_event_project", "idx_event_session", "idx_event_source_ts", "idx_event_ts"]
        );
        let session_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='index' AND name='idx_event_session'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(session_sql.to_lowercase().contains("ts desc"));
    }

    /// The oldest layout TokenTrail 1 ever wrote — no estimate, purpose or
    /// 1-hour columns, a two-column session index, no model or project index —
    /// still opens into storage v2 with its rows and v2's indexes.
    #[test]
    fn open_migrates_legacy_indexes() {
        let dir = tmp_dir("legacy_idx");
        let db_path = dir.join("usage.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE usage_event (
                    id INTEGER PRIMARY KEY,
                    source TEXT NOT NULL,
                    source_event_id TEXT NOT NULL,
                    ts INTEGER NOT NULL,
                    session_id TEXT,
                    project TEXT,
                    provider TEXT,
                    model TEXT,
                    input_tokens INTEGER NOT NULL DEFAULT 0,
                    output_tokens INTEGER NOT NULL DEFAULT 0,
                    reasoning_tokens INTEGER,
                    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
                    duration_ms INTEGER,
                    ttft_ms INTEGER,
                    is_subagent INTEGER NOT NULL DEFAULT 0,
                    cost_usd REAL,
                    UNIQUE(source, source_event_id)
                );
                CREATE INDEX idx_usage_ts ON usage_event(ts);
                CREATE INDEX idx_usage_source_ts ON usage_event(source, ts);
                CREATE INDEX idx_usage_session ON usage_event(source, session_id);
                INSERT INTO usage_event (source, source_event_id, ts, session_id, model, input_tokens)
                VALUES ('claude_code', 'old-1', 1700000000000, 's', 'claude-3-opus', 12);",
            )
            .unwrap();
        }

        let store = Store::open(&db_path).unwrap();
        let conn = store.read_conn();
        assert_eq!(event_indexes(&conn).len(), 5);
        let old: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'idx_usage%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(old, 0, "the legacy indexes went with the legacy table");
        let row: (String, i64, i64, Option<String>) = conn
            .query_row(
                "SELECT model, input_tokens, estimated, purpose FROM usage_event WHERE source_event_id = 'old-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, ("claude-3-opus".to_string(), 12, 0, None));
    }

    fn fake_repo(name: &str, remote: Option<&str>) -> std::path::PathBuf {
        let dir = tmp_dir(name);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let config = match remote {
            Some(url) => format!("[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = {url}\n"),
            None => "[core]\n\trepositoryformatversion = 0\n".to_string(),
        };
        std::fs::write(dir.join(".git/config"), config).unwrap();
        dir
    }

    fn moved_path(name: &str) -> std::path::PathBuf {
        let dir = crate::collectors::test_root().join(format!("tt-moved-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_moved_repository_follows_to_its_new_path() {
        let store = test_store();
        let repo = fake_repo("move", None);
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let sub = repo.join("src").to_string_lossy().to_string();
        let old = repo.to_string_lossy().to_string();

        store.insert_events(&[ev("1", Some(&sub))]).unwrap();
        assert_eq!(store.project_canonical(&sub), old);
        store.set_project_color(&old, "#FF0000").unwrap();

        // `mv` on one volume keeps the `.git` inode, which is the identity we kept.
        let new_dir = moved_path("repo");
        std::fs::rename(&repo, &new_dir).unwrap();
        let new_dir = project_id::canonicalize(&new_dir).unwrap();
        let new = new_dir.to_string_lossy().to_string();
        let new_sub = new_dir.join("src").to_string_lossy().to_string();

        store.insert_events(&[ev("2", Some(&new_sub))]).unwrap();

        // The project follows the live path, and its color comes with it.
        assert_eq!(store.project_canonical(&new_sub), new);
        assert_eq!(store.project_canonical(&old), new);
        assert_eq!(
            store.get_project_colors().unwrap(),
            vec![ProjectColor { project: new.clone(), color: "#ff0000".into() }]
        );
        let links = store.get_project_auto_links(10).unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].from_canonical.as_deref(), Some(old.as_str()));
        assert_eq!(links[0].to_canonical, new);
    }

    #[test]
    fn a_checkout_of_a_known_repository_joins_it_until_it_moves() {
        let store = test_store();
        let first = fake_repo("clone-a", Some("https://github.com/Intelios/Probe.git"));
        let first_s = first.to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&first_s))]).unwrap();

        // a second live checkout of the same remote is the same project
        let second = fake_repo("clone-b", Some("git@github.com:Intelios/Probe.git"));
        let second_s = second.to_string_lossy().to_string();
        store.insert_events(&[ev("2", Some(&second_s))]).unwrap();
        assert_eq!(store.project_canonical(&second_s), first_s);

        // once the original is gone, a new checkout takes over the project's name
        std::fs::remove_dir_all(&first).unwrap();
        let third = fake_repo("clone-c", Some("ssh://git@github.com/Intelios/Probe"));
        let third_s = third.to_string_lossy().to_string();
        store.insert_events(&[ev("3", Some(&third_s))]).unwrap();
        assert_eq!(store.project_canonical(&third_s), third_s);
        assert_eq!(store.project_canonical(&first_s), third_s);
        assert_eq!(store.project_canonical(&second_s), third_s);
    }

    #[test]
    fn worktrees_fold_into_the_main_checkout_without_a_merge() {
        let store = test_store();
        let main = fake_repo("wt-main", Some("https://github.com/Intelios/Probe.git"));
        let main_s = main.to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&main_s))]).unwrap();

        let worktree = tmp_dir("wt-task");
        let gitdir = main.join(".git/worktrees/task");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        let worktree_s = worktree.to_string_lossy().to_string();

        store.insert_events(&[ev("2", Some(&worktree_s))]).unwrap();
        assert_eq!(store.project_canonical(&worktree_s), main_s);

        // keeping one worktree separate pins that folder, and only that folder: the
        // next worktree of the same repository still folds into the main checkout.
        store
            .unmerge_projects(std::slice::from_ref(&worktree_s))
            .unwrap();
        assert_eq!(store.project_canonical(&worktree_s), worktree_s);
        store.ensure_project_aliases().unwrap();
        assert_eq!(store.project_canonical(&worktree_s), worktree_s);

        let other = tmp_dir("wt-other");
        let other_gitdir = main.join(".git/worktrees/other");
        std::fs::create_dir_all(&other_gitdir).unwrap();
        std::fs::write(other_gitdir.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            other.join(".git"),
            format!("gitdir: {}\n", other_gitdir.display()),
        )
        .unwrap();
        let other_s = other.to_string_lossy().to_string();
        store.insert_events(&[ev("3", Some(&other_s))]).unwrap();
        assert_eq!(store.project_canonical(&other_s), main_s);
    }

    #[test]
    fn undo_restores_the_previous_grouping_and_pins_the_folder() {
        let store = test_store();
        let repo = fake_repo("undo", None);
        let old = repo.to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&old))]).unwrap();
        store.set_project_color(&old, "#00ff00").unwrap();

        let new_dir = moved_path("undo");
        std::fs::rename(&repo, &new_dir).unwrap();
        let new_dir = project_id::canonicalize(&new_dir).unwrap();
        let new = new_dir.to_string_lossy().to_string();
        store.insert_events(&[ev("2", Some(&new))]).unwrap();
        assert_eq!(store.project_canonical(&old), new);

        let links = store.get_project_auto_links(10).unwrap();
        assert_eq!(store.undo_project_auto_links(links[0].id).unwrap(), 1);

        // the old name is the project again, its color is back, and the folder that
        // triggered the link is pinned so the next pass cannot re-link it.
        assert_eq!(store.project_canonical(&old), old);
        assert_eq!(store.project_canonical(&new), new);
        assert_eq!(
            store.get_project_colors().unwrap(),
            vec![ProjectColor { project: old.clone(), color: "#00ff00".into() }]
        );
        store.ensure_project_aliases().unwrap();
        assert_eq!(store.project_canonical(&new), new);
        assert!(store.get_project_auto_links(10).unwrap()[0].undone);
    }

    #[test]
    fn undo_splits_a_plain_identity_link_off_again() {
        let store = test_store();
        let first = fake_repo("undo-plain-a", Some("https://github.com/Intelios/Probe.git"));
        let first_s = first.to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&first_s))]).unwrap();

        let second = fake_repo("undo-plain-b", Some("https://github.com/Intelios/Probe.git"));
        let second_s = second.to_string_lossy().to_string();
        store.insert_events(&[ev("2", Some(&second_s))]).unwrap();
        assert_eq!(store.project_canonical(&second_s), first_s);

        let links = store.get_project_auto_links(10).unwrap();
        assert_eq!(links.len(), 1);
        assert!(links[0].from_canonical.is_none());
        store.undo_project_auto_links(links[0].id).unwrap();

        // the checkout is its own project again, and stays that way on the next pass
        assert_eq!(store.project_canonical(&second_s), second_s);
        assert_eq!(store.project_canonical(&first_s), first_s);
        store.ensure_project_aliases().unwrap();
        assert_eq!(store.project_canonical(&second_s), second_s);
    }

    /// A folder outside any repository, spelled two ways, is one project.
    #[cfg(windows)]
    #[test]
    fn two_spellings_of_a_windows_folder_are_one_project() {
        let store = test_store();
        let loose = tmp_dir("spelled").to_string_lossy().to_string();
        let other = loose.to_lowercase().replace('\\', "/");
        store.insert_events(&[ev("1", Some(&loose)), ev("2", Some(&other))]).unwrap();
        assert_eq!(store.project_canonical(&loose), loose);
        assert_eq!(store.project_canonical(&other), loose);
    }

    #[test]
    fn ignore_rules_hide_folders_without_deleting_usage() {
        let store = test_store();
        let scr = fake_repo("scratch", None);
        std::fs::create_dir_all(scr.join("logs")).unwrap();
        let scr_s = scr.to_string_lossy().to_string();
        let sub = scr.join("logs").to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&sub))]).unwrap();
        assert_eq!(store.project_canonical(&sub), scr_s);

        store.add_project_ignore(&format!("{scr_s}/")).unwrap();
        assert_eq!(store.project_canonical(&sub), "unknown");
        assert_eq!(store.project_canonical(&scr_s), "unknown");

        store.remove_project_ignore(&format!("{scr_s}/")).unwrap();
        assert_eq!(store.project_canonical(&sub), scr_s);
    }

    #[test]
    fn deepseek_harness_own_folders_count_as_unknown() {
        let store = test_store();
        let default_workspace =
            project_id::home_dir().join("Documents/deepseek-harness/default-workspace");
        let folder_s = default_workspace.to_string_lossy().to_string();
        store
            .insert_events(&[ev("1", Some(&folder_s))])
            .unwrap();
        store.ensure_project_aliases().unwrap();
        assert_eq!(store.project_canonical(&folder_s), "unknown");
        // A folder the user chose is still a project of its own.
        let chosen = project_id::home_dir().join("code").join("notes");
        let chosen_s = chosen.to_string_lossy().to_string();
        store.insert_events(&[ev("2", Some(&chosen_s))]).unwrap();
        store.ensure_project_aliases().unwrap();
        assert_eq!(store.project_canonical(&chosen_s), chosen_s);
    }

    #[test]
    fn workbuddy_default_workspace_counts_as_unknown() {
        let store = test_store();
        let workspace = project_id::home_dir().join("WorkBuddy AI/2026-12-23-20-30-26");
        let folder_s = workspace.to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&folder_s))]).unwrap();
        store.ensure_project_aliases().unwrap();
        assert_eq!(store.project_canonical(&folder_s), "unknown");
    }

    #[test]
    fn builtin_ignore_additions_reach_existing_installs_but_never_resurrect_deleted_rules() {
        const DEEPSEEK: &str = "~/Documents/deepseek-harness/";
        const WORKBUDDY: &str = "~/WorkBuddy AI/";
        let dir = tmp_dir("ignore-upgrade");
        let path = dir.join("usage.db");
        {
            let store = Store::open(&path).unwrap();
            store.ensure_project_aliases().unwrap();
            assert!(store
                .get_project_ignores()
                .unwrap()
                .iter()
                .any(|r| r.prefix == DEEPSEEK && r.builtin));
            store.remove_project_ignore(DEEPSEEK).unwrap();
            store.remove_project_ignore("~/Documents/Codex/").unwrap();
        }
        // Put the database back in the state an install from before the later
        // generations had, then let one later generation arrive on its own.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE ingest_state SET watermark = 4 WHERE source='project_ignore_version'",
                [],
            )
            .unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            store.ensure_project_aliases().unwrap();
            let rules = store.get_project_ignores().unwrap();
            assert!(
                rules.iter().any(|r| r.prefix == WORKBUDDY && r.builtin),
                "the rule of a later generation reaches an existing install"
            );
            assert!(!rules.iter().any(|r| r.prefix == DEEPSEEK), "a deleted rule stays deleted");
        }
        // And in the state an install from before any added rule had.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "DELETE FROM ingest_state WHERE source='project_ignore_version'",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        store.ensure_project_aliases().unwrap();
        let rules = store.get_project_ignores().unwrap();
        assert!(
            rules.iter().any(|r| r.prefix == DEEPSEEK && r.builtin),
            "the added rule reaches an existing install"
        );
        assert!(
            !rules.iter().any(|r| r.prefix == "~/Documents/Codex/"),
            "a built-in the user deleted stays deleted"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_accepts_a_folded_folder_as_a_name() {
        let store = test_store();
        let repo = fake_repo("merge-alias", None);
        let repo_s = repo.to_string_lossy().to_string();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let sub = repo.join("src").to_string_lossy().to_string();
        store.insert_events(&[ev("1", Some(&sub))]).unwrap();

        // a folded folder names its project: merging it merges the project it belongs to
        let other = fake_repo("merge-other", None);
        let other_s = other.to_string_lossy().to_string();
        store.insert_events(&[ev("2", Some(&other_s))]).unwrap();
        store.merge_projects(&[sub.clone(), other_s.clone()], &other_s).unwrap();
        assert_eq!(store.project_canonical(&sub), other_s);
        assert_eq!(store.project_canonical(&repo_s), other_s);
        // one distinct project left: nothing to merge
        assert!(store.merge_projects(&[sub, repo_s], "/elsewhere").is_err());
    }

    /// The triggers keep `usage_rollup` exact through every way an event can
    /// change — new rows, a late count, a cost appearing or going, a move to
    /// another hour, model, project or bucket, a delete — and through a reprice;
    /// a rollup that drifted or belongs to another layout is laid out again.
    #[test]
    fn rollup_follows_every_write() {
        let store = test_store();
        let hour = 3_600_000;
        let h0 = 1_700_000_000_000 / hour * hour;
        let at = |id: &str, ts: i64, session: Option<&str>, model: Option<&str>| UsageEvent {
            ts,
            session_id: session.map(String::from),
            model: model.map(String::from),
            ..ev(id, Some("/p"))
        };
        store
            .insert_events(&[
                at("a", h0 + 10, Some("s1"), Some("gpt-5")),
                at("b", h0 + 20, Some("s1"), Some("gpt-5")),
                at("c", h0 + hour - 1, Some("s1"), Some("gpt-5")),
                at("d", h0 + hour, Some("s1"), Some("gpt-5")),
                at("e", h0 + 30, None, None),
                // Before 1970: left to `usage_event`, never in hour 0.
                at("f", -5, Some("s1"), Some("gpt-5")),
            ])
            .unwrap();
        assert_rollup_exact(&store);
        let buckets = |store: &Store| -> i64 {
            store.read_conn().query_row("SELECT COUNT(*) FROM usage_rollup", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(buckets(&store), 3);

        // A late-finalized count through ingest: the recount trigger.
        let mut grown = at("b", h0 + 20, Some("s1"), Some("gpt-5"));
        grown.output_tokens = 500;
        assert_eq!(store.insert_events(&[grown]).unwrap(), 1);
        assert_rollup_exact(&store);

        for sql in [
            // The bucket's first event leaves it: its span is read again.
            "UPDATE usage_event SET ts = ts + 7200000 WHERE source_event_id = 'a'",
            // And its last one goes.
            "DELETE FROM usage_event WHERE source_event_id = 'c'",
            "UPDATE usage_event SET model = 'gpt-5-mini' WHERE source_event_id = 'b'",
            "UPDATE usage_event SET project = NULL WHERE source_event_id = 'd'",
            "UPDATE usage_event SET cost_usd = 0.25 WHERE source_event_id IN ('d', 'e')",
            "UPDATE usage_event SET cost_usd = NULL WHERE source_event_id = 'e'",
            "UPDATE usage_event SET input_tokens = input_tokens + 3, cost_usd = 0.5 WHERE source_event_id = 'd'",
            "UPDATE usage_event SET reasoning_tokens = 40 WHERE source_event_id = 'd'",
            "UPDATE usage_event SET reasoning_tokens = NULL, output_tokens = 9 WHERE source_event_id = 'd'",
            "UPDATE usage_event SET is_subagent = 1 WHERE source_event_id = 'b'",
            // Into the rollup from before 1970 and back out.
            "UPDATE usage_event SET ts = 5 WHERE source_event_id = 'f'",
            "UPDATE usage_event SET ts = -5 WHERE source_event_id = 'f'",
            "UPDATE usage_event SET estimated = 1 WHERE source_event_id = 'e'",
            "DELETE FROM usage_event WHERE source_event_id = 'e'",
        ] {
            store.read_conn().execute(sql, []).unwrap();
            assert_rollup_exact(&store);
        }

        // A reprice lays the table out again and leaves the triggers working.
        store.reprice_all().unwrap();
        assert_rollup_exact(&store);
        store.insert_events(&[at("g", h0 + 5 * hour, Some("s2"), Some("gpt-5"))]).unwrap();
        assert_rollup_exact(&store);

        // Drift is caught on open; so is a rollup of another layout.
        store.writer().execute("UPDATE usage_rollup SET n = n + 1", []).unwrap();
        ensure_rollup(&store.writer()).unwrap();
        assert_rollup_exact(&store);
        drop_rollup_triggers(&store.writer()).unwrap();
        store.writer().execute("DELETE FROM usage_rollup", []).unwrap();
        ensure_rollup(&store.writer()).unwrap();
        assert_rollup_exact(&store);
        store.insert_events(&[at("h", h0 + 6 * hour, Some("s2"), Some("gpt-5"))]).unwrap();
        assert_rollup_exact(&store);
    }
}
