//! The sync service: one background thread that owns every write.
//!
//! It opens TT2's database (importing TokenTrail 1's history on first launch),
//! runs TT1's startup repairs, then syncs every collector every 30 seconds.
//! The UI thread never touches SQLite: it reads `Shared` in `poll` and asks for
//! page snapshots through `rune::Latest`, which runs them on a worker pool.
//! What the user changes (a project's colour, its stack) goes to this thread
//! as a `Command`, which it applies between passes the moment it arrives.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rune::Waker;
use tt_core::export::{self, Format};
use tt_core::models::IngestStats;
use tt_core::names::NameChange;
use tt_core::pages::project_folders::FolderChange;
use tt_core::prices::{self, Answer};
use tt_core::store::{Store, StoredHandover, Undo};
use tt_core::{collectors, tt1_import, wackchatter};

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

/// How many of Settings' changes can still be undone. The page offers only
/// the last; the rest cover clicks that cross on the way.
const UNDOS: usize = 8;

/// A change made in Settings.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Names(NameChange),
    Folders(FolderChange),
}

/// Where an export of every call has got to.
#[derive(Debug, Clone, PartialEq)]
pub enum Export {
    /// Calls written so far.
    Writing(usize),
    Done(PathBuf),
    Failed(String),
}

/// The last pass over every harness.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pass {
    /// The newest `SyncNow` it came after.
    pub answers: u64,
    pub stats: Vec<(String, Result<usize, String>)>,
}

/// Where asking models.dev for prices has got to. When it last answered is in
/// the database (`prices::CHECKED_AT`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PriceCheck {
    pub asking: bool,
    /// When it was last asked since the app started, epoch ms.
    tried: i64,
    /// Why the last try came to nothing.
    pub failed: Option<String>,
}

/// A change the user made, for the service to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// A change in Settings. What it touched is remembered for `Undo`.
    Change(Change),
    /// Take back the `Change` with this number, exactly.
    Undo(u64),
    /// Read every harness again now rather than at the next pass.
    SyncNow,
    /// Write every call to a file in Downloads.
    Export(Format),
    /// Add whatever TokenTrail 1 has that this database lacks.
    BringOverTt1,
    /// Ask models.dev for its prices now rather than when they are due.
    CheckPrices,
    /// What it said: sent by the thread that asked, since only this one writes.
    TakePrices(Box<Result<Answer, String>>),
    /// Pin a project's colour (`#rrggbb`), or `None` to let it go back to auto.
    PinProjectColor { project: String, color: Option<String> },
    /// Replace a project's stack tags.
    SetProjectStack { project: String, stack: Vec<String> },
    /// Replace a family's manual handovers and whether they are active.
    SetFamilyHandovers {
        family: String,
        custom: bool,
        handovers: Vec<StoredHandover>,
    },
    /// Open this library in the WackChatter app, or in version 3's verified
    /// frontend where there is no app. Not a store write: the service hands it
    /// to a short worker and reports the result.
    /// `character` opens it on them.
    OpenWackChatter { library: String, character: Option<String> },
}

