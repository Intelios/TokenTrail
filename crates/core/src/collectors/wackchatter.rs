use crate::collectors::jsonl::{Flag, Int, Obj, Text};
use crate::collectors::{clean_model, mtime_ns, parse_ts_ms, walk_depth_ext};
use crate::models::{Source, UsageEvent};
use crate::store::{open_readonly, Batch, Store, WackContext};
use serde::Deserialize;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

/// WackChatter — a roleplay chat frontend for OpenAI-compatible providers.
///
/// Two readers, because the app records usage in two places for two reasons:
///
///   * `~/.wackchatter/usage/v2/YYYY-MM/*.jsonl` — one retained line per generation,
///     recording on by default (explicit off is respected). Legacy logs remain readable. The only source for the generations that never become a stored
///     message: Arena rounds, rolling summaries, memory extraction, persona derivation.
///   * `<library>/chats.db` — the transcripts themselves, which carry per-swipe token
///     counts going back to before any of this existed. The only source for history.
///
/// They overlap for ordinary replies, and deliberately so: the log covers what the
/// database cannot and the database covers when the log was not running. Both derive the
/// same `source_event_id` from the generation id WackChatter mints per request, so the
/// store's upsert collapses the overlap instead of double-counting it.
///
/// `~/.wackchatter/library.json` is how version 3's database half is found at all — the
/// library moves, and the pointer is written outside it for exactly this reason. Version 4
/// is an app and keeps its library in its own folder ([`app_library`]), usually as a copy
/// of that one: same chats, same ids, so what is in both is one event.
const OVERLAP_MS: i64 = 5 * 60 * 1000;

pub fn collect(store: &Store, home: &Path) -> Result<usize, String> {
    let dir = home.join(".wackchatter");
    if !dir.exists() && app_library(home).is_none() {
        return Ok(0);
    }
    let files = log_files(&dir);
    let mut errors = Vec::new();
    let processed = store.ingest(|b| {
        if !files.is_empty() {
            let offsets = b.offsets("wackchatter:ledger-v2");
            let boundaries = b.watermarks_prefix("wackchatter:boundary:");
            let mut buf = Vec::new();
            for path in &files {
                if let Err(e) = collect_file(b, path, &offsets, &boundaries, &mut buf) {
                    errors.push(e);
                }
            }
        }
        // The database half never fails the sync: a library that has moved, been deleted,
        // or is mid-write is a normal state, and the log is still worth reading.
        collect_db(b, home);
        Ok(())
    })?;
    if errors.is_empty() {
        Ok(processed)
    } else {
        Err(errors.join("; "))
    }
}

// ---------------------------------------------------------------------------
// The live log
// ---------------------------------------------------------------------------

/// Retained v2 segments plus both surviving legacy files; one cursor per file identity.
const MAX_BATCH: u64 = 4 * 1024 * 1024;
fn log_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = walk_depth_ext(&dir.join("usage/v2"), 1, "jsonl");
    for name in ["usage.jsonl.1", "usage.jsonl"] {
        let p = dir.join(name);
        if p.exists() {
            files.push(p);
        }
    }
    files
}

/// One ledger file. Its two cursors (the offset, and a hash of the bytes just
/// before it that catches an in-place rewrite) are written only when they move,
/// so an idle sync writes nothing.
fn collect_file(
    b: &mut Batch<'_>,
    path: &Path,
    offsets: &HashMap<String, u64>,
    boundaries: &HashMap<String, i64>,
    bytes: &mut Vec<u8>,
) -> Result<(), String> {
    let mut file = File::open(path).map_err(|_| "Could not read usage segment.")?;
    let meta = file
        .metadata()
        .map_err(|_| "Could not inspect usage segment.")?;
    // File identity detects replacement even when the new file is longer than our cursor.
    #[cfg(unix)]
    let identity = format!("{}:{}", meta.dev(), meta.ino());
    #[cfg(not(unix))]
    let identity = format!("{:?}", meta.created().ok());
    let key = format!("{}:{identity}", path.display());
    let boundary_key = format!("wackchatter:boundary:{key}");
    let stored_offset = offsets.get(&key).copied().unwrap_or(0);
    let stored_hash = boundaries.get(&boundary_key).copied().unwrap_or(0);
    let mut offset = stored_offset;
    let file_len = meta.len();
    if file_len < offset {
        offset = 0;
    }
    // Verify the bytes immediately before the cursor as well, for in-place rewrites.
    let mut hash_at_offset = None;
    if offset > 0 {
        let hash = boundary_hash(&mut file, offset)?;
        if stored_hash != hash {
            offset = 0;
        } else {
            hash_at_offset = Some(hash);
        }
    }
    let to_read = MAX_BATCH.min(file_len.saturating_sub(offset));
    if to_read == 0 && offset == stored_offset {
        return Ok(());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| "Could not seek usage segment.")?;
    bytes.clear();
    bytes.reserve(to_read as usize);
    (&mut file)
        .take(to_read)
        .read_to_end(bytes)
        .map_err(|_| "Could not read usage segment.")?;
    let end = match bytes.iter().rposition(|c| *c == b'\n') {
        Some(end) => end + 1,
        None if bytes.len() as u64 == MAX_BATCH => {
            return Err("Usage record exceeds the read limit.".into())
        }
        None => 0,
    };
    let mut error = None;
    let mut consumed = 0;
    for line in bytes[..end].split_inclusive(|c| *c == b'\n') {
        let parsed = std::str::from_utf8(line)
            .map_err(|_| "Invalid UTF-8 usage record.".to_string())
            .and_then(|line| {
                let Obj(rec) = serde_json::from_str::<Obj<LogLine>>(line)
                    .map_err(|_| "Malformed WackChatter record".to_string())?;
                let Some(rec) = rec else {
                    return Err("Unsupported WackChatter usage version".to_string());
                };
                if !matches!(rec.v.0, Some(1 | 2)) {
                    return Err("Unsupported WackChatter usage version".to_string());
                }
                let library_id = rec.library_id.0.clone();
                let character_id = rec.character.0.clone();
                Ok(log_record_to_event(rec).map(|event| {
                    let context = WackContext {
                        rank: 2,
                        library_id,
                        character_id,
                        legacy_id: None,
                    };
                    (event, context)
                }))
            });
        match parsed {
            Ok(Some((event, context))) => b.push_with_context(event, context),
            Ok(None) => {}
            Err(e) => {
                error.get_or_insert(e);
            }
        }
        consumed += line.len() as u64;
    }
    let next = offset + consumed;
    // The cursors commit with the events they cover; a failed write replays safely,
    // since event IDs make ingestion idempotent.
    let stored = |e: rusqlite::Error| format!("Could not import WackChatter usage: {e}");
    let hash = match hash_at_offset {
        Some(h) if next == offset => h,
        _ => boundary_hash(&mut file, next)?,
    };
    if hash != stored_hash {
        b.set_watermark(&boundary_key, hash).map_err(stored)?;
    }
    if next != stored_offset {
        b.set_offset("wackchatter:ledger-v2", &key, next)
            .map_err(stored)?;
    }
    b.flush_if_full().map_err(stored)?;
    match error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
fn boundary_hash(file: &mut File, offset: u64) -> Result<i64, String> {
    let start = offset.saturating_sub(256);
    let len = (offset - start) as usize;
    file.seek(SeekFrom::Start(start))
        .map_err(|_| "Could not verify usage cursor.")?;
    let mut bytes = [0u8; 256];
    file.read_exact(&mut bytes[..len])
        .map_err(|_| "Could not verify usage cursor.")?;
    Ok(bytes[..len].iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    }) as i64)
}

