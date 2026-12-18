//! The sync service: one background thread that owns every write.
//!
//! It opens TT2's database (importing TokenTrail 1's history on first launch),
//! runs TT1's startup repairs, then syncs every collector every 30 seconds.
//! The UI thread never touches SQLite: it reads `Shared` in `poll` and asks for
//! page snapshots through `rune::Latest`, which runs them on a worker pool.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rune::Waker;
use tt_core::store::Store;
use tt_core::{collectors, pricing, tt1_import};

/// Full scan on launch, then an incremental pass every 30 seconds, as TT1.
const SYNC_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Opening,
    /// Copying TokenTrail 1's history in (first launch only).
    Importing,
    /// Moving an older database to the current storage layout (once).
    Upgrading,
    Ready,
    Failed(String),
}

/// What the service and the UI share. Everything here is cheap to read every
/// frame; the store itself is only ever read by `Latest` workers.
pub struct Shared {
    /// Whether a sync service runs at all (headless snapshots run none, and
    /// their scenes set the status themselves).
    pub running: AtomicBool,
    pub store: OnceLock<Arc<Store>>,
    /// Moves whenever stored usage changed, so a page asks for a fresh
    /// snapshot. An unchanged pass leaves it alone and nothing re-renders.
    pub generation: AtomicU64,
    /// When the last pass finished, epoch ms (0: none yet).
    pub synced_at: AtomicI64,
    status: Mutex<Status>,
    waker: Mutex<Option<Waker>>,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            running: AtomicBool::new(false),
            store: OnceLock::new(),
            generation: AtomicU64::new(0),
            synced_at: AtomicI64::new(0),
            status: Mutex::new(Status::Opening),
            waker: Mutex::new(None),
        }
    }
}

impl Shared {
    pub fn set_waker(&self, waker: Waker) {
        *self.waker.lock().unwrap_or_else(|p| p.into_inner()) = Some(waker);
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn set_status(&self, status: Status) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = status;
        self.wake();
    }

    /// Run the UI's `poll` soon. A no-op until the window has set the waker;
    /// the first frame polls anyway.
    fn wake(&self) {
        let waker = self.waker.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(w) = waker {
            w();
        }
    }
}

pub struct Options {
    /// Development builds keep their own database file.
    pub dev: bool,
    /// Use this database instead (`TOKENTRAIL_DB`), e.g. to measure a release
    /// build against the development database.
    pub db: Option<PathBuf>,
    /// Merge TokenTrail 1's history again on this launch.
    pub merge_tt1: bool,
}

pub fn start(shared: Arc<Shared>, options: Options) {
    shared.running.store(true, Ordering::SeqCst);
    let spawned = std::thread::Builder::new()
        .name("tokentrail-sync".into())
        .spawn(move || run(&shared, &options));
    if let Err(e) = spawned {
        eprintln!("tokentrail: could not start the sync thread: {e}");
    }
}

fn run(shared: &Shared, options: &Options) {
    let Some(dir) = tt1_import::data_dir() else {
        shared.set_status(Status::Failed("no data folder on this system".into()));
        return;
    };
    let path = options.db.clone().unwrap_or_else(|| tt1_import::tt2_db_path(&dir, options.dev));
    let tt1 = tt1_import::find_tt1();

    if !path.exists()
        && let Some(tt1) = &tt1
    {
        shared.set_status(Status::Importing);
        match tt1_import::import_tt1(tt1, &path) {
            Ok(r) => eprintln!("tokentrail: imported {} events from TokenTrail 1", r.events),
            // Start fresh; the merge below fills in TT1's history instead.
            Err(e) => eprintln!("tokentrail: import from TokenTrail 1 failed: {e}"),
        }
    }

    if Store::needs_upgrade(&path) {
        shared.set_status(Status::Upgrading);
    }
    let store = match Store::open(&path) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            shared.set_status(Status::Failed(format!("open {}: {e}", path.display())));
            return;
        }
    };

    // TT1 ran these before its first frame; here they never hold the UI up.
    let fingerprint = pricing::pricing_fingerprint();
    if store.get_watermark("pricing_fingerprint") != fingerprint as i64 {
        match store.reprice_all() {
            Ok(n) => {
                store.set_watermark("pricing_fingerprint", fingerprint as i64);
                eprintln!("tokentrail: repriced {n} events with updated pricing");
            }
            Err(e) => eprintln!("tokentrail: reprice failed: {e}"),
        }
    }
    if let Err(e) = store.ensure_project_aliases() {
        eprintln!("tokentrail: folding project folders failed: {e}");
    }
    // A merge when asked, or once if this database never took TT1's history
    // (a failed first import, or TT1 installed after TT2).
    if let Some(tt1) = &tt1
        && (options.merge_tt1 || store.get_watermark("tt1_imported_at") == 0)
    {
        match tt1_import::merge_from_tt1(&store, tt1) {
            Ok(r) => {
                store.set_watermark("tt1_imported_at", now_ms());
                eprintln!("tokentrail: merged {} events from TokenTrail 1", r.events);
            }
            Err(e) => eprintln!("tokentrail: merge from TokenTrail 1 failed: {e}"),
        }
    }

    let _ = shared.store.set(Arc::clone(&store));
    shared.generation.fetch_add(1, Ordering::SeqCst);
    shared.set_status(Status::Ready);

    let home = home();
    loop {
        // Before the first pass too: a one-time re-read (a collector's new
        // format) then always has a restore point from just before it.
        match store.snapshot_if_due(now_ms() / 1000) {
            Ok(true) => eprintln!("tokentrail: wrote the weekly snapshot"),
            Ok(false) => {}
            Err(e) => eprintln!("tokentrail: weekly snapshot failed: {e}"),
        }
        let before = store.generation();
        for s in collectors::sync_all(&store, &home) {
            if let Some(e) = s.error {
                eprintln!("tokentrail: {} sync failed: {e}", s.source);
            }
        }
        if store.generation() != before {
            store.checkpoint();
            shared.generation.fetch_add(1, Ordering::SeqCst);
        }
        shared.synced_at.store(now_ms(), Ordering::SeqCst);
        shared.wake();
        std::thread::sleep(SYNC_INTERVAL);
    }
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