/// Write one command. Every failure is the user's to see in the log only:
/// the view drops what it showed in the meantime when the next snapshot lands.
pub fn apply(store: &Store, command: &Command) -> Result<(), String> {
    match command {
        Command::PinProjectColor { project, color: Some(color) } => store.set_project_color(project, color),
        Command::PinProjectColor { project, color: None } => {
            store.clear_project_color(project).map(|_| ()).map_err(|e| format!("clear project color: {e}"))
        }
        Command::SetProjectStack { project, stack } => store.set_project_stack(project, stack),
        Command::SetFamilyHandovers { family, custom, handovers } => {
            store.set_family_handovers(family, *custom, handovers)
        }
        Command::Change(Change::Names(change)) => store.change_names(change),
        Command::Change(Change::Folders(change)) => store.change_folders(change),
        // Not writes of one value: `apply_all` sees to these itself.
        Command::Undo(_)
        | Command::SyncNow
        | Command::Export(_)
        | Command::BringOverTt1
        | Command::CheckPrices
        | Command::TakePrices(_)
        | Command::OpenWackChatter { .. } => Ok(()),
    }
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
    /// Commands sent so far, and how many of them have been written (or
    /// failed): a snapshot asked for once `applied` reached a command's
    /// number shows what it wrote.
    pub sent: AtomicU64,
    pub applied: AtomicU64,
    /// Filesystem fingerprint of the current WackChatter library, refreshed by
    /// the sync thread so the UI never walks files or opens SQLite itself
    /// (0: not taken yet).
    pub wackchatter_stamp: AtomicU64,
    /// The latest `OpenWackChatter` answer, by command number.
    pub open_result: Mutex<Option<(u64, Result<(), String>)>>,
    /// The last pass, for Settings' sources.
    pub pass: Mutex<Pass>,
    /// The export last asked for.
    pub export: Mutex<Option<Export>>,
    /// The last `BringOverTt1`, by command number, and how many calls it added.
    pub brought: Mutex<Option<(u64, Result<usize, String>)>>,
    /// Whether to ask models.dev for prices whenever they are due. Off, it is
    /// only asked by `CheckPrices`.
    pub keep_prices: AtomicBool,
    pub prices: Mutex<PriceCheck>,
    undos: Mutex<VecDeque<(u64, Undo)>>,
    status: Mutex<Status>,
    waker: Mutex<Option<Waker>>,
    commands: Mutex<Vec<(u64, Command)>>,
    nudge: Condvar,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            running: AtomicBool::new(false),
            store: OnceLock::new(),
            generation: AtomicU64::new(0),
            synced_at: AtomicI64::new(0),
            sent: AtomicU64::new(0),
            applied: AtomicU64::new(0),
            wackchatter_stamp: AtomicU64::new(0),
            open_result: Mutex::new(None),
            pass: Mutex::default(),
            export: Mutex::new(None),
            brought: Mutex::new(None),
            keep_prices: AtomicBool::new(true),
            prices: Mutex::default(),
            undos: Mutex::default(),
            status: Mutex::new(Status::Opening),
            waker: Mutex::new(None),
            commands: Mutex::new(Vec::new()),
            nudge: Condvar::new(),
        }
    }
}

impl Shared {
    pub fn set_waker(&self, waker: Waker) {
        *self.waker.lock().unwrap_or_else(|p| p.into_inner()) = Some(waker);
    }

    pub fn waker(&self) -> Option<Waker> {
        self.waker.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Hand a change to the service; it is written within a moment (or on
    /// the first pass, while the database is still opening). Returns the
    /// command's number (see `applied`).
    pub fn send(&self, command: Command) -> u64 {
        let mut queue = self.commands.lock().unwrap_or_else(|p| p.into_inner());
        let seq = self.sent.fetch_add(1, Ordering::SeqCst) + 1;
        queue.push((seq, command));
        self.nudge.notify_one();
        seq
    }

    /// The commands not yet taken by the service (headless runs have none).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn queued(&self) -> Vec<Command> {
        self.commands.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(_, c)| c.clone()).collect()
    }

    /// Wait for commands until `deadline`; empty once it passes with none.
    fn wait_commands(&self, deadline: Instant) -> Vec<(u64, Command)> {
        let mut queue = self.commands.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if !queue.is_empty() {
                return std::mem::take(&mut *queue);
            }
            let now = Instant::now();
            if now >= deadline {
                return Vec::new();
            }
            queue = self.nudge.wait_timeout(queue, deadline - now).unwrap_or_else(|p| p.into_inner()).0;
        }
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
    let run_shared = Arc::clone(&shared);
    let spawned = std::thread::Builder::new()
        .name("tokentrail-sync".into())
        .spawn(move || run(&run_shared, &options));
    if let Err(e) = spawned {
        eprintln!("tokentrail: could not start the sync thread: {e}");
    }
}