#[derive(Deserialize)]
struct LogLine {
    #[serde(default)]
    v: Int,
    #[serde(default)]
    id: Text,
    #[serde(default)]
    ts: Text,
    #[serde(default)]
    session_id: Text,
    #[serde(default)]
    character: Text,
    #[serde(default)]
    library_id: Text,
    #[serde(default)]
    provider: Text,
    #[serde(default)]
    provider_name: Text,
    #[serde(default)]
    model: Text,
    #[serde(default)]
    feature: Text,
    #[serde(default)]
    outcome: Text,
    #[serde(default)]
    aborted: Flag,
    #[serde(default)]
    estimated: Flag,
    #[serde(default)]
    input_tokens: Int,
    #[serde(default)]
    output_tokens: Int,
    #[serde(default)]
    reasoning_tokens: Int,
    #[serde(default)]
    cache_read_tokens: Int,
    #[serde(default)]
    cache_write_tokens: Int,
    #[serde(default)]
    duration_ms: Int,
    #[serde(default)]
    ttft_ms: Int,
}

#[cfg(test)]
fn parse_log_line(line: &str) -> Option<UsageEvent> {
    let Obj(rec) = serde_json::from_str::<Obj<LogLine>>(line).ok()?;
    let rec = rec?;
    // Version gate rather than best-effort parsing: a future writer that changes what a
    // field means must not be read as if it still meant the old thing.
    if !matches!(rec.v.0, Some(1 | 2)) {
        return None;
    }
    log_record_to_event(rec)
}

fn log_record_to_event(r: LogLine) -> Option<UsageEvent> {
    let id = r.id.0.filter(|s| !s.is_empty())?;
    let ts = r.ts.0.as_deref().and_then(parse_ts_ms)?;
    let clamp_tok = |v: Int| v.0.unwrap_or(0).clamp(0, 9_007_199_254_740_991);
    let (input, output) = (clamp_tok(r.input_tokens), clamp_tok(r.output_tokens));
    let (cr, cw) = (clamp_tok(r.cache_read_tokens), clamp_tok(r.cache_write_tokens));
    if input + output + cr + cw == 0 {
        return None; // a request that failed before the provider generated anything
    }
    let feature = r.feature.0.unwrap_or_else(|| "chat".to_string());
    let is_subagent = is_background(&feature);

    Some(UsageEvent {
        source: Source::WackChatter,
        source_event_id: id,
        ts,
        session_id: r.session_id.0,
        project: project_for(r.character.0.as_deref()),
        provider: r.provider.0,
        provider_name: r.provider_name.0,
        model: r.model.0.as_deref().map(clean_model),
        input_tokens: input,
        output_tokens: output,
        // Reported for visibility only. It is a subset of output_tokens, which is what
        // the store's token total counts — see the TOKENS constant in aggregate.rs.
        reasoning_tokens: Some(clamp_tok(r.reasoning_tokens)).filter(|n| *n > 0),
        cache_read_tokens: cr,
        cache_write_tokens: cw,
        cache_write_1h_tokens: None,
        duration_ms: Some(clamp_tok(r.duration_ms)).filter(|n| *n > 0),
        ttft_ms: r.ttft_ms.0.filter(|n| *n > 0),
        is_subagent,
        estimated: r.estimated.0.unwrap_or(true),
        purpose: Some(feature),
        outcome: r.outcome.0.or_else(|| {
            r.aborted
                .0
                .filter(|b| *b)
                .map(|_| "cancelled".into())
        }),
        workspace: None,
        subagent_id: None,
        mode: None,
    })
}

/// Work the app does for itself rather than a reply the user asked for.
///
/// The same idea as a harness sidechain: in service of the conversation, not part of it.
/// Co-Creator and Arena are excluded — a person is driving both of those.
fn is_background(feature: &str) -> bool {
    matches!(
        feature,
        "summary" | "memory" | "persona" | "groupDirector" | "groupProfiles"
    )
}

/// Roleplay has characters where coding has repositories, and the Projects page is the
/// place that answers "where did it go". Prefixed so a character can never be mistaken
/// for a checkout, and so everything from this source groups together when sorted.
fn project_for(character: Option<&str>) -> Option<String> {
    Some(match character.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => format!("WackChatter · {}", c.trim_end_matches(".png")),
        None => "WackChatter".to_string(),
    })
}

// ---------------------------------------------------------------------------
// The transcripts
// ---------------------------------------------------------------------------

/// Where an app keeps its own data, below the home folder.
pub(crate) const APP_DATA: &str = if cfg!(target_os = "macos") {
    "Library/Application Support"
} else if cfg!(windows) {
    "AppData/Roaming"
} else {
    ".local/share"
};

