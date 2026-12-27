//! The WackChatter page: current-library statistics from its transcripts,
//! alongside the WackChatter ledger's measured token usage.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use jiff::Timestamp;
use rusqlite::{params, Connection, OptionalExtension};

use crate::aggregate::{self, TOKENS};
use crate::collectors::wackchatter::library_key;
use crate::collectors::clean_model;
use crate::models::ModelAlias;
use crate::pages::overview::Range;
use crate::pages::{days_between, next_date, utc_date};
use crate::rollup::{format_day, ts_to_day, RollupCache};
use crate::store::{open_readonly, Store};
use crate::wackchatter::{
    character_files, character_looks, co_creator_sessions, current_library_path, file_version, has, pinned_colors,
};

/// Known purposes in chart, legend and table order. Unknown additive purposes
/// follow, largest measured token count first.
pub const FEATURE_ORDER: [&str; 13] = [
    "chat",
    "summary",
    "memory",
    "recap",
    "arena",
    "impersonate",
    "cocreator",
    "cocreatorSideChat",
    "persona",
    "groupDirector",
    "groupProfiles",
    "presetCocreator",
    "presetTest",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WackLibraryState {
    Ready,
    Missing,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackCharacter {
    pub id: String,
    pub name: String,
    /// `0xRRGGBB`, WackChatter's pinned colour or a portrait-derived aura.
    pub color: u32,
    pub first_chat: Option<i64>,
    pub total_replies: i64,
    pub has_portrait: bool,
    pub portrait_version: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WackHabits {
    pub user_messages: i64,
    pub replies: i64,
    pub swipes: i64,
    pub avg_user_chars: f64,
    pub avg_reply_chars: f64,
    pub longest_reply_chars: i64,
    /// Extra swipes beyond each reply's first: the times a reply was rerolled.
    pub rerolls: i64,
    pub rerolled_replies: i64,
    pub reasoning_swipes: i64,
    pub branched_chats: i64,
    pub deleted_chats: i64,
    pub co_creator_sessions: i64,
    pub longest_chat_messages: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackChatterLibrary {
    pub state: WackLibraryState,
    pub id: String,
    pub name: String,
    pub since: Option<i64>,
    pub characters: Vec<WackCharacter>,
    pub top_character: Option<String>,
    pub habits: WackHabits,
    pub has_messages: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackCastActivity {
    pub character_id: String,
    pub replies: i64,
    pub chats: i64,
    /// Replies in the last twelve UTC calendar months, oldest first.
    pub spark: [i64; 12],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BucketUnit {
    Day,
    Week,
    Month,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackBucket {
    pub start: String,
    pub end: String,
    pub messages: i64,
    /// Top three characters attributed to this bucket's messages.
    pub top: Vec<(String, i64)>,
    pub partial: bool,
    pub current: bool,
    /// Projected end-of-month messages, only on a current partial month.
    pub pace: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackBuckets {
    pub unit: BucketUnit,
    pub items: Vec<WackBucket>,
    pub best: Option<usize>,
}

impl Default for WackBuckets {
    fn default() -> Self {
        WackBuckets { unit: BucketUnit::Day, items: Vec::new(), best: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackFeature {
    pub name: String,
    pub tokens: i64,
    pub estimated: i64,
    pub calls: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackFeatureDay {
    pub date: String,
    pub tokens: i64,
    pub estimated: i64,
    /// What the measured tokens cost, when any of them are priced.
    pub cost_usd: Option<f64>,
    /// Measured tokens aligned with [`WackChatterRange::features`].
    pub by_feature: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WackOutcomes {
    pub completed: i64,
    pub cancelled: i64,
    pub failed: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackModelRow {
    pub model: String,
    pub swipes: i64,
    pub kept: i64,
    pub timed_swipes: i64,
    pub total_ms: f64,
    pub timed_tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WackWhen {
    /// Local hour of day, Monday-first weekday, all-time current and longest
    /// streaks; the rest are range-scoped.
    pub hours: [i64; 24],
    pub weekdays: [i64; 7],
    pub peak_hour: Option<u8>,
    pub best_weekday: Option<u8>,
    pub night_share: f64,
    pub current_streak: i64,
    pub longest_streak: i64,
    pub active_days: i64,
    /// Days in the selected window; for all time, from the first dated
    /// message through today.
    pub range_days: i64,
    pub busiest_day: Option<(String, i64)>,
    /// Messages with timestamps that went into the hour/weekday buckets.
    pub dated_messages: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WackChatterRange {
    pub range: Range,
    pub library_id: String,
    pub has_messages: bool,
    pub has_usage: bool,
    pub tokens: i64,
    pub estimated_tokens: i64,
    pub generations: i64,
    pub cost_usd: Option<f64>,
    pub messages: i64,
    pub user_messages: i64,
    pub replies: i64,
    pub swipes: i64,
    pub chats: i64,
    pub groups: i64,
    pub cast: Vec<WackCastActivity>,
    pub buckets: WackBuckets,
    pub features: Vec<WackFeature>,
    pub days: Vec<WackFeatureDay>,
    pub outcomes: WackOutcomes,
    pub models: Vec<WackModelRow>,
    pub when: WackWhen,
}

fn empty_library(state: WackLibraryState, id: String, name: String) -> WackChatterLibrary {
    WackChatterLibrary {
        state,
        id,
        name,
        since: None,
        characters: Vec::new(),
        top_character: None,
        habits: WackHabits::default(),
        has_messages: false,
    }
}

fn library_name(root: &Path) -> String {
    root.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "library".into())
}

fn count_deleted_backups(root: &Path) -> i64 {
    let mut n = 0;
    let Ok(entries) = fs::read_dir(root.join("backups")) else { return 0 };
    for f in entries.flatten() {
        if f.path().extension().is_none_or(|s| s != "json") {
            continue;
        }
        let Ok(bytes) = fs::read(f.path()) else { continue };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
        if v["id"].is_string() && v["messages"].is_array() {
            n += 1;
        }
    }
    n
}

fn stem(id: &str) -> String {
    id.strip_suffix(".png").unwrap_or(id).to_string()
}

/// Current-library facts: characters, auras, the all-time habits and the
/// backup trash count. This runs only when the library's source stamp moves.
pub fn wackchatter_library(home: &Path) -> Result<WackChatterLibrary, String> {
    let Some(root) = current_library_path(home) else {
        return Ok(empty_library(WackLibraryState::Missing, String::new(), String::new()));
    };
    let id = library_key(&root);
    let name = library_name(&root);
    if !root.join("chats.db").exists() {
        return Ok(empty_library(WackLibraryState::Unavailable, id, name));
    }
    let db = open_readonly(&root.join("chats.db"))
        .map_err(|e| format!("WackChatter library: {e}"))?;
    db.execute_batch("BEGIN").map_err(|e| e.to_string())?;

    let speaker = if has(&db, "messages", "character_id") {
        "COALESCE(m.character_id,c.character_id)"
    } else {
        "c.character_id"
    };
    // One pass over the messages gathers everything but their swipes' details:
    // each transcript is JSON, and parsing it is nearly all of the work.
    let (mut user_messages, mut user_chars, mut user_texts) = (0i64, 0i64, 0i64);
    let (mut replies, mut reply_chars, mut reply_texts) = (0i64, 0i64, 0i64);
    let (mut longest_reply_chars, mut rerolls, mut rerolled) = (0i64, 0i64, 0i64);
    let mut per_chat: HashMap<String, i64> = HashMap::new();
    let mut people: BTreeMap<String, (i64, Option<i64>)> = BTreeMap::new();
    {
        let mut stmt = db
            .prepare(&format!(
                "SELECT m.chat_id, m.is_user, {speaker}, c.created, \
                 length(json_extract(m.swipes,'$['||m.swipe_id||']')), \
                 CASE WHEN m.is_user=0 THEN json_array_length(m.swipes) END \
                 FROM messages m JOIN chats c ON c.id=m.chat_id \
                 WHERE m.is_system=0 AND (m.is_user=1 OR (m.is_user=0 AND m.position>0))"
            ))
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let chat: &str = row.get_ref(0).and_then(|v| Ok(v.as_str()?)).map_err(|e| e.to_string())?;
            let is_user: bool = row.get(1).map_err(|e| e.to_string())?;
            let chars: Option<i64> = row.get(4).map_err(|e| e.to_string())?;
            match per_chat.get_mut(chat) {
                Some(n) => *n += 1,
                None => {
                    per_chat.insert(chat.to_string(), 1);
                }
            }
            if is_user {
                user_messages += 1;
                user_chars += chars.unwrap_or(0);
                user_texts += chars.is_some() as i64;
                continue;
            }
            replies += 1;
            reply_chars += chars.unwrap_or(0);
            reply_texts += chars.is_some() as i64;
            longest_reply_chars = longest_reply_chars.max(chars.unwrap_or(0));
            let extra = (row.get::<_, Option<i64>>(5).map_err(|e| e.to_string())?.unwrap_or(0) - 1).max(0);
            rerolls += extra;
            rerolled += (extra > 0) as i64;
            if let Some(id) = row.get::<_, Option<String>>(2).map_err(|e| e.to_string())? {
                let entry = people.entry(id).or_insert((0, None));
                entry.0 += 1;
                entry.1 = min_opt(entry.1, row.get(3).map_err(|e| e.to_string())?);
            }
        }
    }
    let average = |sum: i64, n: i64| if n > 0 { sum as f64 / n as f64 } else { 0.0 };
    let avg_user_chars = average(user_chars, user_texts);
    let avg_reply_chars = average(reply_chars, reply_texts);
    let longest_chat_messages = per_chat.values().copied().max().unwrap_or(0);

    let (swipes, reasoning_swipes): (i64, i64) = db
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(COALESCE(json_extract(s.value,'$.extra.reasoning'),'')<>''),0) \
             FROM messages m JOIN chats c ON c.id=m.chat_id, json_each(m.swipe_info) s \
             WHERE m.is_user=0 AND m.is_system=0 AND m.position>0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| e.to_string())?;

    if has(&db, "chats", "character_id") {
        let mut stmt = db
            .prepare("SELECT character_id, MIN(created) FROM chats WHERE character_id IS NOT NULL GROUP BY 1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, first) = row.map_err(|e| e.to_string())?;
            let entry = people.entry(id).or_insert((0, None));
            entry.1 = min_opt(entry.1, first);
        }
    }

    let files = character_files(&root);
    let pinned = pinned_colors(&root).characters;
    let ids: Vec<&str> = people.keys().map(String::as_str).collect();
    let looks = character_looks(&root, &ids, &files, &pinned);
    let mut characters: Vec<WackCharacter> = people
        .into_iter()
        .zip(looks)
        .map(|((id, (total_replies, first_chat)), (name, color))| {
            let file = files.get(&id);
            WackCharacter {
                name: name.unwrap_or_else(|| stem(&id)),
                color,
                id,
                first_chat,
                total_replies,
                has_portrait: file.is_some(),
                portrait_version: file.map(|p| file_version(p)).unwrap_or(0),
            }
        })
        .collect();
    characters.sort_by(|a, b| b.total_replies.cmp(&a.total_replies).then_with(|| a.id.cmp(&b.id)));
    let top_character = characters.first().map(|c| c.id.clone());

    let since: Option<i64> = db
        .query_row("SELECT MIN(created) FROM chats", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let branched_chats: i64 = if has(&db, "chats", "metadata") {
        db.query_row(
            "SELECT COUNT(*) FROM chats WHERE json_extract(metadata,'$.branchedFrom') IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?
    } else {
        0
    };
    let co_creator_sessions = co_creator_sessions(&root, &db);
    let deleted_chats = count_deleted_backups(&root);
    let has_messages = user_messages + replies > 0;

    Ok(WackChatterLibrary {
        state: WackLibraryState::Ready,
        id,
        name,
        since,
        characters,
        top_character,
        habits: WackHabits {
            user_messages,
            replies,
            swipes,
            avg_user_chars,
            avg_reply_chars,
            longest_reply_chars,
            rerolls,
            rerolled_replies: rerolled,
            reasoning_swipes,
            branched_chats,
            deleted_chats,
            co_creator_sessions,
            longest_chat_messages,
        },
        has_messages,
    })
}

fn min_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

pub(super) fn date_days_ago(today: &str, days: i64) -> String {
    today
        .parse::<jiff::civil::Date>()
        .ok()
        .and_then(|d| d.checked_add(jiff::Span::new().days(-days)).ok())
        .map(|d| d.to_string())
        .unwrap_or_else(|| today.to_string())
}

pub(super) fn midnight_ms(date: &str) -> i64 {
    format!("{date}T00:00:00Z")
        .parse::<Timestamp>()
        .map(|t| t.as_millisecond())
        .unwrap_or(0)
}

fn date_run(start: &str, end: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut d = start.to_string();
    let limit = end.to_string();
    while d <= limit && out.len() < 40_000 {
        out.push(d.clone());
        let next = next_date(&d);
        if next == d {
            break;
        }
        d = next;
    }
    out
}

fn last_months(today: &str, n: usize) -> Vec<String> {
    let year: i32 = today[0..4].parse().unwrap_or(1970);
    let month: i32 = today[5..7].parse().unwrap_or(1);
    let end = year * 12 + (month - 1);
    (0..n as i32)
        .map(|i| {
            let v = end - (n as i32 - 1 - i);
            format!("{:04}-{:02}", v.div_euclid(12), v.rem_euclid(12) + 1)
        })
        .collect()
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 { 29 } else { 28 }
        }
    }
}

fn streaks(days: &BTreeMap<String, i64>, today: &str) -> (i64, i64) {
    let mut longest = 0i64;
    let mut run = 0i64;
    let mut prev: Option<String> = None;
    for date in days.keys() {
        run = if let Some(p) = &prev {
            if days_between(p, date) == Some(1) { run + 1 } else { 1 }
        } else {
            1
        };
        longest = longest.max(run);
        prev = Some(date.clone());
    }
    let mut cursor = if days.contains_key(today) {
        today.to_string()
    } else {
        date_days_ago(today, 1)
    };
    let mut current = 0i64;
    while days.contains_key(&cursor) && current < 100_000 {
        current += 1;
        cursor = date_days_ago(&cursor, 1);
    }
    (current, longest)
}

fn display_model(raw: &str, ts: i64, aliases: &[ModelAlias]) -> String {
    let cleaned = clean_model(raw.trim());
    let name = if cleaned.is_empty() { "unknown" } else { cleaned.as_str() };
    aliases
        .iter()
        .find(|a| a.alias == name && ts >= a.from_ts && ts < a.until_ts)
        .map(|a| a.canonical.clone())
        .unwrap_or_else(|| name.to_string())
}

fn feature_rank(name: &str) -> usize {
    FEATURE_ORDER.iter().position(|p| *p == name).unwrap_or(FEATURE_ORDER.len())
}

#[derive(Default)]
struct ModelAcc {
    swipes: i64,
    kept: i64,
    timed_swipes: i64,
    total_ms: f64,
    timed_tokens: i64,
}

fn bucket_dates(range: Range, start_date: Option<&str>, today: &str, first_message: Option<&str>) -> Vec<(String, String, bool, bool, Option<i32>)> {
    // (start, end, partial, current, pace)
    match range {
        Range::D7 => {
            let start = start_date.unwrap_or(today);
            date_run(start, today)
                .into_iter()
                .map(|d| {
                    let current = d == today;
                    (d.clone(), d, false, current, None)
                })
                .collect()
        }
        Range::D30 | Range::D90 | Range::Y1 => {
            let n = range.days();
            let start = start_date.unwrap_or(today);
            let mut cursor = start.to_string();
            let first_len = if n % 7 == 0 { 7 } else { n % 7 };
            let mut out = Vec::new();
            let mut first = true;
            while cursor.as_str() <= today {
                let len = if first { first_len } else { 7 };
                first = false;
                let list = date_run(&cursor, today);
                let end = list.get((len as usize).saturating_sub(1)).cloned().unwrap_or_else(|| cursor.clone());
                let partial = end.as_str() < today && len < 7;
                let current = end == today;
                out.push((cursor.clone(), end.clone(), partial, current, None));
                let next = date_run(&end, today).get(1).cloned();
                match next {
                    Some(x) if x.as_str() <= today => cursor = x,
                    _ => break,
                }
            }
            out
        }
        Range::All => {
            let Some(first) = first_message else { return Vec::new() };
            let mut year: i32 = first[0..4].parse().unwrap_or(1970);
            let mut month: i32 = first[5..7].parse().unwrap_or(1);
            let ty: i32 = today[0..4].parse().unwrap_or(1970);
            let tm: i32 = today[5..7].parse().unwrap_or(1);
            let mut out = Vec::new();
            loop {
                let last = days_in_month(year, month);
                let month_start = format!("{year:04}-{month:02}-01");
                let month_end = format!("{year:04}-{month:02}-{last:02}");
                let start = if year == ty && month == tm {
                    month_start
                } else if first > month_start.as_str() && out.is_empty() {
                    first.to_string()
                } else {
                    month_start
                };
                let end = if year == ty && month == tm { today.to_string() } else { month_end.clone() };
                let current = year == ty && month == tm;
                let partial = start > format!("{year:04}-{month:02}-01") || end < month_end;
                let pace = if current && partial && start <= end {
                    Some(last)
                } else {
                    None
                };
                out.push((start, end, partial, current, pace));
                if year == ty && month == tm {
                    break;
                }
                month += 1;
                if month > 12 {
                    month = 1;
                    year += 1;
                }
            }
            out
        }
    }
}

fn build_buckets(
    range: Range,
    start_date: Option<&str>,
    today: &str,
    daily: &BTreeMap<String, i64>,
    char_daily: &BTreeMap<String, BTreeMap<String, i64>>,
) -> WackBuckets {
    let first_message = if range == Range::All { daily.keys().next().map(String::as_str) } else { None };
    let defs = bucket_dates(range, start_date, today, first_message);
    let unit = match range {
        Range::D7 => BucketUnit::Day,
        Range::D30 | Range::D90 | Range::Y1 => BucketUnit::Week,
        Range::All => BucketUnit::Month,
    };
    let mut items = Vec::with_capacity(defs.len());
    for (start, end, partial, current, pace) in defs {
        let messages: i64 = daily.range(start.clone()..=end.clone()).map(|(_, v)| *v).sum();
        let mut counts: BTreeMap<String, i64> = BTreeMap::new();
        for (_, by_char) in char_daily.range(start.clone()..=end.clone()) {
            for (id, n) in by_char {
                *counts.entry(id.clone()).or_insert(0) += *n;
            }
        }
        let mut top: Vec<(String, i64)> = counts.into_iter().filter(|(_, n)| *n > 0).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top.truncate(3);
        let pace = pace.and_then(|month_len| {
            if messages <= 0 || start > end {
                return None;
            }
            let elapsed = days_between(&start, &end)? + 1;
            if elapsed <= 0 {
                None
            } else {
                Some(((messages as f64) / elapsed as f64 * month_len as f64).round() as i64)
            }
        });
        items.push(WackBucket { start, end, messages, top, partial, current, pace });
    }
    let full: Vec<usize> = items.iter().enumerate().filter(|(_, b)| !b.partial).map(|(i, _)| i).collect();
    let candidates: Vec<usize> = if full.is_empty() { (0..items.len()).collect() } else { full };
    let best = candidates
        .into_iter()
        .max_by(|&a, &b| items[a].messages.cmp(&items[b].messages).then_with(|| b.cmp(&a)));
    WackBuckets { unit, items, best }
}

pub(super) type UsageSummary = (
    i64,
    i64,
    i64,
    Option<f64>,
    Vec<WackFeature>,
    Vec<WackFeatureDay>,
    WackOutcomes,
    bool,
);

/// The ledger's usage for a library, or for one of its characters.
pub(super) fn source_usage(
    store: &Store,
    library_id: &str,
    character: Option<&str>,
    start_ms: Option<i64>,
    now: i64,
) -> Result<UsageSummary, String> {
    let cache = RollupCache::get(store).map_err(|e| e.to_string())?;
    let conn = store.read_conn();
    let Some(source): Option<i64> = conn
        .prepare_cached("SELECT id FROM dict_source WHERE text = 'wackchatter'")
        .map_err(|e| e.to_string())?
        .query_row([], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?
    else {
        return Ok((0, 0, 0, None, Vec::new(), Vec::new(), WackOutcomes::default(), false));
    };
    let labels: HashMap<i64, String> = {
        let mut stmt = conn.prepare_cached("SELECT id, text FROM dict_label").map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    let sql = format!(
        "SELECT u.ts, u.model_ref, u.purpose_ref, u.outcome_ref, u.estimated, \
         {TOKENS} AS tokens, u.output_tokens, u.cost_usd \
         FROM event u \
         WHERE u.source_ref = ?1 AND (?2 IS NULL OR u.ts >= ?2) AND u.ts <= ?3 \
           AND EXISTS (SELECT 1 FROM wackchatter_membership m WHERE m.event_id=u.source_event_id AND m.library_id=?4 \
             AND (?5 IS NULL OR m.character_id=?5))"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![source, start_ms, now, library_id, character]).map_err(|e| e.to_string())?;
    let mut calls = 0i64;
    let mut measured_total = 0i64;
    let mut estimated_total = 0i64;
    let mut cost: Option<f64> = None;
    let mut features: HashMap<i64, (i64, i64, i64)> = HashMap::new();
    let mut daily_int: BTreeMap<i32, HashMap<i64, (i64, i64)>> = BTreeMap::new();
    let mut daily_cost: HashMap<i32, f64> = HashMap::new();
    let mut outcomes = WackOutcomes::default();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let ts: i64 = row.get(0).map_err(|e| e.to_string())?;
        let model_ref: i64 = row.get(1).map_err(|e| e.to_string())?;
        if cache.resolve_raw_model_ref(model_ref, ts).is_none_or(|(_, hidden)| hidden) {
            continue;
        }
        let purpose_ref: i64 = row.get(2).map_err(|e| e.to_string())?;
        let outcome_ref: i64 = row.get(3).map_err(|e| e.to_string())?;
        let estimated: i64 = row.get(4).map_err(|e| e.to_string())?;
        let tokens: i64 = row.get(5).map_err(|e| e.to_string())?;
        let output: i64 = row.get(6).map_err(|e| e.to_string())?;
        let row_cost: Option<f64> = row.get(7).map_err(|e| e.to_string())?;
        let purpose_key = if labels.get(&purpose_ref).is_some_and(|s| !s.is_empty()) {
            purpose_ref
        } else {
            0
        };
        let outcome = labels.get(&outcome_ref).map(String::as_str).unwrap_or("");
        calls += 1;
        let (measured, est) = if estimated == 0 { (tokens, 0) } else { (0, output) };
        measured_total += measured;
        estimated_total += est;
        if measured > 0 {
            if let Some(c) = row_cost {
                *cost.get_or_insert(0.0) += c;
                *daily_cost.entry(ts_to_day(ts)).or_insert(0.0) += c;
            }
        }
        let f = features.entry(purpose_key).or_insert((0, 0, 0));
        f.0 += measured;
        f.1 += est;
        f.2 += 1;
        let d = daily_int.entry(ts_to_day(ts)).or_default();
        let e = d.entry(purpose_key).or_insert((0, 0));
        e.0 += measured;
        e.1 += est;
        match outcome {
            "completed" => outcomes.completed += 1,
            "cancelled" => outcomes.cancelled += 1,
            "failed" => outcomes.failed += 1,
            _ => {}
        }
    }
    // Fold `purpose_key == 0` with any literal `"chat"` label ref into one key by name.
    let mut by_name: HashMap<String, (i64, i64, i64)> = HashMap::new();
    let label_name = |k: i64| -> &str {
        if k == 0 {
            "chat"
        } else {
            labels.get(&k).map(String::as_str).unwrap_or("chat")
        }
    };
    for (&k, &(m, e, c)) in &features {
        let slot = by_name.entry(label_name(k).to_string()).or_insert((0, 0, 0));
        slot.0 += m;
        slot.1 += e;
        slot.2 += c;
    }
    let mut feature_names: Vec<String> = by_name.keys().cloned().collect();
    feature_names.sort_by(|a, b| {
        feature_rank(a)
            .cmp(&feature_rank(b))
            .then_with(|| by_name[b].0.cmp(&by_name[a].0))
            .then_with(|| a.cmp(b))
    });
    let feature_index: HashMap<&str, usize> =
        feature_names.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    let feature_list: Vec<WackFeature> = feature_names
        .iter()
        .map(|name| {
            let (tokens, estimated, calls) = by_name[name];
            WackFeature { name: name.clone(), tokens, estimated, calls }
        })
        .collect();
    let first_day_num = match start_ms {
        Some(ms) => Some(ms.div_euclid(86_400_000) as i32),
        None => daily_int.keys().next().copied(),
    };
    let days = if let Some(first) = first_day_num {
        let end = now.div_euclid(86_400_000) as i32;
        let last = first.max(end);
        let mut out = Vec::with_capacity((last - first + 1) as usize);
        for day in first..=last {
            let mut by_feature = vec![0i64; feature_names.len()];
            let mut tokens = 0i64;
            let mut estimated = 0i64;
            if let Some(d) = daily_int.get(&day) {
                for (&k, &(m, e)) in d {
                    if let Some(&i) = feature_index.get(label_name(k)) {
                        by_feature[i] += m;
                        tokens += m;
                        estimated += e;
                    }
                }
            }
            out.push(WackFeatureDay { date: format_day(day), tokens, estimated, cost_usd: daily_cost.get(&day).copied(), by_feature });
        }
        out
    } else {
        Vec::new()
    };
    Ok((
        measured_total,
        estimated_total,
        calls,
        cost,
        feature_list,
        days,
        outcomes,
        calls > 0,
    ))
}

/// The library WackChatter points at, when it can be read.
pub(super) fn readable_library(home: &Path) -> Result<PathBuf, String> {
    let Some(root) = current_library_path(home) else {
        return Err("No WackChatter library found.".into());
    };
    if !root.join("chats.db").exists() {
        return Err("This WackChatter library is unavailable. Reconnect its drive or start WackChatter with this library.".into());
    }
    Ok(root)
}

/// Today, and the first day of `range` (`None` for all time), in UTC.
pub(super) fn window(range: Range, now: i64) -> (String, Option<String>) {
    let today = utc_date(now);
    let start = (range != Range::All).then(|| date_days_ago(&today, range.days() - 1));
    (today, start)
}

/// Who a message is by: a group's speaker, or the chat's character.
pub(super) fn speaker_sql(db: &Connection) -> &'static str {
    if has(db, "messages", "character_id") {
        "COALESCE(m.character_id,c.character_id)"
    } else {
        "c.character_id"
    }
}

pub(super) fn kind_sql(db: &Connection) -> &'static str {
    if has(db, "chats", "kind") { "c.kind" } else { "'direct'" }
}

/// When the swipe a message shows was sent, in epoch ms.
pub(super) const SENT_MS: &str = "CAST(strftime('%s',COALESCE(\
    NULLIF(json_extract(m.swipe_info,'$['||m.swipe_id||'].send_date'),''), \
    NULLIF(json_extract(m.swipe_info,'$['||m.swipe_id||'].gen_finished'),''))) AS INTEGER)*1000";

/// When messages were sent: the local clock and weekdays of `hour_buckets`
/// (messages by UTC hour), and the record of `daily` (the range's days) and
/// `all_daily` (every day), both UTC.
pub(super) fn when_played(
    range: Range,
    today: &str,
    tz: &TimeZone,
    hour_buckets: HashMap<i64, i64>,
    daily: &BTreeMap<String, i64>,
    all_daily: &BTreeMap<String, i64>,
) -> WackWhen {
    // Local wall-clock histogram from UTC hour buckets.
    let mut hours = [0i64; 24];
    let mut weekdays = [0i64; 7];
    let mut dated_messages = 0i64;
    for (h, n) in hour_buckets {
        if let Ok(t) = Timestamp::from_millisecond(h * 3_600_000) {
            let z = t.to_zoned(tz.clone());
            hours[z.hour().rem_euclid(24) as usize] += n;
            weekdays[z.weekday().to_monday_zero_offset() as usize] += n;
            dated_messages += n;
        }
    }
    let (current_streak, longest_streak) = streaks(all_daily, today);
    let active_days = daily.len() as i64;
    let range_days = match range {
        Range::All => all_daily
            .keys()
            .next()
            .and_then(|first| days_between(first, today))
            .map(|n| n + 1)
            .unwrap_or(0),
        _ => range.days(),
    };
    let busiest_day = daily
        .iter()
        .fold(None::<(String, i64)>, |best, (day, n)| match best {
            Some((d, v)) if v >= *n => Some((d, v)),
            _ => Some((day.clone(), *n)),
        });
    let peak_hour = if dated_messages > 0 {
        hours
            .iter()
            .enumerate()
            .max_by(|(i, a), (j, b)| a.cmp(b).then_with(|| j.cmp(i)))
            .map(|(i, _)| i as u8)
    } else {
        None
    };
    let best_weekday = if dated_messages > 0 {
        weekdays
            .iter()
            .enumerate()
            .max_by(|(i, a), (j, b)| a.cmp(b).then_with(|| j.cmp(i)))
            .map(|(i, _)| i as u8)
    } else {
        None
    };
    let night = (0..6).chain(22..24).map(|h| hours[h]).sum::<i64>();
    let night_share = if dated_messages > 0 { night as f64 / dated_messages as f64 } else { 0.0 };
    WackWhen {
        hours,
        weekdays,
        peak_hour,
        best_weekday,
        night_share,
        current_streak,
        longest_streak,
        active_days,
        range_days,
        busiest_day,
        dated_messages,
    }
}

/// The models behind every reply swipe in range, or behind one character's,
/// most swipes first, and how many of that character's swipes reasoned first.
pub(super) fn model_rows(
    store: &Store,
    db: &Connection,
    character: Option<&str>,
    start_ms: Option<i64>,
    now: i64,
) -> Result<(Vec<WackModelRow>, i64), String> {
    let aliases = store.get_model_aliases().map_err(|e| e.to_string())?;
    let swipe_ts = "COALESCE(NULLIF(json_extract(s.value,'$.gen_finished'),''), NULLIF(json_extract(s.value,'$.send_date'),''))";
    let swipe_ms = format!("CAST(strftime('%s',{swipe_ts}) AS INTEGER)*1000");
    let swipe_pred = "((?1 IS NULL AND (ts_ms IS NULL OR ts_ms <= ?2)) OR (?1 IS NOT NULL AND ts_ms IS NOT NULL AND ts_ms >= ?1 AND ts_ms <= ?2))";
    let speaker = speaker_sql(db);
    // Reasoning can be long, so it is read for one character only.
    let reasoned = "CASE WHEN ?3 IS NOT NULL THEN COALESCE(json_extract(s.value,'$.extra.reasoning'),'')<>'' ELSE 0 END";
    let mut reasoning_swipes = 0i64;
    let mut model_acc: BTreeMap<String, ModelAcc> = BTreeMap::new();
    {
        let sql = format!(
            "WITH swipe AS (SELECT {swipe_ms} AS ts_ms, json_extract(s.value,'$.extra.model') AS raw_model, \
             s.key AS idx, m.swipe_id, COALESCE(json_extract(s.value,'$.extra.token_count'),0) AS tokens, \
             (julianday(json_extract(s.value,'$.gen_finished'))-julianday(json_extract(s.value,'$.gen_started')))*86400000.0 AS elapsed, {reasoned} AS reasoned \
             FROM messages m JOIN chats c ON c.id=m.chat_id, json_each(m.swipe_info) s \
             WHERE m.is_user=0 AND m.is_system=0 AND m.position>0 AND (?3 IS NULL OR {speaker}=?3)) \
             SELECT ts_ms, raw_model, idx, swipe_id, tokens, elapsed, reasoned FROM swipe WHERE {swipe_pred}"
        );
        let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![start_ms, now, character]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let ts: Option<i64> = row.get(0).map_err(|e| e.to_string())?;
            let raw: Option<String> = row.get(1).map_err(|e| e.to_string())?;
            let idx: i64 = row.get(2).map_err(|e| e.to_string())?;
            let swipe_id: i64 = row.get(3).map_err(|e| e.to_string())?;
            let tokens: i64 = row.get(4).map_err(|e| e.to_string())?;
            let elapsed: Option<f64> = row.get(5).map_err(|e| e.to_string())?;
            reasoning_swipes += row.get::<_, i64>(6).map_err(|e| e.to_string())?;
            let model = display_model(raw.as_deref().unwrap_or(""), ts.unwrap_or(0), &aliases);
            let acc = model_acc.entry(model).or_default();
            acc.swipes += 1;
            if idx == swipe_id {
                acc.kept += 1;
            }
            if let Some(ms) = elapsed.filter(|ms| ms.is_finite() && *ms > 0.0) {
                acc.timed_swipes += 1;
                acc.total_ms += ms;
                acc.timed_tokens += tokens;
            }
        }
    }
    let mut models: Vec<WackModelRow> = model_acc
        .into_iter()
        .map(|(model, a)| WackModelRow {
            model,
            swipes: a.swipes,
            kept: a.kept,
            timed_swipes: a.timed_swipes,
            total_ms: a.total_ms,
            timed_tokens: a.timed_tokens,
        })
        .collect();
    models.sort_by(|a, b| b.swipes.cmp(&a.swipes).then_with(|| a.model.cmp(&b.model)));
    Ok((models, reasoning_swipes))
}

pub(super) fn range_at(
    store: &Store,
    home: &Path,
    range: Range,
    now: i64,
    tz: &TimeZone,
) -> Result<WackChatterRange, String> {
    let root = readable_library(home)?;
    let library_id = library_key(&root);
    let (today, start_date) = window(range, now);
    let start_ms = start_date.as_deref().map(midnight_ms);

    let db = open_readonly(&root.join("chats.db")).map_err(|e| format!("WackChatter library: {e}"))?;
    db.execute_batch("BEGIN").map_err(|e| e.to_string())?;
    let (kind, speaker) = (kind_sql(&db), speaker_sql(&db));

    // One single scan of `messages JOIN chats` extracts `sent_ms` once per
    // message and fills range totals, daily/character counts, local hours,
    // 12-month sparklines and all-time streak dates together.
    let months = last_months(&today, 12);
    let month_ym: Vec<(i32, u32)> = months
        .iter()
        .filter_map(|m| {
            let (y, mo) = m.split_once('-')?;
            Some((y.parse().ok()?, mo.parse().ok()?))
        })
        .collect();
    let spark_start = months.first().map(|m| midnight_ms(&format!("{m}-01")));

    let mut user_messages = 0i64;
    let mut replies = 0i64;
    let mut chats_set: HashSet<String> = HashSet::new();
    let mut groups_set: HashSet<String> = HashSet::new();
    let mut daily_int: BTreeMap<i32, i64> = BTreeMap::new();
    let mut char_daily_int: BTreeMap<i32, BTreeMap<String, i64>> = BTreeMap::new();
    let mut hour_buckets: HashMap<i64, i64> = HashMap::new();
    let mut replies_by_char: HashMap<String, i64> = HashMap::new();
    let mut chats_by_char_set: HashMap<String, HashSet<String>> = HashMap::new();
    let mut spark: HashMap<String, [i64; 12]> = HashMap::new();
    let mut all_daily_int: BTreeMap<i32, i64> = BTreeMap::new();

    {
        let sql = format!(
            "SELECT m.chat_id, m.position, m.is_user, c.character_id, {kind}, {speaker}, {SENT_MS} \
             FROM messages m JOIN chats c ON c.id=m.chat_id \
             WHERE m.is_system=0 AND (m.is_user=1 OR (m.is_user=0 AND m.position>0))"
        );
        let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let chat_id: String = row.get(0).map_err(|e| e.to_string())?;
            let position: i64 = row.get(1).map_err(|e| e.to_string())?;
            let is_user: i64 = row.get(2).map_err(|e| e.to_string())?;
            let owner: Option<String> = row.get(3).map_err(|e| e.to_string())?;
            let msg_kind: Option<String> = row.get(4).map_err(|e| e.to_string())?;
            let msg_speaker: Option<String> = row.get(5).map_err(|e| e.to_string())?;
            let ms: Option<i64> = row.get(6).map_err(|e| e.to_string())?;

            let is_reply = is_user == 0 && position > 0;
            let is_group = msg_kind.as_deref() == Some("group");

            if let Some(t) = ms {
                if t <= now {
                    let day = ts_to_day(t);
                    *all_daily_int.entry(day).or_insert(0) += 1;

                    if is_reply {
                        if let (Some(sp), Some(ss)) = (msg_speaker.as_deref(), spark_start) {
                            if t >= ss {
                                let (y, mo, _) = RollupCache::civil_ymd(day);
                                if let Some(idx) = month_ym.iter().position(|&ym| ym == (y, mo)) {
                                    spark.entry(sp.to_string()).or_insert([0; 12])[idx] += 1;
                                }
                            }
                        }
                    }
                }
            }

            let in_total = match (start_ms, ms) {
                (None, None) => true,
                (None, Some(t)) => t <= now,
                (Some(s), Some(t)) => t >= s && t <= now,
                (Some(_), None) => false,
            };
            if in_total {
                if is_user == 1 {
                    user_messages += 1;
                } else if is_reply {
                    replies += 1;
                }
                if is_group {
                    groups_set.insert(chat_id.clone());
                }
                chats_set.insert(chat_id.clone());
            }

            if let Some(t) = ms {
                let in_dated = start_ms.is_none_or(|s| t >= s) && t <= now;
                if in_dated {
                    let day = ts_to_day(t);
                    *daily_int.entry(day).or_insert(0) += 1;
                    *hour_buckets.entry(t / 3_600_000).or_insert(0) += 1;

                    let character = if is_group {
                        if is_user == 0 { msg_speaker.as_deref() } else { None }
                    } else {
                        owner.as_deref()
                    };
                    if let Some(cid) = character {
                        *char_daily_int.entry(day).or_default().entry(cid.to_string()).or_insert(0) += 1;
                        chats_by_char_set.entry(cid.to_string()).or_default().insert(chat_id);
                    }
                    if is_reply {
                        if let Some(sp) = msg_speaker {
                            *replies_by_char.entry(sp).or_insert(0) += 1;
                        }
                    }
                }
            }
        }
    }

    let messages = user_messages + replies;
    let chats = chats_set.len() as i64;
    let groups = groups_set.len() as i64;

    let daily: BTreeMap<String, i64> =
        daily_int.into_iter().map(|(d, n)| (format_day(d), n)).collect();
    let char_daily: BTreeMap<String, BTreeMap<String, i64>> =
        char_daily_int.into_iter().map(|(d, m)| (format_day(d), m)).collect();
    let all_daily: BTreeMap<String, i64> =
        all_daily_int.into_iter().map(|(d, n)| (format_day(d), n)).collect();

    let mut cast: Vec<WackCastActivity> = replies_by_char
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(id, replies)| WackCastActivity {
            chats: chats_by_char_set.get(&id).map_or(0, |s| s.len() as i64),
            spark: spark.remove(&id).unwrap_or([0; 12]),
            character_id: id,
            replies,
        })
        .collect();
    cast.sort_by(|a, b| b.replies.cmp(&a.replies).then_with(|| a.character_id.cmp(&b.character_id)));

    let (models, _) = model_rows(store, &db, None, start_ms, now)?;
    let swipes: i64 = models.iter().map(|m| m.swipes).sum();
    let when = when_played(range, &today, tz, hour_buckets, &daily, &all_daily);
    let buckets = build_buckets(range, start_date.as_deref(), &today, &daily, &char_daily);

    let (tokens, estimated_tokens, generations, cost_usd, features, days, outcomes, has_usage) =
        source_usage(store, &library_id, None, start_ms, now)?;

    Ok(WackChatterRange {
        range,
        library_id,
        has_messages: messages > 0,
        has_usage,
        tokens,
        estimated_tokens,
        generations,
        cost_usd,
        messages,
        user_messages,
        replies,
        swipes,
        chats,
        groups,
        cast,
        buckets,
        features,
        days,
        outcomes,
        models,
        when,
    })
}

/// Build the selected range for the current WackChatter library.
pub fn wackchatter_range(store: &Store, home: &Path, range: Range) -> Result<WackChatterRange, String> {
    range_at(store, home, range, aggregate::now_ms(), &TimeZone::system())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wackchatter;
    use rusqlite::Connection;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn home(tag: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tt-wc-page-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed(h: &Path) -> PathBuf {
        let lib = h.join("library");
        fs::create_dir_all(lib.join("characters")).unwrap();
        fs::create_dir_all(h.join(".wackchatter")).unwrap();
        fs::write(lib.join(".wackchatter"), r#"{"created":"lib-1"}"#).unwrap();
        fs::write(
            h.join(".wackchatter/library.json"),
            json!({"dataDir":lib}).to_string(),
        )
        .unwrap();
        let db = Connection::open(lib.join("chats.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE chats(id TEXT PRIMARY KEY,character_id TEXT,kind TEXT,title TEXT,created INTEGER,modified INTEGER,metadata TEXT); \
             CREATE TABLE messages(chat_id TEXT,id TEXT,position INTEGER,is_user INTEGER,is_system INTEGER,swipe_id INTEGER,swipes TEXT,swipe_info TEXT,persona_id TEXT,character_id TEXT); \
             CREATE TABLE cocreator_sessions(id TEXT);",
        )
        .unwrap();
        lib
    }

    fn add_chat(db: &Connection, id: &str, owner: Option<&str>, kind: &str, created: i64) {
        db.execute(
            "INSERT INTO chats VALUES(?1,?2,?3,'chat',?4,?4,'{}')",
            params![id, owner, kind, created],
        )
        .unwrap();
    }

    fn add_message(
        db: &Connection,
        chat: &str,
        id: &str,
        pos: i64,
        user: bool,
        speaker: Option<&str>,
        time: &str,
        texts: &[&str],
        tokens: i64,
        model: &str,
        secs: i64,
    ) {
        let start_ms = time.parse::<Timestamp>().map(|t| t.as_millisecond()).unwrap_or(0);
        let finished = Timestamp::from_millisecond(start_ms + secs * 1000)
            .map(|t| t.to_string())
            .unwrap_or_else(|_| time.to_string());
        let mut infos = Vec::new();
        for _ in texts {
            infos.push(json!({
                "send_date": time,
                "gen_started": time,
                "gen_finished": finished,
                "extra": {"model": model, "api": "test", "token_count": tokens, "usage_reported": true, "reasoning": "why"}
            }));
        }
        db.execute(
            "INSERT INTO messages VALUES(?1,?2,?3,?4,0,0,?5,?6,NULL,?7)",
            params![
                chat,
                id,
                pos,
                user as i64,
                json!(texts).to_string(),
                json!(infos).to_string(),
                speaker
            ],
        )
        .unwrap();
    }

    #[test]
    fn version_fours_library_takes_the_place_of_the_one_it_was_copied_from() {
        let h = home("version-4");
        let old = seed(&h);
        let app = h.join(crate::collectors::wackchatter::APP_DATA).join("WackChatter");
        let new = app.join("Library");
        fs::create_dir_all(new.join("characters")).unwrap();
        fs::copy(old.join(".wackchatter"), new.join(".wackchatter")).unwrap();
        fs::copy(old.join("chats.db"), new.join("chats.db")).unwrap();
        fs::write(new.join("wackchatter.json"), "{}").unwrap();
        add_chat(&Connection::open(old.join("chats.db")).unwrap(), "c1", Some("A.png"), "direct", 1000);
        let db = Connection::open(new.join("chats.db")).unwrap();
        for id in ["c1", "c2"] {
            add_chat(&db, id, Some("B.png"), "direct", 1000);
        }
        db.execute("INSERT INTO cocreator_sessions VALUES('s1')", []).unwrap();
        let shown = || {
            let lib = wackchatter_library(&h).unwrap();
            assert_eq!(lib.id, "lib-1", "a copy goes by the same name");
            (lib.name, lib.top_character.unwrap(), lib.habits.co_creator_sessions)
        };

        // The app makes an empty library by itself, and that is nobody's yet.
        fs::write(new.join("characters/.DS_Store"), "").unwrap();
        assert_eq!(shown(), ("library".into(), "A.png".into(), 0));
        let before = wackchatter::source_stamp(&h);
        fs::write(new.join("characters/B.png"), "").unwrap();
        assert_eq!(shown(), ("Library".into(), "B.png".into(), 1));
        assert_ne!(wackchatter::source_stamp(&h), before);

        // Its sessions are folders. A deleted one from version 3 leaves an empty one.
        for (id, file) in [("s1", "session.jsonl"), ("s2", "session.jsonl"), ("s3", "from-3.json")] {
            let folder = new.join("cocreator/sessions").join(id);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(file), "{}").unwrap();
        }
        assert_eq!(shown().2, 2);

        // Moved to a drive, it is still the one, also while that isn't there.
        drop(db);
        let drive = h.join("Drive");
        fs::rename(&new, &drive).unwrap();
        assert_eq!(shown().0, "library");
        fs::write(app.join("library.json"), json!({"version":1,"library":drive}).to_string()).unwrap();
        assert_eq!(shown().0, "Drive");
        fs::rename(&drive, h.join("unplugged")).unwrap();
        assert!(wackchatter_library(&h).unwrap().state == WackLibraryState::Unavailable);
    }

    #[test]
    fn auras_stay_with_their_character_and_follow_a_replaced_portrait() {
        let h = home("auras");
        let lib = seed(&h);
        let db = Connection::open(lib.join("chats.db")).unwrap();
        let paint = |id: &str, size: u32, rgb: [u8; 3]| {
            let px = image::Rgba([rgb[0], rgb[1], rgb[2], 255]);
            let img = image::RgbaImage::from_pixel(size, size, px);
            img.save_with_format(lib.join("characters").join(id), image::ImageFormat::Png).unwrap();
        };
        for (i, id) in ["A.png", "B.png", "None.png", "Pin.png"].into_iter().enumerate() {
            add_chat(&db, &format!("c{i}"), Some(id), "direct", 1000);
        }
        paint("A.png", 48, [220, 40, 80]);
        paint("B.png", 48, [40, 80, 220]);
        paint("Pin.png", 48, [40, 220, 80]);
        fs::write(
            lib.join("settings.json"),
            json!({"dialogueColors":{"characters":{"Pin.png":"#2dd4bf"}}}).to_string(),
        )
        .unwrap();
        let colors = || -> BTreeMap<String, u32> {
            wackchatter_library(&h).unwrap().characters.into_iter().map(|c| (c.id, c.color)).collect()
        };
        let first = colors();
        assert_eq!(first["A.png"], 0xdc2850);
        assert_eq!(first["B.png"], 0x2850dc);
        assert_eq!(first["Pin.png"], 0x2dd4bf);
        assert_eq!(colors(), first, "an unchanged library keeps its colours");
        paint("A.png", 64, [200, 160, 20]);
        let next = colors();
        assert_eq!(next["A.png"], 0xc8a014);
        assert_eq!(next["B.png"], first["B.png"]);
        assert_eq!(next["None.png"], first["None.png"]);
        let _ = fs::remove_dir_all(&h);
    }

    #[test]
    fn library_and_range_follow_the_current_pointer_only() {
        let h = home("pointer");
        let lib = seed(&h);
        let db = Connection::open(lib.join("chats.db")).unwrap();
        add_chat(&db, "c1", Some("A.png"), "direct", 1000);
        add_message(&db, "c1", "u1", 1, true, None, "2026-12-18T10:00:00Z", &["hi"], 0, "m", 0);
        add_message(&db, "c1", "r1", 2, false, Some("A.png"), "2026-12-18T10:01:00Z", &["hello", "again"], 100, "anthropic/claude-x", 10);
        let l = wackchatter_library(&h).unwrap();
        assert_eq!(l.state, WackLibraryState::Ready);
        assert_eq!(l.characters.len(), 1);
        assert_eq!(l.characters[0].total_replies, 1);
        assert_eq!(l.habits.swipes, 2);
        assert_eq!(l.habits.rerolls, 1);
        let now = "2026-12-18T12:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
        let r = range_at(&Store::open(&h.join("u.db")).unwrap(), &h, Range::D7, now, &TimeZone::UTC).unwrap();
        assert_eq!(r.messages, 2);
        assert_eq!(r.replies, 1);
        assert_eq!(r.swipes, 2);
        assert_eq!(r.chats, 1);
        assert_eq!(r.models[0].model, "claude-x");
        assert_eq!(r.models[0].kept, 1);
        assert_eq!(r.models[0].timed_swipes, 2);
        assert!((r.models[0].total_ms - 20_000.0).abs() < 5.0);
        assert_eq!(r.cast.len(), 1);
        assert_eq!(r.when.peak_hour, Some(10));
        assert_eq!(&r.buckets.unit, &BucketUnit::Day);
        assert_eq!(r.buckets.items.len(), 7);
    }

    #[test]
    fn missing_and_unavailable_states_are_explicit() {
        let h = home("missing");
        assert_eq!(wackchatter_library(&h).unwrap().state, WackLibraryState::Missing);
        let lib = seed(&h);
        fs::remove_file(lib.join("chats.db")).unwrap();
        assert_eq!(wackchatter_library(&h).unwrap().state, WackLibraryState::Unavailable);
    }

    #[test]
    fn streaks_tolerate_today_not_happening_yet() {
        let mut days = BTreeMap::new();
        for d in ["2026-12-15", "2026-12-16", "2026-12-17"] {
            days.insert(d.to_string(), 1);
        }
        assert_eq!(streaks(&days, "2026-12-18"), (3, 3));
        days.insert("2026-12-14".into(), 1);
        assert_eq!(streaks(&days, "2026-12-18"), (4, 4));
    }

    #[test]
    fn palette_picks_a_colour_from_a_saturated_image() {
        let mut px = Vec::new();
        for _ in 0..48 {
            for _ in 0..48 {
                px.extend_from_slice(&[220, 40, 80, 255]);
            }
        }
        let p = wackchatter::palette_from_rgba(&px, 48, 48);
        assert_eq!(p.first().copied(), Some([220, 40, 80]));
    }
    fn event(id: &str, ts: i64, model: &str, input: i64, output: i64, purpose: &str, outcome: Option<&str>, estimated: bool) -> crate::models::UsageEvent {
        use crate::models::{Source, UsageEvent};
        UsageEvent {
            source: Source::WackChatter,
            source_event_id: id.into(),
            ts,
            session_id: Some("chat".into()),
            project: None,
            provider: Some("openrouter".into()),
            provider_name: None,
            model: Some(model.into()),
            input_tokens: input,
            output_tokens: output,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated,
            purpose: Some(purpose.into()),
            outcome: outcome.map(str::to_string),
            workspace: None,
            subagent_id: None,
            mode: None,
        }
    }

    #[test]
    fn usage_keeps_measured_and_estimated_apart_and_filters_library_and_hidden() {
        use crate::store::WackContext;
        let h = home("usage");
        let _lib = seed(&h);
        let lib_id = wackchatter_library(&h).unwrap().id;
        let store = Store::open(&h.join("u.db")).unwrap();
        let now = "2026-12-18T12:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
        let ts = now - 3_600_000;
        let ctx = |library: &str| WackContext { rank: 2, library_id: Some(library.into()), character_id: None, legacy_id: None };
        let mut measured = event("e1", ts, "claude-sonnet", 600, 400, "chat", Some("completed"), false);
        measured.cache_read_tokens = 100;
        let hidden = event("e2", ts, "hidden-model", 500, 0, "summary", Some("cancelled"), false);
        let estimated = event("e3", ts, "claude-sonnet", 0, 200, "chat", None, true);
        let other = event("e4", ts, "claude-sonnet", 9999, 0, "chat", None, false);
        store
            .insert_wackchatter(
                &[
                    measured.clone(),
                    hidden.clone(),
                    estimated.clone(),
                    other.clone(),
                ],
                &[
                    ctx(&lib_id),
                    ctx(&lib_id),
                    ctx(&lib_id),
                    ctx("another-library"),
                ],
            )
            .unwrap();
        store.hide_models(&["hidden-model".into()]).unwrap();
        let r = range_at(&store, &h, Range::D30, now, &TimeZone::UTC).unwrap();
        assert_eq!(r.tokens, 1_100);
        assert_eq!(r.estimated_tokens, 200);
        assert_eq!(r.generations, 2);
        assert_eq!(r.features.len(), 1);
        assert_eq!(r.features[0].name, "chat");
        assert_eq!(r.features[0].calls, 2);
        assert_eq!(r.features[0].tokens, 1_100);
        assert_eq!(r.features[0].estimated, 200);
        assert_eq!(r.outcomes.completed, 1);
        assert_eq!(r.outcomes.cancelled, 0);
        let day = r.days.iter().find(|d| d.date == "2026-12-18").unwrap();
        assert_eq!(day.tokens, 1_100);
        assert_eq!(day.estimated, 200);
    }

    #[test]
    fn buckets_group_direct_and_group_messages_by_character() {
        let h = home("buckets");
        let lib = seed(&h);
        let db = Connection::open(lib.join("chats.db")).unwrap();
        add_chat(&db, "d", Some("A.png"), "direct", 1000);
        add_chat(&db, "g", None, "group", 1000);
        add_message(&db, "d", "u", 1, true, None, "2026-12-18T10:00:00Z", &["hi"], 0, "m", 0);
        add_message(&db, "d", "r", 2, false, Some("A.png"), "2026-12-18T10:01:00Z", &["hello"], 10, "m", 1);
        add_message(&db, "g", "u", 1, true, None, "2026-12-18T10:02:00Z", &["hi all"], 0, "m", 0);
        add_message(&db, "g", "r", 2, false, Some("B.png"), "2026-12-18T10:03:00Z", &["hey"], 10, "m", 1);
        let now = "2026-12-18T12:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
        let store = Store::open(&h.join("u.db")).unwrap();
        let r = range_at(&store, &h, Range::D7, now, &TimeZone::UTC).unwrap();
        assert_eq!(r.messages, 4);
        assert_eq!(r.chats, 2);
        assert_eq!(r.groups, 1);
        let b = r.buckets.items.last().unwrap();
        assert_eq!(b.messages, 4);
        let top: HashMap<_, _> = b.top.iter().cloned().collect();
        assert_eq!(top.get("A.png"), Some(&2));
        assert_eq!(top.get("B.png"), Some(&1));
    }

    #[test]
    fn bucket_windows_are_whole_utc_days_and_trailing_weeks() {
        let d30 = bucket_dates(Range::D30, Some("2026-11-18"), "2026-12-17", None);
        assert_eq!(d30.len(), 5);
        assert_eq!((d30[0].0.as_str(), d30[0].1.as_str()), ("2026-11-18", "2026-11-19"));
        assert!(d30[0].2);
        assert!(!d30[0].3);
        assert_eq!((d30[4].0.as_str(), d30[4].1.as_str()), ("2026-12-11", "2026-12-17"));
        let d90 = bucket_dates(Range::D90, Some("2026-09-19"), "2026-12-17", None);
        assert_eq!(d90.len(), 13);
        assert_eq!((d90[0].0.as_str(), d90[0].1.as_str()), ("2026-09-19", "2026-09-24"));
        let all = bucket_dates(Range::All, None, "2026-12-17", Some("2026-08-15"));
        assert_eq!(all.len(), 5);
        assert!(all[0].2, "the first month starts mid-month");
        assert!(all[4].3 && all[4].2, "the current month is partial");
    }

    #[test]
    fn stamp_changes_with_library_assets_and_portraits_are_resized() {
        let h = home("stamp");
        let lib = seed(&h);
        let db = Connection::open(lib.join("chats.db")).unwrap();
        add_chat(&db, "c1", Some("A.png"), "direct", 1000);
        let img = image::RgbaImage::from_pixel(48, 72, image::Rgba([220, 40, 80, 255]));
        img.save_with_format(lib.join("characters/A.png"), image::ImageFormat::Png).unwrap();
        let before = wackchatter::source_stamp(&h);
        std::thread::sleep(std::time::Duration::from_millis(2));
        fs::write(lib.join("settings.json"), "{}").unwrap();
        let after = wackchatter::source_stamp(&h);
        assert_ne!(before, after, "settings changes move the stamp");
        let (w, hh, rgba) = wackchatter::portrait_rgba(&lib, "A.png", 200, 300).unwrap();
        assert_eq!((w, hh), (200, 300));
        assert_eq!(rgba.len(), 200 * 300 * 4);
        let mid = (150 * 200 + 100) * 4;
        assert!((rgba[mid] as i32 - 220).abs() <= 3);
        let lib_snap = wackchatter_library(&h).unwrap();
        assert_eq!(lib_snap.characters[0].has_portrait, true);
        assert_eq!(lib_snap.characters[0].color & 0xff0000, 0xdc0000);
    }

}