fn run(shared: &Arc<Shared>, options: &Options) {
    let Some(dir) = tt1_import::data_dir() else {
        shared.set_status(Status::Failed("no data folder on this system".into()));
        return;
    };
    let path = options.db.clone().unwrap_or_else(|| tt1_import::tt2_db_path(&dir, options.dev));
    let tt1 = tt1_import::find_tt1();

    let mut imported_tt1 = false;
    if !path.exists()
        && let Some(tt1) = &tt1
    {
        shared.set_status(Status::Importing);
        match tt1_import::import_tt1(tt1, &path) {
            Ok(r) => {
                imported_tt1 = true;
                eprintln!("tokentrail: imported {} events from TokenTrail 1", r.events);
            }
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

    // Before the store: the UI starts loading WackChatter as soon as it has both.
    let home = home();
    shared.wackchatter_stamp.store(wackchatter::source_stamp(&home), Ordering::SeqCst);

    // On an existing database, hand the store to the UI immediately after open so
    // the first frame renders without waiting on startup repairs (which are
    // usually no-ops and otherwise refresh the UI quietly once they finish).
    if !imported_tt1 {
        let _ = shared.store.set(Arc::clone(&store));
        shared.generation.fetch_add(1, Ordering::SeqCst);
        shared.set_status(Status::Ready);
    }

    let mut repaired = false;
    // TT1 ran these before its first frame; here they never hold the UI up.
    match store.reprice_if_changed() {
        Ok(0) => {}
        Ok(n) => {
            repaired = true;
            eprintln!("tokentrail: repriced {n} events with updated pricing");
        }
        Err(e) => eprintln!("tokentrail: reprice failed: {e}"),
    }
    // Names no list price covers cost what the model they are shown as does.
    match store.price_unlisted() {
        Ok(0) => {}
        Ok(_) => repaired = true,
        Err(e) => eprintln!("tokentrail: pricing unlisted names failed: {e}"),
    }
    match store.ensure_project_aliases() {
        Ok(0) => {}
        Ok(_) => repaired = true,
        Err(e) => eprintln!("tokentrail: folding project folders failed: {e}"),
    }
    // A merge when asked, or once if this database never took TT1's history
    // (a failed first import, or TT1 installed after TT2).
    if let Some(tt1) = &tt1
        && (options.merge_tt1 || store.get_watermark("tt1_imported_at") == 0)
    {
        match tt1_import::merge_from_tt1(&store, tt1) {
            Ok(r) => {
                store.set_watermark("tt1_imported_at", now_ms());
                if r.events > 0 {
                    repaired = true;
                }
                eprintln!("tokentrail: merged {} events from TokenTrail 1", r.events);
            }
            Err(e) => eprintln!("tokentrail: merge from TokenTrail 1 failed: {e}"),
        }
    }

    if imported_tt1 {
        let _ = shared.store.set(Arc::clone(&store));
        shared.generation.fetch_add(1, Ordering::SeqCst);
        shared.set_status(Status::Ready);
    } else if repaired {
        shared.generation.fetch_add(1, Ordering::SeqCst);
        shared.wake();
    } else {
        shared.wake();
    }
    let mut asked = 0;
    loop {
        // Before the first pass too: a one-time re-read (a collector's new
        // format) then always has a restore point from just before it.
        match store.snapshot_if_due(now_ms() / 1000) {
            Ok(true) => {
                eprintln!("tokentrail: wrote the weekly snapshot");
                // Settings gives its date.
                shared.generation.fetch_add(1, Ordering::SeqCst);
            }
            Ok(false) => {}
            Err(e) => eprintln!("tokentrail: weekly snapshot failed: {e}"),
        }
        let before = store.generation();
        let stats = collectors::sync_all(&store, &home).into_iter().map(|IngestStats { source, processed, error }| {
            if let Some(e) = &error {
                eprintln!("tokentrail: {source} sync failed: {e}");
            }
            (source, error.map_or(Ok(processed), Err))
        });
        *shared.pass.lock().unwrap_or_else(|p| p.into_inner()) = Pass { answers: asked, stats: stats.collect() };
        if store.generation() != before {
            store.checkpoint();
            shared.generation.fetch_add(1, Ordering::SeqCst);
        }
        shared.wackchatter_stamp.store(wackchatter::source_stamp(&home), Ordering::SeqCst);
        shared.synced_at.store(now_ms(), Ordering::SeqCst);
        shared.wake();
        if shared.keep_prices.load(Ordering::SeqCst) {
            let tried = shared.prices.lock().unwrap_or_else(|p| p.into_inner()).tried;
            if prices::due(&store, tried, now_ms()) {
                ask_prices(shared, &store);
            }
        }
        // Rest until the next pass, writing what the user changes as it comes.
        let next = Instant::now() + SYNC_INTERVAL;
        loop {
            let commands = shared.wait_commands(next);
            if commands.is_empty() {
                break;
            }
            let sync = commands.iter().filter(|(_, c)| *c == Command::SyncNow).map(|(seq, _)| *seq).max();
            apply_all(shared, &store, commands);
            if let Some(seq) = sync {
                asked = seq;
                break;
            }
        }
    }
}

/// Write `commands`, then let every page ask again.
fn apply_all(shared: &Arc<Shared>, store: &Arc<Store>, commands: Vec<(u64, Command)>) {
    let mut wrote = false;
    for (seq, command) in commands {
        let result = match &command {
            Command::OpenWackChatter { library, character } => {
                let (shared, home, library, character) = (Arc::clone(shared), home(), library.clone(), character.clone());
                std::thread::spawn(move || {
                    let result = open_wackchatter(&home, &library, character.as_deref(), launch_url);
                    *shared.open_result.lock().unwrap_or_else(|p| p.into_inner()) = Some((seq, result));
                    shared.wake();
                });
                Ok(())
            }
            Command::Export(format) => {
                start_export(shared, *format);
                Ok(())
            }
            Command::SyncNow => Ok(()),
            Command::BringOverTt1 => {
                wrote = true;
                let result = bring_over(store);
                *shared.brought.lock().unwrap_or_else(|p| p.into_inner()) = Some((seq, result.clone()));
                result.map(|_| ())
            }
            Command::CheckPrices => {
                ask_prices(shared, store);
                Ok(())
            }
            Command::TakePrices(said) => {
                let result = said.as_ref().clone().and_then(|answer| take_prices(store, answer));
                let mut check = shared.prices.lock().unwrap_or_else(|p| p.into_inner());
                check.asking = false;
                check.failed = result.as_ref().err().cloned();
                wrote |= result.is_ok();
                result
            }
            Command::Change(_) => {
                wrote = true;
                change(shared, store, seq, &command)
            }
            Command::Undo(change) => {
                wrote = true;
                let mut undos = shared.undos.lock().unwrap_or_else(|p| p.into_inner());
                match undos.iter().position(|(seq, _)| seq == change).and_then(|i| undos.remove(i)) {
                    Some((_, undo)) => store.undo(&undo),
                    None => Ok(()),
                }
            }
            command => {
                wrote = true;
                apply(store, command)
            }
        };
        if let Err(e) = result {
            eprintln!("tokentrail: {e}");
        }
        shared.applied.store(seq, Ordering::SeqCst);
    }
    if wrote {
        store.checkpoint();
        // After `applied`: a page that sees this generation sees the writes.
        shared.generation.fetch_add(1, Ordering::SeqCst);
    }
    shared.wake();
}

/// Write what is queued on this thread, for tests, which have no service.
#[cfg(test)]
pub fn run_queued(shared: &Arc<Shared>) {
    let store = Arc::clone(shared.store.get().expect("a store"));
    apply_all(shared, &store, shared.wait_commands(Instant::now()));
}

/// Make a Settings change and remember the rows it touched.
fn change(shared: &Shared, store: &Store, seq: u64, command: &Command) -> Result<(), String> {
    let before = store.settings()?;
    // Even a change that failed half way can be put back.
    let result = apply(store, command);
    let undo = store.changed_since(&before)?;
    let mut undos = shared.undos.lock().unwrap_or_else(|p| p.into_inner());
    undos.push_back((seq, undo));
    while undos.len() > UNDOS {
        undos.pop_front();
    }
    result
}

fn bring_over(store: &Store) -> Result<usize, String> {
    let tt1 = tt1_import::find_tt1().ok_or("TokenTrail 1 isn't on this machine")?;
    let report = tt1_import::merge_from_tt1(store, &tt1)?;
    store.set_watermark("tt1_imported_at", now_ms());
    Ok(report.events)
}

/// Ask models.dev for a newer price list on a thread of its own, so a slow
/// network never holds a sync up. What it says comes back as `TakePrices`.
fn ask_prices(shared: &Arc<Shared>, store: &Store) {
    {
        let mut check = shared.prices.lock().unwrap_or_else(|p| p.into_inner());
        if check.asking {
            return;
        }
        (check.asking, check.tried) = (true, now_ms());
    }
    shared.wake();
    let (shared, tag) = (Arc::clone(shared), store.price_list_tag());
    std::thread::spawn(move || {
        let said = prices::fetch(tag.as_deref(), now_ms() as u64);
        shared.send(Command::TakePrices(Box::new(said)));
    });
}

fn take_prices(store: &Store, answer: Answer) -> Result<(), String> {
    if let Answer::New { prices, tag } = answer {
        let moved = store.take_prices(prices, tag.as_deref()).map_err(|e| format!("couldn't store the new prices: {e}"))?;
        if moved > 0 {
            eprintln!("tokentrail: new prices from models.dev moved {moved} calls");
        }
    }
    store.set_watermark(prices::CHECKED_AT, now_ms());
    Ok(())
}

/// Write an export on a thread of its own: it reads the whole history, and a
/// sync needn't wait for it.
fn start_export(shared: &Arc<Shared>, format: Format) {
    let set = |shared: &Shared, export: Export| {
        *shared.export.lock().unwrap_or_else(|p| p.into_inner()) = Some(export);
        shared.wake();
    };
    set(shared, Export::Writing(0));
    let shared = Arc::clone(shared);
    std::thread::spawn(move || {
        let dir = dirs::download_dir().unwrap_or_else(home);
        let result = match shared.store.get() {
            Some(store) => export::export_rows(store, &dir, format, |n| set(&shared, Export::Writing(n))),
            None => Err("the history isn't open yet".into()),
        };
        set(&shared, result.map_or_else(Export::Failed, Export::Done));
    });
}

/// The app comes first. Where the system knows none, its link opens nothing,
/// and WackChatter 3 is a page that has to be running. There is no app for
/// Windows yet, which would ask the user what to open such a link with.
fn open_wackchatter(
    home: &std::path::Path,
    library: &str,
    character: Option<&str>,
    launch: impl Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    if cfg!(not(windows)) && launch(&wackchatter::app_link(library, None, character)).is_ok() {
        return Ok(());
    }
    launch(&wackchatter::destination(home, library, None, character)?)
}

/// Tests open nothing on the computer they run on.
#[cfg(test)]
fn launch_url(_: &str) -> Result<(), String> {
    Err("Could not open WackChatter.".into())
}

#[cfg(all(target_os = "macos", not(test)))]
fn launch_url(url: &str) -> Result<(), String> {
    let status = std::process::Command::new("open").arg(url).status().map_err(|e| e.to_string())?;
    status.success().then_some(()).ok_or_else(|| "Could not open WackChatter.".into())
}

#[cfg(all(windows, not(test)))]
fn launch_url(url: &str) -> Result<(), String> {
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(url)
        .status()
        .map_err(|e| e.to_string())?;
    status.success().then_some(()).ok_or_else(|| "Could not open WackChatter.".into())
}

#[cfg(all(unix, not(target_os = "macos"), not(test)))]
fn launch_url(url: &str) -> Result<(), String> {
    let status = std::process::Command::new("xdg-open").arg(url).status().map_err(|e| e.to_string())?;
    status.success().then_some(()).ok_or_else(|| "Could not open WackChatter.".into())
}

pub(crate) fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_written_and_moves_the_generation() {
        let store = Arc::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let a = shared.send(Command::PinProjectColor { project: "/w/app".into(), color: Some("#FF1F6F".into()) });
        let b = shared.send(Command::SetProjectStack { project: "/w/app".into(), stack: vec!["rust".into(), "tauri".into()] });
        assert_eq!((a, b), (1, 2));
        assert_eq!(shared.queued().len(), 2);
        let commands = shared.wait_commands(Instant::now());
        assert!(shared.queued().is_empty());
        apply_all(&shared, &store, commands);
        assert_eq!(shared.applied.load(Ordering::SeqCst), 2);
        assert_eq!(shared.generation.load(Ordering::SeqCst), 1);
        assert_eq!(store.get_project_colors().unwrap()[0].color, "#ff1f6f");
        assert_eq!(store.get_project_stacks().unwrap()[0].stack, ["rust", "tauri"]);
        // Back to auto; a bad write still counts as applied, so nothing waits on it.
        shared.send(Command::PinProjectColor { project: "/w/app".into(), color: None });
        shared.send(Command::PinProjectColor { project: "unknown".into(), color: Some("#ffffff".into()) });
        apply_all(&shared, &store, shared.wait_commands(Instant::now()));
        assert!(store.get_project_colors().unwrap().is_empty());
        assert_eq!(shared.applied.load(Ordering::SeqCst), 4);
        // Nothing queued: the wait ends at its deadline.
        assert!(shared.wait_commands(Instant::now() + Duration::from_millis(5)).is_empty());
    }

    #[test]
    fn handover_commands_write_and_clear_the_manual_list() {
        let store = Arc::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let rows = vec![
            StoredHandover {
                model: "claude-a".into(),
                date: "2026-01-01".into(),
            },
            StoredHandover {
                model: "claude-b".into(),
                date: "2026-02-01".into(),
            },
        ];
        shared.send(Command::SetFamilyHandovers {
            family: "Claude".into(),
            custom: true,
            handovers: rows.clone(),
        });
        apply_all(&shared, &store, shared.wait_commands(Instant::now()));
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            tt_core::store::StoredHandovers { custom: true, rows }
        );
        assert_eq!(shared.generation.load(Ordering::SeqCst), 1);

        shared.send(Command::SetFamilyHandovers {
            family: "Claude".into(),
            custom: false,
            handovers: Vec::new(),
        });
        apply_all(&shared, &store, shared.wait_commands(Instant::now()));
        assert_eq!(
            store.family_handovers("Claude").unwrap(),
            tt_core::store::StoredHandovers::default()
        );
        assert_eq!(shared.generation.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn undo_takes_back_the_change_it_names() {
        let store = Arc::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let hide = |name: &str| Command::Change(Change::Names(NameChange::Hide { name: name.into() }));
        let (a, b) = (shared.send(hide("a")), shared.send(hide("b")));
        apply_all(&shared, &store, shared.wait_commands(Instant::now()));
        assert_eq!(store.get_hidden_models().unwrap(), ["a", "b"]);
        shared.send(Command::Undo(a));
        // Twice, or for something never made, does nothing.
        shared.send(Command::Undo(a));
        shared.send(Command::Undo(99));
        apply_all(&shared, &store, shared.wait_commands(Instant::now()));
        assert_eq!(store.get_hidden_models().unwrap(), ["b"]);
        assert_eq!(shared.applied.load(Ordering::SeqCst), b + 3);
    }

    #[test]
    fn the_licence_shipped_is_the_one_the_prices_came_with() {
        assert_eq!(include_str!("../assets/LICENSE.models.dev").replace("\r\n", "\n"), prices::LICENSE.replace("\r\n", "\n"));
    }

    #[test]
    fn what_models_dev_said_is_written_and_a_failure_changes_nothing() {
        let store = Arc::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let say = |said: Result<Answer, String>| {
            shared.prices.lock().unwrap().asking = true;
            shared.send(Command::TakePrices(Box::new(said)));
            apply_all(&shared, &store, shared.wait_commands(Instant::now()));
            shared.prices.lock().unwrap().clone()
        };
        let check = say(Err("Couldn't reach models.dev.".into()));
        assert_eq!((check.asking, check.failed.as_deref()), (false, Some("Couldn't reach models.dev.")));
        assert_eq!((store.get_watermark(prices::CHECKED_AT), shared.generation.load(Ordering::SeqCst)), (0, 0));

        let mut list = store.pricing().list().clone();
        list.captured += 1;
        let check = say(Ok(Answer::New { prices: list, tag: Some("a".into()) }));
        assert_eq!((check.asking, check.failed), (false, None));
        assert_eq!(store.price_list_tag().as_deref(), Some("a"));
        assert!(store.get_watermark(prices::CHECKED_AT) > 0);
        assert_eq!(shared.generation.load(Ordering::SeqCst), 1, "Settings says when");
        assert_eq!(say(Ok(Answer::Same)).failed, None);
        assert_eq!(store.price_list_tag().as_deref(), Some("a"));
    }

    #[test]
    #[cfg(not(windows))]
    fn the_wackchatter_app_is_asked_before_its_page() {
        let home = std::env::temp_dir().join(format!("tokentrail-no-wackchatter-{}", std::process::id()));
        let asked = std::cell::RefCell::new(Vec::new());
        let open = |there: bool| {
            asked.borrow_mut().clear();
            let launch = |url: &str| {
                asked.borrow_mut().push(url.to_string());
                there.then_some(()).ok_or_else(|| "nobody".to_string())
            };
            open_wackchatter(&home, "library", Some("Captain Ito.png"), launch)
        };
        assert_eq!(open(true), Ok(()));
        let link = "wackchatter://open?library=library&character=Captain+Ito.png";
        assert_eq!(*asked.borrow(), [link]);
        // Without the app, version 3 has to be running.
        assert!(open(false).unwrap_err().contains("Start WackChatter"));
        assert_eq!(*asked.borrow(), [link], "a page that isn't there is not opened");
    }

    #[test]
    fn open_wackchatter_is_not_a_store_write() {
        let store = Arc::new(Store::open(std::path::Path::new(":memory:")).unwrap());
        let shared = Arc::new(Shared::default());
        let seq = shared.send(Command::OpenWackChatter { library: "no-such-library".into(), character: None });
        apply_all(&shared, &store, shared.wait_commands(Instant::now()));
        assert_eq!(shared.generation.load(Ordering::SeqCst), 0, "opening does not refresh data");
        assert_eq!(shared.applied.load(Ordering::SeqCst), seq);
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some((got, result)) = shared.open_result.lock().unwrap().take() {
                assert_eq!(got, seq);
                assert!(result.is_err(), "a missing running WackChatter is reported, not launched");
                break;
            }
            assert!(Instant::now() < until, "the open worker reports back");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