/// WackChatter 4's library: in the app's folder, or where the note beside it says it was
/// moved to. A moved one counts while it can't be reached too, as on a drive that isn't
/// plugged in.
///
/// The app makes an empty library by itself, so one without a character is nobody's yet and
/// must not stand in for version 3's.
fn app_library(home: &Path) -> Option<PathBuf> {
    let folder = home.join(APP_DATA).join("WackChatter");
    let moved = std::fs::read_to_string(folder.join("library.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.get("library").and_then(|x| x.as_str()).map(PathBuf::from))
        .filter(|path| path.is_absolute());
    let was_moved = moved.is_some();
    let root = moved.unwrap_or_else(|| folder.join("Library"));
    if !root.join("chats.db").exists() {
        return was_moved.then_some(root);
    }
    let somebody = std::fs::read_dir(root.join("characters"))
        .is_ok_and(|all| all.flatten().any(|e| !e.file_name().to_string_lossy().starts_with('.')));
    somebody.then_some(root)
}

/// The library to show, whether or not it can be reached: version 4's once somebody is in
/// it, else the one version 3's pointer names.
pub(crate) fn current_library(home: &Path) -> Option<PathBuf> {
    app_library(home).or_else(|| {
        let raw = std::fs::read(home.join(".wackchatter/library.json")).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        Some(PathBuf::from(v.get("dataDir")?.as_str()?))
    })
}

/// Which library WackChatter 3 published on its last boot.
///
/// Only ever the *current* one, because that is all the pointer can say — it is rewritten
/// on every launch and a machine can hold several libraries. Reading only this one would
/// mean the rest stop being kept current the moment someone launches the other install.
fn pointed_library(dir: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(dir.join("library.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let data_dir = PathBuf::from(v.get("dataDir").and_then(|x| x.as_str())?);
    data_dir.join("chats.db").exists().then_some(data_dir)
}

/// A library's identity, for keying its read cursor.
///
/// One cursor per library, not one per source. There can be more than one library on a
/// machine — a second checkout, a copy on an external drive — and the pointer names
/// whichever booted last. Sharing a cursor between them means the newer library's
/// timestamp hides the older one's history completely, and it never comes back, because
/// nothing about the skipped library will ever be modified later than a cursor that has
/// already passed it.
///
/// `.wackchatter` marks a folder as a library and records the moment it became one —
/// the only thing about it that survives the folder being moved or renamed. The path is
/// the fallback: never wrong, just re-reads everything after a move.
pub(crate) fn library_key(data_dir: &Path) -> String {
    std::fs::read_to_string(data_dir.join(".wackchatter"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.get("created").and_then(|c| c.as_str()).map(String::from))
        .unwrap_or_else(|| data_dir.display().to_string())
}

/// What a library's cursors go by. A copy in version 4 has the identity of the one it was
/// made from, and both can be written in, so they must not share one either. Version 4 marks
/// its libraries with a file of its own.
fn cursor_key(data_dir: &Path, library: &str) -> String {
    if data_dir.join("wackchatter.json").exists() {
        format!("{library}:v4")
    } else {
        library.to_string()
    }
}

/// One SQL shape for both transcript tables.
///
/// Parents first (`CROSS JOIN` fixes SQLite's join order): only the chats or
/// sessions modified since the cursor are visited, and their messages come by
/// the `(parent, position)` index. Left to itself the planner walked every
/// message of the library and filtered chats afterwards, on every sync.
///
/// `m.swipe_info` is read whole and parsed once in Rust instead of running
/// SQLite `json_each` + nine `json_extract` calls per swipe. User turns and
/// position 0 are excluded for the reason WackChatter's own stats exclude them: a
/// greeting carries no model and a card's alternate greetings arrive as swipes on it.
fn swipe_query(table: &str, parent: &str, owner: &str, extra_where: &str) -> String {
    format!(
        "SELECT p.id, m.id, m.swipe_info, {owner}, p.modified
         FROM {parent} p CROSS JOIN {table} m
         WHERE p.id = m.{parent_key} AND m.is_user = 0 AND m.position > 0
           AND p.modified >= ?1 {extra_where}",
        parent_key = if parent == "chats" {
            "chat_id"
        } else {
            "session_id"
        },
    )
}

/// Boolean or 0/1 integer, matching SQLite `json_extract` read as `Option<bool>`.
#[derive(Default)]
struct Boolish(Option<bool>);

impl<'de> Deserialize<'de> for Boolish {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Boolish;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> { Ok(Boolish(Some(v))) }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> { Ok(Boolish(Some(v != 0))) }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> { Ok(Boolish(Some(v != 0))) }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Boolish(None)) }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok(Boolish(None)) }
            fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Boolish(None)) }
            fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Boolish(None)) }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(Boolish(None))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(Boolish(None))
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Default, Deserialize)]
struct SwipeInfo {
    #[serde(default)]
    extra: Obj<SwipeExtra>,
    #[serde(default)]
    gen_started: Text,
    #[serde(default)]
    gen_finished: Text,
    #[serde(default)]
    send_date: Text,
}

#[derive(Default, Deserialize)]
struct SwipeExtra {
    #[serde(default)]
    generation_id: Text,
    #[serde(default)]
    model: Text,
    #[serde(default)]
    api: Text,
    #[serde(default)]
    token_count: Int,
    #[serde(default)]
    prompt_tokens: Int,
    #[serde(default)]
    usage_reported: Boolish,
}

/// Read every library this machine has ever pointed at, not only the current one.
///
/// The pointer names whichever install booted last, so a second checkout — or a copy on
/// a drive — would otherwise go stale the moment the other one is launched. Registering
/// each library as it appears and reading all of them makes "WackChatter" one source
/// regardless of how many libraries are behind it. Each keeps its own cursor, so this
/// costs one cheap no-op query per idle library per sync.
fn collect_db(b: &mut Batch<'_>, home: &Path) {
    const REGISTRY: &str = "wackchatter:library";
    for found in [pointed_library(&home.join(".wackchatter")), app_library(home)].into_iter().flatten() {
        let _ = b.remember_path(REGISTRY, &found.display().to_string());
    }
    for path in b.known_paths(REGISTRY) {
        collect_library(b, Path::new(&path));
    }
}

/// One library. `None` when it cannot be opened — a folder that has been deleted, or a
/// drive that is not plugged in right now. Neither is an error worth failing a sync over.
fn collect_library(b: &mut Batch<'_>, data_dir: &Path) -> Option<()> {
    let db = data_dir.join("chats.db");
    if !db.exists() {
        return None;
    }
    let library = library_key(data_dir);
    b.remember_wackchatter_library(&data_dir.to_string_lossy(), &library)
        .ok()?;
    // A library whose database and WAL are untouched since the last read is not
    // opened: the query's overlap would otherwise re-read the newest chat whole
    // on every idle sync. Taken before reading, so a save that lands mid-read
    // leaves a newer mtime and the next sync reads again.
    let wal = data_dir.join("chats.db-wal");
    let mtime = mtime_ns(&db).max(mtime_ns(&wal));
    let mtime_key = format!("wackchatter:mtime:{}", db.display());
    if mtime > 0 && mtime <= b.watermark(&mtime_key) {
        return Some(());
    }
    let conn = open_readonly(&db).ok()?;
    let cursor = cursor_key(data_dir, &library);

    // Two cursors per library, because the two tables advance independently: a week of
    // Co-Creator work must not be skipped because a chat was touched more recently.
    for (table, parent, owner, prefix, scope) in [
        ("messages", "chats", "p.character_id", "wcd", "chats"),
        (
            "cocreator_messages",
            "cocreator_sessions",
            "NULL",
            "wcc",
            "cocreator",
        ),
    ] {
        let key = &format!("wackchatter:{scope}:{cursor}");
        // Overlapping the watermark covers the window between a swipe being written and
        // its chat's `modified` settling, the same guard opencode.rs uses.
        let upgraded = b.watermark(&format!("{key}:context-v2")) > 0;
        let stored = b.watermark(key);
        let watermark = if upgraded {
            stored.saturating_sub(OVERLAP_MS)
        } else {
            0
        };
        // Co-Creator rows carry no is_system column — the table has two speakers and no
        // hiding — so that filter belongs only to the chat transcripts.
        let extra = if table == "messages" {
            "AND m.is_system = 0"
        } else {
            ""
        };

        let has_character = conn
            .prepare("SELECT name FROM pragma_table_info('messages') WHERE name='character_id'")
            .and_then(|mut s| s.exists([]))
            .unwrap_or(false);
        let owner = if table == "messages" && has_character {
            "COALESCE(m.character_id,p.character_id)"
        } else {
            owner
        };
        let Ok(mut stmt) = conn.prepare(&swipe_query(table, parent, owner, extra)) else {
            continue; // an older library without this table
        };
        let Ok(mut rows) = stmt.query([watermark]) else {
            continue;
        };

        // The cursor has to be over the column the query filters on. Advancing it by the
        // event's own timestamp instead compares two different clocks — `gen_finished` is
        // when the provider stopped writing, `modified` is when the chat was next saved —
        // and a library whose two clocks are far apart is then read wrongly forever.
        // Advanced for skipped rows too, or an unreadable swipe is rescanned every sync.
        let mut max_modified = 0i64;
        let legacy_prefix = format!("{prefix}:");
        let purpose = if table == "messages" { "chat" } else { "cocreator" };
        while let Ok(Some(row)) = rows.next() {
            let Ok(swipe_json) = row.get_ref(2).and_then(|v| Ok(v.as_str()?)) else {
                continue;
            };
            let Ok(swipes) = serde_json::from_str::<Vec<Obj<SwipeInfo>>>(swipe_json) else {
                continue;
            };
            if swipes.is_empty() {
                continue;
            }
            let Ok(modified) = row.get::<_, i64>(4) else { continue };
            max_modified = max_modified.max(modified);
            let Ok(parent_id) = row.get::<_, String>(0) else { continue };
            let Ok(message_id) = row.get::<_, String>(1) else { continue };
            let character = row.get::<_, Option<String>>(3).ok().flatten();
            for (idx, Obj(swipe)) in swipes.into_iter().enumerate() {
                let Some(swipe) = swipe else { continue };
                let Some(mut ev) = from_swipe(
                    &parent_id,
                    &message_id,
                    idx as i64,
                    swipe,
                    character.as_deref(),
                    prefix,
                ) else {
                    continue;
                };
                let legacy = ev
                    .source_event_id
                    .starts_with(&legacy_prefix)
                    .then(|| ev.source_event_id.clone());
                if legacy.is_some() {
                    ev.source_event_id = format!("{}:{}", library, ev.source_event_id);
                }
                ev.purpose = Some(purpose.into());
                let context = WackContext {
                    rank: 1,
                    library_id: Some(library.clone()),
                    character_id: character.clone(),
                    legacy_id: legacy,
                };
                b.push_with_context(ev, context);
            }
        }
        // Written only when they move, so an idle sync writes nothing.
        if !upgraded {
            b.set_watermark(&format!("{key}:context-v2"), 1).ok()?;
        }
        if max_modified > 0 && max_modified != stored {
            b.set_watermark(key, max_modified).ok()?;
        }
        b.flush_if_full().ok()?;
    }
    if mtime > 0 {
        b.set_watermark(&mtime_key, mtime).ok()?;
    }
    Some(())
}

