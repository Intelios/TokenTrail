pub mod antigravity;
pub mod claude_code;
pub mod codex;
pub mod deepseek_harness;
pub mod devin;
pub mod gemini;
pub mod jsonl;
pub mod opencode;
pub mod vibe;
pub mod wackchatter;
pub mod wackcode;
pub mod zcode;

use crate::models::{IngestStats, Source, SourceStatus};
use crate::store::{Batch, Store};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub use crate::aggregate::parse_ts_ms;

pub fn sync_all(store: &Store, home: &Path) -> Vec<IngestStats> {
    type CollectFn = fn(&Store, &Path) -> Result<usize, String>;
    let runs: Vec<(&str, CollectFn)> = vec![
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
    ];
    runs.into_iter()
        .map(|(name, f)| match f(store, home) {
            Ok(n) => IngestStats { source: name.into(), processed: n, error: None },
            Err(e) => IngestStats { source: name.into(), processed: 0, error: Some(e) },
        })
        .collect()
}

pub fn source_status(home: &Path) -> Vec<SourceStatus> {
    let paths: Vec<(Source, PathBuf)> = vec![
        (Source::Zcode, home.join(".zcode/cli/db/db.sqlite")),
        (Source::ClaudeCode, home.join(".claude/projects")),
        (Source::Codex, home.join(".codex/sessions")),
        (Source::Opencode, home.join(".local/share/opencode")),
        (Source::Gemini, home.join(".gemini/tmp")),
        (Source::Devin, home.join(".local/share/devin/cli/sessions.db")),
        (Source::DeepseekHarness, deepseek_harness::root(home)),
        (Source::Vibe, vibe::root(home)),
        // Discovery and retained usage live here; the library itself can move.
        (Source::WackChatter, home.join(".wackchatter")),
    ];
    let mut rows: Vec<SourceStatus> = paths
        .into_iter()
        .map(|(s, p)| SourceStatus {
            source: s.as_str().into(),
            display: s.display().into(),
            path: p.display().to_string(),
            found: p.exists(),
        })
        .collect();
    // The Antigravity app and CLI keep separate conversation folders, and WackCode's
    // release and dev builds separate ledgers: each folder gets its own row under the
    // one source.
    rows.extend(antigravity::roots(home).into_iter().map(|(name, p)| SourceStatus {
        source: Source::Antigravity.as_str().into(),
        display: name.into(),
        path: p.display().to_string(),
        found: p.exists(),
    }));
    rows.extend(wackcode::roots(home).into_iter().map(|(name, p)| SourceStatus {
        source: Source::WackCode.as_str().into(),
        display: name.into(),
        path: p.display().to_string(),
        found: p.exists(),
    }));
    rows
}

/// Whether `source`'s stored rows came from an older version of its collector:
/// its `FORMAT` is ahead of the `<source>_format` watermark.
pub(crate) fn format_behind(b: &Batch<'_>, source: &str, format: i64) -> bool {
    b.watermark(&format!("{source}_format")) < format
}

/// The one-time re-read after a collector changes what it stores. When its
/// `format` is ahead of the stored `<source>_format`, the cursors whose key
/// matches the LIKE pattern `cursors` are cleared, so this pass reads everything
/// still on disk, and the format is recorded. Only ever upserts: history the
/// harness has since deleted stays exactly as stored.
///
/// Bump a collector's `FORMAT` only when its output changes: an unchanged
/// collector re-reading everything would cost time and correct nothing.
/// `cursors` must cover only cursors (WackChatter keeps its known library paths
/// in the same table).
pub(crate) fn reread_once(b: &mut Batch<'_>, source: &str, format: i64, cursors: &str) -> Result<bool, String> {
    if !format_behind(b, source, format) {
        return Ok(false);
    }
    let marker = format!("{source}_format");
    b.clear_cursors(cursors).map_err(|e| format!("{source} re-read: {e}"))?;
    b.set_watermark(&marker, format).map_err(|e| format!("{source} re-read: {e}"))?;
    Ok(true)
}

/// Read only the complete new lines appended since `offset`.
/// Returns (text, new_offset); new_offset only ever advances past a '\n',
/// so a half-written tail line is retried on the next poll.
pub fn read_tail(path: &Path, offset: u64) -> std::io::Result<(String, u64)> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len < offset {
        // file was truncated/rotated: start over next poll
        return Ok((String::new(), 0));
    }
    if len == offset {
        return Ok((String::new(), offset));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = String::new();
    (&mut file).take(len - offset).read_to_string(&mut buf)?;
    match buf.rfind('\n') {
        Some(i) => Ok((buf[..=i].to_string(), offset + (i + 1) as u64)),
        None => Ok((String::new(), offset)),
    }
}

/// Strip harness decorations and provider prefixes: "claude-opus-5[ffe]" / "anthropic/claude-sonnet-4.5".
pub fn clean_model(m: &str) -> String {
    let base = m.rsplit('/').next().unwrap_or(m);
    base.split('[').next().unwrap_or(base).to_string()
}

pub fn sorted_glob(pattern: &str) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = glob::glob(pattern)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    files.sort();
    Ok(files)
}

/// Nanosecond mtime of `path`, or 0 if the file is missing / inaccessible.
pub fn mtime_ns(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Scratch root for tests. Kept out of the repository tree so the project fixtures
/// below it are not folded into TokenTrail's own git root.
#[cfg(test)]
pub(crate) fn test_root() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(test)]
pub(crate) fn test_home(tag: &str) -> PathBuf {
    let dir = test_root().join(format!("tokentrail-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
pub(crate) fn test_store(tag: &str) -> Store {
    Store::open(&test_home(tag).join("usage.db")).unwrap()
}

#[cfg(test)]
pub(crate) fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_model_decorations_and_provider_prefixes() {
        assert_eq!(clean_model("claude-opus-5"), "claude-opus-5");
        assert_eq!(clean_model("claude-opus-5[ffe]"), "claude-opus-5");
        assert_eq!(clean_model("anthropic/claude-sonnet-4.5"), "claude-sonnet-4.5");
        assert_eq!(clean_model("bedrock/claude-3-5-sonnet"), "claude-3-5-sonnet");
        assert_eq!(clean_model("provider/model[extra]"), "model");
        assert_eq!(clean_model("deepseek/deepseek-chat"), "deepseek-chat");
    }
}
