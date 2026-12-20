//! Keeping one TokenTrail running at a time on macOS.
//!
//! Rune's `single_instance` covers Windows, Linux and macOS executables outside a
//! bundle. A bundled macOS process skips that claim: Rune leaves one copy to Launch
//! Services, which handles a normal `open` but still starts a second process for
//! `open -n`, a directly launched executable, or two copies of the bundle. TT1's
//! socket covered all of those, so a per-user lock file restores that guarantee.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Held for as long as this process owns the instance.
pub struct Guard {
    _lock: Option<File>,
}

/// Take the single-instance lock, or `None` when another copy already runs (after
/// asking macOS to bring that copy forward when it is an app bundle).
pub fn claim() -> Option<Guard> {
    let Some(path) = lock_path() else { return Some(Guard { _lock: None }) };
    match claim_at(&path, bundle_path().as_deref()) {
        Claim::Primary(file) => Some(Guard { _lock: Some(file) }),
        Claim::Running(bundle) => {
            if let Some(bundle) = bundle {
                bring_forward(&bundle);
            }
            None
        }
        Claim::Unavailable => Some(Guard { _lock: None }),
    }
}

enum Claim {
    Primary(File),
    Running(Option<PathBuf>),
    Unavailable,
}

fn claim_at(path: &Path, bundle: Option<&Path>) -> Claim {
    let mut file = match OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path) {
        Ok(file) => file,
        Err(_) => return Claim::Unavailable,
    };
    match file.try_lock() {
        Ok(()) => {
            let bundle = bundle.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = file.set_len(0);
            let _ = file.write_all(format!("{bundle}\n").as_bytes());
            Claim::Primary(file)
        }
        Err(TryLockError::WouldBlock) => Claim::Running(wait_bundle(path)),
        Err(TryLockError::Error(_)) => Claim::Unavailable,
    }
}

/// The running copy writes its bundle path (or a blank line when it runs outside a
/// bundle) as soon as it wins the lock. Wait briefly for that line if it is racing
/// this launch.
fn wait_bundle(path: &Path) -> Option<PathBuf> {
    for _ in 0..20 {
        if let Ok(text) = fs::read_to_string(path)
            && let Some(bundle) = text.strip_suffix('\n')
        {
            return (!bundle.is_empty()).then(|| PathBuf::from(bundle));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

/// `<temp>/tokentrail-<uid>`, made 0700 and owned by this user.
fn lock_path() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let uid = fs::metadata(home).ok()?.uid();
    let dir = PathBuf::from("/tmp").join(format!("tokentrail-{uid}"));
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let meta = fs::symlink_metadata(&dir).ok()?;
    if !(meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0) {
        return None;
    }
    Some(dir.join("instance.lock"))
}

fn bundle_path() -> Option<PathBuf> {
    bundle_of(&std::env::current_exe().ok()?)
}

/// `<bundle>.app` for an executable at `<bundle>.app/Contents/MacOS/<exe>`.
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent().filter(|p| p.file_name().is_some_and(|n| n == "MacOS"))?;
    let contents = macos.parent().filter(|p| p.file_name().is_some_and(|n| n == "Contents"))?;
    let bundle = contents.parent()?;
    bundle
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        .then(|| bundle.to_path_buf())
}

/// Bring the already-running bundle forward the way a second `open` would.
fn bring_forward(bundle: &Path) {
    let _ = Command::new("/usr/bin/open")
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tokentrail-instance-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_claim_finds_the_first_and_its_bundle() {
        let dir = scratch();
        let lock = dir.join("instance.lock");
        let bundle = Path::new("/Applications/TokenTrail.app");
        let Claim::Primary(first) = claim_at(&lock, Some(bundle)) else { panic!("first claim") };
        let Claim::Running(running) = claim_at(&lock, Some(bundle)) else { panic!("second claim") };
        assert_eq!(running.as_deref(), Some(bundle));

        drop(first);
        assert!(matches!(claim_at(&lock, None), Claim::Primary(_)), "a released lock can be claimed again");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unbundled_first_copy_leaves_no_bundle_to_activate() {
        let dir = scratch();
        let lock = dir.join("instance.lock");
        let Claim::Primary(_first) = claim_at(&lock, None) else { panic!("first claim") };
        assert!(matches!(claim_at(&lock, None), Claim::Running(None)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_of_matches_contents_macos_inside_an_app() {
        assert_eq!(
            bundle_of(Path::new("/Applications/TokenTrail.app/Contents/MacOS/tokentrail")),
            Some(PathBuf::from("/Applications/TokenTrail.app"))
        );
        assert_eq!(bundle_of(Path::new("/tmp/TokenTrail.app/Contents/MacOS/tokentrail")), Some(PathBuf::from("/tmp/TokenTrail.app")));
        assert_eq!(bundle_of(Path::new("/Users/me/target/debug/tokentrail")), None);
        assert_eq!(bundle_of(Path::new("/tmp/TokenTrail.app/tokentrail")), None);
    }
}
