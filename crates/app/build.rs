//! Gives the Windows exe its icon, version details and manifest. Elsewhere there
//! is nothing to build: the Mac's come from `rune bundle`.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    windows();
}

#[cfg(windows)]
fn windows() {
    use rune_update::win_install::resources::{Resources, embed};
    use std::path::Path;

    // The release workflow names the version after the release's tag.
    println!("cargo:rerun-if-env-changed=TOKENTRAIL_VERSION");
    let version = std::env::var("TOKENTRAIL_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let icon = Path::new("assets/icons/icon.ico");
    let manifest = Path::new("assets/windows.manifest");
    let resources = Resources::new(icon, manifest, "tokentrail.exe", &version).names("TokenTrail", "TokenTrail", "Intelios");
    if let Err(e) = embed(&resources) {
        panic!("{e}");
    }
}