fn from_swipe(
    parent: &str,
    message: &str,
    swipe: i64,
    info: SwipeInfo,
    character: Option<&str>,
    prefix: &str,
) -> Option<UsageEvent> {
    let extra = info.extra.0.unwrap_or_default();
    let output = extra.token_count.0.unwrap_or(0);
    let input = extra.prompt_tokens.0.unwrap_or(0);
    if output + input == 0 {
        return None; // a swipe from before anything was counted at all
    }

    // The generation id when there is one, so this row and its live-log twin are the same
    // event. Everything written before ids existed falls back to its position in the
    // transcript, which is stable and cannot collide with a uuid.
    let source_event_id = match extra.generation_id.0.filter(|s| !s.is_empty()) {
        Some(id) => id,
        None => format!("{prefix}:{parent}:{message}:{swipe}"),
    };

    // When it finished, not when the turn began: that is the moment the tokens existed.
    let finished_ms = info.gen_finished.0.as_deref().and_then(parse_ts_ms);
    let ts = finished_ms.or_else(|| info.send_date.0.as_deref().and_then(parse_ts_ms))?;

    let duration_ms = match (info.gen_started.0.as_deref().and_then(parse_ts_ms), finished_ms) {
        (Some(a), Some(b)) if b > a => Some(b - a),
        _ => None,
    };

    Some(UsageEvent {
        source: Source::WackChatter,
        source_event_id,
        ts,
        session_id: Some(parent.to_string()),
        project: project_for(character),
        provider: extra.api.0,
        provider_name: None,
        model: extra.model.0.as_deref().map(clean_model),
        // Prompt tokens are only ever written when the provider reported them, so there
        // is no cached figure to subtract here — the client already did it.
        input_tokens: input,
        output_tokens: output,
        reasoning_tokens: None,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_1h_tokens: None,
        duration_ms,
        ttft_ms: None,
        is_subagent: false,
        // The flag is only written from 2026-08 onwards. Its absence means the count came
        // from the app's own tokenizer, which is what every older row holds.
        estimated: !extra.usage_reported.0.unwrap_or(false),
        purpose: None,
        outcome: None,
        workspace: None,
        subagent_id: None,
        mode: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::{fixture, test_home, test_store};

    const LINE: &str = r#"{"v":1,"id":"gen-1","ts":"2026-08-31T10:00:05.000Z","feature":"chat","session_id":"chat-a","character":"Ayla.png","provider":"openrouter","connection_id":"c1","model":"anthropic/claude-sonnet-5","input_tokens":8421,"output_tokens":612,"reasoning_tokens":200,"cache_read_tokens":4096,"cache_write_tokens":0,"duration_ms":9210,"ttft_ms":640,"estimated":false,"aborted":false}"#;

    fn seed_log(home: &Path, body: &str) {
        let dir = home.join(".wackchatter");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("usage.jsonl"), body).unwrap();
    }

    #[test]
    fn reads_a_log_line_and_does_not_re_read_it() {
        let home = test_home("wc-log");
        let store = test_store("wc-log");
        seed_log(&home, &format!("{LINE}\n"));

        assert_eq!(collect(&store, &home).unwrap(), 1);
        let (id, input, output, cr, reasoning, ttft, est): (String, i64, i64, i64, i64, i64, i64) =
            store
                .read_conn()
                .query_row(
                    "SELECT source_event_id, input_tokens, output_tokens, cache_read_tokens,
                        COALESCE(reasoning_tokens,0), COALESCE(ttft_ms,0), estimated
                 FROM usage_event",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .unwrap();
        assert_eq!(
            (id.as_str(), input, output, cr, reasoning, ttft, est),
            ("gen-1", 8421, 612, 4096, 200, 640, 0)
        );

        // The OpenRouter vendor prefix is stripped so pricing and families can match.
        let (model, project, session): (String, String, String) = store
            .read_conn()
            .query_row(
                "SELECT model, project, session_id FROM usage_event",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(model, "claude-sonnet-5");
        assert_eq!(project, "WackChatter · Ayla");
        assert_eq!(session, "chat-a");

        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    #[test]
    fn skips_other_versions_empty_generations_and_partial_lines() {
        let home = test_home("wc-skip");
        let store = test_store("wc-skip");
        let zero = LINE
            .replace("\"input_tokens\":8421", "\"input_tokens\":0")
            .replace("\"output_tokens\":612", "\"output_tokens\":0")
            .replace("\"cache_read_tokens\":4096", "\"cache_read_tokens\":0")
            .replace("\"gen-1\"", "\"gen-zero\"");
        let v2 = LINE
            .replace("\"v\":1", "\"v\":99")
            .replace("\"gen-1\"", "\"gen-v2\"");
        // The last line has no newline: a half-written tail must be retried, not parsed.
        let partial = LINE.replace("\"gen-1\"", "\"gen-partial\"");
        seed_log(&home, &format!("{LINE}\n{zero}\n{v2}\nnot json\n{partial}"));

        assert!(collect(&store, &home).unwrap_err().contains("Unsupported"));
        let ids: Vec<String> = store
            .read_conn()
            .prepare("SELECT source_event_id FROM usage_event")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(ids, vec!["gen-1"]);

        // Completing the partial line is what makes it readable.
        seed_log(
            &home,
            &format!("{LINE}\n{zero}\n{v2}\nnot json\n{partial}\n"),
        );
        assert_eq!(collect(&store, &home).unwrap(), 1);
    }

    #[test]
    fn background_features_are_flagged_and_estimates_default_to_true() {
        let summary = LINE
            .replace("\"feature\":\"chat\"", "\"feature\":\"summary\"")
            .replace(",\"estimated\":false", "");
        let ev = parse_log_line(&summary).unwrap();
        assert!(ev.is_subagent);
        // A record that does not say is a record that did not know.
        assert!(ev.estimated);

        let arena = LINE.replace("\"feature\":\"chat\"", "\"feature\":\"arena\"");
        assert!(!parse_log_line(&arena).unwrap().is_subagent);
    }

    #[test]
    fn a_character_less_generation_still_lands_under_the_source() {
        let line = LINE.replace(",\"character\":\"Ayla.png\"", "");
        assert_eq!(
            parse_log_line(&line).unwrap().project.as_deref(),
            Some("WackChatter")
        );
    }

    /// A minimal WackChatter library: the two transcript tables and a pointer to them.
    fn seed_library(home: &Path, swipes: &str) -> PathBuf {
        seed_named_library(home, "Library", "chat-a", swipes, 1756634405000)
    }

    fn seed_named_library(
        home: &Path,
        name: &str,
        chat: &str,
        swipes: &str,
        modified: i64,
    ) -> PathBuf {
        let lib = home.join(name);
        std::fs::create_dir_all(&lib).unwrap();
        // The marker is what tells two libraries apart; `created` is unique to each.
        std::fs::write(
            lib.join(".wackchatter"),
            format!("{{\"app\":\"wackchatter\",\"version\":1,\"created\":\"{name}\"}}"),
        )
        .unwrap();
        let db = lib.join("chats.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id TEXT PRIMARY KEY, character_id TEXT NOT NULL, title TEXT,
                                 created INTEGER NOT NULL, modified INTEGER NOT NULL,
                                 revision INTEGER, metadata TEXT);
             CREATE TABLE messages (chat_id TEXT NOT NULL, id TEXT NOT NULL, position INTEGER NOT NULL,
                                    name TEXT, is_user INTEGER NOT NULL, is_system INTEGER NOT NULL,
                                    swipe_id INTEGER, swipes TEXT NOT NULL, swipe_info TEXT NOT NULL,
                                    PRIMARY KEY (chat_id, id));
             CREATE TABLE cocreator_sessions (id TEXT PRIMARY KEY, title TEXT, created INTEGER,
                                              modified INTEGER NOT NULL);
             CREATE TABLE cocreator_messages (session_id TEXT NOT NULL, id TEXT NOT NULL,
                                              position INTEGER NOT NULL, is_user INTEGER NOT NULL,
                                              swipe_id INTEGER, swipes TEXT NOT NULL,
                                              swipe_info TEXT NOT NULL,
                                              PRIMARY KEY (session_id, id));
             ",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chats VALUES (?1,'Ayla.png','First contact',1,?2,0,'{}')",
            rusqlite::params![chat, modified],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages VALUES (?1,'msg-1',1,'Ayla',0,0,0,'[\"hi\"]',?2)",
            rusqlite::params![chat, swipes],
        )
        .unwrap();
        drop(conn);

        let dir = home.join(".wackchatter");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("library.json"),
            format!(
                "{{\"version\":1,\"dataDir\":{:?}}}",
                lib.display().to_string()
            ),
        )
        .unwrap();
        db
    }

    const SWIPE: &str = r#"[{"send_date":"2026-08-31T10:00:00.000Z","gen_started":"2026-08-31T10:00:00.000Z","gen_finished":"2026-08-31T10:00:05.000Z","extra":{"api":"openrouter","model":"anthropic/claude-sonnet-5","token_count":612,"prompt_tokens":8421,"usage_reported":true,"generation_id":"gen-1"}}]"#;

    /// What almost all stored history actually looks like: an estimated completion count,
    /// no prompt side, and no generation id, because none of that existed when it was
    /// written. Its identity comes from its place in the transcript instead.
    const LEGACY_SWIPE: &str = r#"[{"send_date":"2026-01-02T03:04:05.000Z","extra":{"api":"openrouter","model":"sao10k/l3-euryale-70b","token_count":420}}]"#;

    /// The transcript query visits only the chats (and Co-Creator sessions)
    /// modified since the cursor, then their messages by index: never every
    /// message in the library, which it did on every sync before.
    #[test]
    fn transcript_queries_start_from_the_changed_chats() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id TEXT PRIMARY KEY, character_id TEXT NOT NULL, modified INTEGER NOT NULL);
             CREATE TABLE messages (chat_id TEXT NOT NULL, id TEXT NOT NULL, position INTEGER NOT NULL,
                                    is_user INTEGER NOT NULL, is_system INTEGER NOT NULL, character_id TEXT,
                                    swipe_info TEXT NOT NULL, PRIMARY KEY (chat_id, id));
             CREATE UNIQUE INDEX idx_messages_order ON messages(chat_id, position);
             CREATE TABLE cocreator_sessions (id TEXT PRIMARY KEY, modified INTEGER NOT NULL);
             CREATE INDEX idx_cocreator_sessions_modified ON cocreator_sessions(modified DESC);
             CREATE TABLE cocreator_messages (session_id TEXT NOT NULL, id TEXT NOT NULL, position INTEGER NOT NULL,
                                              is_user INTEGER NOT NULL, swipe_info TEXT NOT NULL,
                                              PRIMARY KEY (session_id, id));
             CREATE UNIQUE INDEX idx_cocreator_messages_order ON cocreator_messages(session_id, position);",
        )
        .unwrap();
        for (table, parent, owner, extra) in [
            (
                "messages",
                "chats",
                "COALESCE(m.character_id,p.character_id)",
                "AND m.is_system = 0",
            ),
            ("cocreator_messages", "cocreator_sessions", "NULL", ""),
        ] {
            let plan: Vec<String> = conn
                .prepare(&format!(
                    "EXPLAIN QUERY PLAN {}",
                    swipe_query(table, parent, owner, extra)
                ))
                .unwrap()
                .query_map([0i64], |r| r.get(3))
                .unwrap()
                .flatten()
                .collect();
            assert!(plan[0].contains(" p"), "parents first: {plan:?}");
            assert!(
                plan.iter().any(|d| d.starts_with("SEARCH m USING INDEX")),
                "{plan:?}"
            );
            assert!(!plan.iter().any(|d| d.starts_with("SCAN m")), "{plan:?}");
        }
    }

    /// Once everything is read, a sync with nothing new writes nothing at all: no
    /// cursor moves, no row changes, and the WAL stays empty.
    #[test]
    fn an_idle_sync_writes_nothing() {
        let home = test_home("wc-idle");
        let store = test_store("wc-idle");
        seed_library(&home, SWIPE);
        seed_log(&home, &format!("{LINE}\n"));
        assert_eq!(collect(&store, &home).unwrap(), 1);
        collect(&store, &home).unwrap();
        store.checkpoint();
        let wal = store.path().with_extension("db-wal");
        let wal_len = || std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len(), 0);
        let generation = store.generation();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(wal_len(), 0, "an idle pass wrote to the database");
        assert_eq!(store.generation(), generation);
    }

    #[test]
    fn backfills_transcripts_through_the_library_pointer() {
        let home = test_home("wc-db");
        let store = test_store("wc-db");
        seed_library(&home, SWIPE);

        assert_eq!(collect(&store, &home).unwrap(), 1);
        let (id, session, project, model, provider, input, output, dur, est): (
            String,
            String,
            String,
            String,
            String,
            i64,
            i64,
            i64,
            i64,
        ) = store
            .read_conn()
            .query_row(
                "SELECT source_event_id, session_id, project, model, provider,
                        input_tokens, output_tokens, COALESCE(duration_ms,0), estimated
                 FROM usage_event",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(id, "gen-1");
        assert_eq!(session, "chat-a");
        assert_eq!(project, "WackChatter · Ayla");
        assert_eq!(
            (model.as_str(), provider.as_str()),
            ("claude-sonnet-5", "openrouter")
        );
        assert_eq!((input, output, dur, est), (8421, 612, 5000, 0));
    }

    #[test]
    fn a_swipe_and_its_live_log_twin_are_one_event() {
        // The whole reason the generation id exists: the same reply reaching the store
        // down both paths must not be counted twice.
        let home = test_home("wc-dedup");
        let store = test_store("wc-dedup");
        seed_library(&home, SWIPE);
        seed_log(&home, &format!("{LINE}\n"));

        // One insert; the twin re-delivers the same numbers, which counts zero.
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let rows: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn pre_id_history_falls_back_to_its_place_in_the_transcript() {
        let home = test_home("wc-legacy");
        let store = test_store("wc-legacy");
        // What every swipe written before 2026-08 looks like: an estimated completion
        // count, no prompt side, no id, no reported flag.
        seed_library(&home, LEGACY_SWIPE);

        assert_eq!(collect(&store, &home).unwrap(), 1);
        let (id, input, output, est, cost): (String, i64, i64, i64, Option<f64>) = store
            .read_conn()
            .query_row(
                "SELECT source_event_id, input_tokens, output_tokens, estimated, cost_usd
                 FROM usage_event",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(id, "Library:wcd:chat-a:msg-1:0");
        assert_eq!((input, output, est), (0, 420, 1));
        // A roleplay finetune is not in the bundled price list, and an unpriced event has
        // no cost rather than a zero one.
        assert_eq!(cost, None);
    }

    /// The cross-repo contract.
    ///
    /// `fixtures/wackchatter_sample.jsonl` is captured verbatim from WackChatter's own
    /// POST /api/usage, not hand-written — so if either side changes the wire format
    /// without the other, this is what says so.
    #[test]
    fn reads_wackchatters_own_output() {
        let home = test_home("wc-fixture");
        let store = test_store("wc-fixture");
        let dir = home.join(".wackchatter");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(fixture("wackchatter_sample.jsonl"), dir.join("usage.jsonl")).unwrap();

        assert_eq!(collect(&store, &home).unwrap(), 4);

        // One row per generation, across all four features, with the model strings
        // normalised for pricing and the background run marked as such.
        let mut rows: Vec<(String, String, i64, i64, i64, i64)> = store
            .read_conn()
            .prepare(
                "SELECT source_event_id, COALESCE(model,''), input_tokens, output_tokens,
                        estimated, is_subagent
                 FROM usage_event ORDER BY ts",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .unwrap()
            .flatten()
            .collect();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                // A reply with reported usage: the cached half is already subtracted.
                (
                    "gen-smoke-1".into(),
                    "claude-sonnet-5".into(),
                    8421,
                    612,
                    0,
                    0
                ),
                // A rolling summary: nothing reported, so estimated, and not a top-level turn.
                ("gen-smoke-2".into(), "glm-5.2".into(), 0, 180, 1, 1),
                // An Arena round: a person drove it, so not a background run.
                (
                    "gen-smoke-3".into(),
                    "l3-euryale-70b".into(),
                    2200,
                    410,
                    0,
                    0
                ),
                // Stopped mid-reply. It still generated, so it still counts.
                ("gen-smoke-4".into(), "claude-sonnet-5".into(), 0, 57, 1, 0),
            ]
        );

        // Models the bundled price list already knows cost what they cost; a roleplay
        // finetune it has never heard of gets no cost rather than a zero one, and still
        // contributes its tokens. This is what "tokens now, pricing later" looks like.
        // An estimate is never priced, whatever its model.
        let priced_estimates: i64 = store
            .read_conn()
            .query_row("SELECT COUNT(*) FROM usage_event WHERE estimated = 1 AND cost_usd IS NOT NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(priced_estimates, 0);
        let unpriced: Vec<String> = store
            .read_conn()
            .prepare("SELECT model FROM usage_event WHERE cost_usd IS NULL AND estimated = 0")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(unpriced, vec!["l3-euryale-70b"]);

        assert_eq!(collect(&store, &home).unwrap(), 0);
    }

    /// Point the pointer at a second, older library and its history must still land.
    ///
    /// This is a real bug that shipped: one cursor shared by every library meant the
    /// newer one's timestamp hid the older one entirely, and permanently — nothing in a
    /// skipped library will ever be modified later than a cursor that has already passed
    /// it. Two checkouts on one machine is the ordinary way to hit it; moving a library
    /// to a drive holding an older copy is the other.
    #[test]
    fn a_second_older_library_is_not_swallowed_by_the_first() {
        let home = test_home("wc-two-libs");
        let store = test_store("wc-two-libs");
        let pointer = home.join(".wackchatter/library.json");

        // The library in daily use, touched this morning.
        let recent =
            seed_named_library(&home, "Recent", "chat-recent", LEGACY_SWIPE, 1756634405000);
        collect(&store, &home).unwrap();

        // A second library whose newest chat is a full day older.
        let older = seed_named_library(&home, "Older", "chat-older", LEGACY_SWIPE, 1756548005000);
        assert_ne!(recent, older);
        std::fs::write(
            &pointer,
            format!(
                "{{\"version\":1,\"dataDir\":{:?}}}",
                older.parent().unwrap().display().to_string()
            ),
        )
        .unwrap();

        collect(&store, &home).unwrap();
        assert_eq!(
            sessions(&store),
            vec!["chat-older", "chat-recent"],
            "the older library was swallowed by the newer one's cursor"
        );
    }

    #[test]
    fn a_library_keeps_its_cursor_when_the_pointer_moves_away_and_back() {
        let home = test_home("wc-lib-cursor");
        let store = test_store("wc-lib-cursor");
        let a = seed_named_library(&home, "A", "chat-a", LEGACY_SWIPE, 1756634405000);
        let b = seed_named_library(&home, "B", "chat-b", LEGACY_SWIPE, 1756548005000);
        aim_pointer(&home, a.parent().unwrap());
        collect(&store, &home).unwrap();
        aim_pointer(&home, b.parent().unwrap());
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), vec!["chat-a", "chat-b"]);

        // Each library's cursor is its own, so a settled sync re-reads only the overlap
        // window and never the whole transcript again.
        let touched = collect(&store, &home).unwrap();
        assert!(
            touched <= 2,
            "a settled sync rescanned more than the overlap: {touched}"
        );
    }

    /// Add a chat to a library that already exists, without touching the pointer.
    fn add_chat(data_dir: &Path, chat: &str, swipes: &str, modified: i64) {
        let conn = rusqlite::Connection::open(data_dir.join("chats.db")).unwrap();
        conn.execute(
            "INSERT INTO chats VALUES (?1,'Brooke.png','Later',1,?2,0,'{}')",
            rusqlite::params![chat, modified],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages VALUES (?1,'msg-1',1,'Brooke',0,0,0,'[\"hi\"]',?2)",
            rusqlite::params![chat, swipes],
        )
        .unwrap();
    }

    fn sessions(store: &Store) -> Vec<String> {
        store
            .read_conn()
            .prepare("SELECT DISTINCT session_id FROM usage_event ORDER BY session_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect()
    }

    fn aim_pointer(home: &Path, data_dir: &Path) {
        std::fs::write(
            home.join(".wackchatter/library.json"),
            format!(
                "{{\"version\":1,\"dataDir\":{:?}}}",
                data_dir.display().to_string()
            ),
        )
        .unwrap();
    }

    /// A library goes on being read after the pointer has moved off it.
    ///
    /// The pointer names whichever install booted last. Two checkouts on one machine is
    /// an ordinary setup, and reading only the current one means the other silently stops
    /// being tracked the moment you launch its sibling.
    #[test]
    fn every_library_seen_stays_current_not_just_the_pointed_one() {
        let home = test_home("wc-all-libs");
        let store = test_store("wc-all-libs");
        let a = seed_named_library(&home, "A", "chat-a", LEGACY_SWIPE, 1756634405000);
        let b = seed_named_library(&home, "B", "chat-b", LEGACY_SWIPE, 1756548005000);
        let (a_dir, b_dir) = (
            a.parent().unwrap().to_path_buf(),
            b.parent().unwrap().to_path_buf(),
        );

        // Both get registered as the pointer visits them.
        aim_pointer(&home, &a_dir);
        collect(&store, &home).unwrap();
        aim_pointer(&home, &b_dir);
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), vec!["chat-a", "chat-b"]);

        // New work in A while the pointer still names B — the case that was broken.
        add_chat(&a_dir, "chat-a2", LEGACY_SWIPE, 1756720805000);
        collect(&store, &home).unwrap();
        assert!(
            sessions(&store).contains(&"chat-a2".to_string()),
            "A stopped being read"
        );

        // And new work in B is still picked up too.
        add_chat(&b_dir, "chat-b2", LEGACY_SWIPE, 1756720805000);
        collect(&store, &home).unwrap();
        assert_eq!(
            sessions(&store),
            vec!["chat-a", "chat-a2", "chat-b", "chat-b2"]
        );
    }

    /// Version 4 works on a copy of version 3's library: the same identity and the same
    /// chats, each with its own cursor, or the newest chat of one hides what is new in the other.
    #[test]
    fn version_4s_copy_is_read_beside_the_original_and_shared_chats_count_once() {
        let home = test_home("wc-v4");
        let store = test_store("wc-v4");
        let old = seed_named_library(&home, "Old", "chat-a", LEGACY_SWIPE, 1756634405000);
        let old = old.parent().unwrap().to_path_buf();
        let new = seed_named_library(
            &home,
            &format!("{APP_DATA}/WackChatter/Library"),
            "chat-a",
            LEGACY_SWIPE,
            1756634405000,
        );
        let new = new.parent().unwrap().to_path_buf();
        std::fs::copy(old.join(".wackchatter"), new.join(".wackchatter")).unwrap();
        std::fs::write(new.join("wackchatter.json"), "{}").unwrap();
        aim_pointer(&home, &old);
        let count = |store: &Store| -> i64 {
            store
                .read_conn()
                .query_row("SELECT COUNT(*) FROM usage_event", [], |r| r.get(0))
                .unwrap()
        };

        // Nobody is in it yet.
        add_chat(&new, "chat-new", LEGACY_SWIPE, 1756635000000);
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), ["chat-a"]);

        // Somebody goes on in version 3, later than anything in the copy.
        std::fs::create_dir_all(new.join("characters")).unwrap();
        std::fs::write(new.join("characters/Ayla.png"), "").unwrap();
        add_chat(&old, "chat-old", LEGACY_SWIPE, 1756720805000);
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), ["chat-a", "chat-new", "chat-old"]);
        assert_eq!(count(&store), 3, "chat-a is in both and counts once");

        add_chat(&new, "chat-newer", LEGACY_SWIPE, 1756700000000);
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), ["chat-a", "chat-new", "chat-newer", "chat-old"]);
        assert_eq!(count(&store), 4);
        assert_eq!(collect(&store, &home).unwrap(), 0, "an idle sync reads nothing");
    }

    /// Without version 3 there is no `~/.wackchatter` when recording is off.
    #[test]
    fn version_4_alone_is_enough() {
        let home = test_home("wc-v4-alone");
        let store = test_store("wc-v4-alone");
        let name = format!("{APP_DATA}/WackChatter/Library");
        let db = seed_named_library(&home, &name, "chat-a", LEGACY_SWIPE, 1756634405000);
        let characters = db.parent().unwrap().join("characters");
        std::fs::create_dir_all(&characters).unwrap();
        std::fs::write(characters.join("Ayla.png"), "").unwrap();
        std::fs::remove_dir_all(home.join(".wackchatter")).unwrap();
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), ["chat-a"]);
    }

    /// An unplugged drive is not a deleted library.
    #[test]
    fn a_library_that_goes_missing_is_skipped_and_picked_up_again() {
        let home = test_home("wc-missing-lib");
        let store = test_store("wc-missing-lib");
        let a = seed_named_library(&home, "A", "chat-a", LEGACY_SWIPE, 1756634405000);
        let a_dir = a.parent().unwrap().to_path_buf();
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), vec!["chat-a"]);

        // The drive comes out. The sync must not fail, and the library must not be
        // forgotten — being unreachable now says nothing about being gone for good.
        let stashed = home.join("stashed.db");
        std::fs::rename(&a, &stashed).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        assert_eq!(
            sessions(&store),
            vec!["chat-a"],
            "history must survive the absence"
        );

        // It comes back with new work on it, and is read without being re-pointed at.
        std::fs::rename(&stashed, &a).unwrap();
        add_chat(&a_dir, "chat-a2", LEGACY_SWIPE, 1756720805000);
        collect(&store, &home).unwrap();
        assert_eq!(sessions(&store), vec!["chat-a", "chat-a2"]);
    }

    #[test]
    fn a_missing_or_broken_pointer_leaves_the_log_working() {
        let home = test_home("wc-nopointer");
        let store = test_store("wc-nopointer");
        seed_log(&home, &format!("{LINE}\n"));
        std::fs::write(home.join(".wackchatter/library.json"), "{ not json").unwrap();

        assert_eq!(collect(&store, &home).unwrap(), 1);
    }
    #[test]
    fn durable_segments_replay_without_losing_ledger_quality() {
        let home = test_home("wc-v2-replay");
        let store = test_store("wc-v2-replay-store");
        let dir = home.join(".wackchatter/usage/v2/2026-10");
        std::fs::create_dir_all(&dir).unwrap();
        let mut record: serde_json::Value = serde_json::from_str(LINE).unwrap();
        record["v"] = serde_json::json!(2);
        record["library_id"] = serde_json::json!("lib");
        record["provider_name"] = serde_json::json!("My connection");
        record["outcome"] = serde_json::json!("completed");
        let path = dir.join("writer.jsonl");
        std::fs::write(&path, record.to_string()).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 0);
        std::fs::write(&path, format!("{}\n", record)).unwrap();
        assert_eq!(collect(&store, &home).unwrap(), 1);
        let mut transcript = parse_log_line(LINE).unwrap();
        transcript.cache_read_tokens = 0;
        transcript.reasoning_tokens = None;
        transcript.ttft_ms = None;
        transcript.provider_name = None;
        transcript.purpose = None;
        let context = WackContext {
            rank: 1,
            library_id: Some("lib".into()),
            character_id: Some("Ayla.png".into()),
            legacy_id: None,
        };
        store
            .insert_wackchatter(&[transcript.clone()], &[context])
            .unwrap();
        let detail = crate::wackchatter::usage(&store, Some("lib"), 0, None).unwrap();
        assert_eq!(detail.totals.events, 1);
        assert_eq!(detail.totals.cache_read_tokens, 4096);
        assert_eq!(detail.providers[0].name, "My connection");
        transcript.session_id = Some("branch".into());
        store
            .insert_wackchatter(
                &[transcript],
                &[WackContext {
                    rank: 1,
                    library_id: Some("lib".into()),
                    character_id: Some("Ayla.png".into()),
                    legacy_id: None,
                }],
            )
            .unwrap();
        assert_eq!(
            crate::wackchatter::usage(&store, Some("lib"), 0, Some("branch"))
                .unwrap()
                .calls
                .len(),
            1
        );
        assert_eq!(
            crate::wackchatter::usage(&store, Some("lib"), 0, None)
                .unwrap()
                .totals
                .events,
            1
        );
        // Replacing with a longer file must replay its prefix, not skip the first record.
        record["id"] = serde_json::json!("replacement-generation");
        std::fs::write(&path, format!("{}\n{}\n", record, record)).unwrap();
        collect(&store, &home).unwrap();
        assert_eq!(
            crate::wackchatter::usage(&store, None, 0, None)
                .unwrap()
                .totals
                .events,
            2
        );
    }
    #[test]
    fn measured_transcript_beats_estimated_ledger_in_either_order() {
        for reverse in [false, true] {
            let store = test_store(if reverse {
                "wc-quality-reverse"
            } else {
                "wc-quality-forward"
            });
            let measured = parse_log_line(LINE).unwrap();
            let mut estimated = measured.clone();
            estimated.estimated = true;
            estimated.output_tokens = 99999;
            let items = if reverse {
                vec![(measured, 1), (estimated, 2)]
            } else {
                vec![(estimated, 2), (measured, 1)]
            };
            for (event, rank) in items {
                store
                    .insert_wackchatter(
                        &[event],
                        &[WackContext {
                            rank,
                            library_id: Some("lib".into()),
                            ..Default::default()
                        }],
                    )
                    .unwrap();
            }
            let d = crate::wackchatter::usage(&store, Some("lib"), 0, None).unwrap();
            assert_eq!(d.totals.estimated_tokens, 0);
            assert_eq!(d.totals.output_tokens, 612);
            assert_eq!(d.totals.measured_events, 1);
        }
    }
    #[test]
    fn source_wide_usage_keeps_unattributed_and_unpriced_history() {
        let store = test_store("wc-unattributed");
        let mut e = parse_log_line(LINE).unwrap();
        e.ts = 1;
        e.estimated = true;
        e.session_id = None;
        store
            .insert_wackchatter(
                &[e],
                &[WackContext {
                    rank: 2,
                    ..Default::default()
                }],
            )
            .unwrap();
        store.reprice_all().unwrap();
        let cost: Option<f64> = store
            .read_conn()
            .query_row("SELECT cost_usd FROM usage_event", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cost, None, "repricing must never price estimated tokens");
        let d = crate::wackchatter::usage(&store, None, 0, Some("unknown")).unwrap();
        assert_eq!(d.totals.events, 1);
        assert_eq!(d.totals.cost_usd, None);
        assert_eq!(d.totals.measured_events, 0);
        assert_eq!(d.calls.len(), 1);
        assert_eq!(
            crate::wackchatter::usage(&store, None, 90, None)
                .unwrap()
                .totals
                .events,
            0
        );
        assert_eq!(
            crate::wackchatter::usage(&store, Some("lib"), 0, None)
                .unwrap()
                .totals
                .events,
            0
        );
    }
    #[test]
    fn copied_generations_keep_original_attribution_and_scoped_conversations() {
        let store = test_store("wc-copied-context");
        let original = parse_log_line(LINE).unwrap();
        let mut copied = original.clone();
        copied.session_id = Some("copied-chat".into());
        for (event, rank, library, character) in [
            (original, 2, "original-library", "Z.png"),
            (copied, 1, "copied-library", "A.png"),
        ] {
            store
                .insert_wackchatter(
                    &[event],
                    &[WackContext {
                        rank,
                        library_id: Some(library.into()),
                        character_id: Some(character.into()),
                        legacy_id: None,
                    }],
                )
                .unwrap();
        }
        let all = crate::wackchatter::usage(&store, None, 0, None).unwrap();
        assert_eq!(all.totals.events, 1);
        assert_eq!(all.characters[0].name, "original-library · Z.png");
        let copied = crate::wackchatter::usage(&store, Some("copied-library"), 0, None).unwrap();
        assert_eq!(copied.conversations[0].name, "copied-chat");
        assert_eq!(copied.characters[0].name, "A.png");
        assert_eq!(
            crate::wackchatter::usage(&store, Some("copied-library"), 0, Some("copied-chat"))
                .unwrap()
                .calls
                .len(),
            1
        );
    }
}
