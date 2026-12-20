//! One WackChatter character's card: what you two have written over a range,
//! day by day, the record behind it, the models that voiced them and who you
//! were with them.
//!
//! Counts follow the WackChatter page's, so a card agrees with its place in
//! the cast: a reply belongs to whoever spoke it, in a direct chat or a group,
//! and your messages count in a character's own chats only. Only lengths and
//! counts leave the library, never text.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use jiff::tz::TimeZone;
use rusqlite::params;

use crate::aggregate;
use crate::collectors::wackchatter::library_key;
use crate::pages::overview::Range;
use crate::pages::wackchatter::{
    kind_sql, midnight_ms, model_rows, readable_library, source_usage, speaker_sql, when_played, window, WackFeature,
    WackHabits, WackModelRow, WackWhen, SENT_MS,
};
use crate::pages::{fold_quiet, CardDay, Column};
use crate::rollup::{format_day, ts_to_day};
use crate::store::{open_readonly, Store};
use crate::wackchatter::{has, persona_name};

/// Who you were in a character's chats, and how much you said as them.
#[derive(Debug, Clone, PartialEq)]
pub struct CardPersona {
    pub name: String,
    pub messages: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterCard {
    pub character: String,
    pub range: Range,
    /// Their place in the range's cast by replies, from 1, and how many are
    /// in it. `None` when they said nothing in the range.
    pub rank: Option<usize>,
    pub cast: usize,
    /// Their part of every reply in the range.
    pub share: f64,
    pub replies: i64,
    pub user_messages: i64,
    pub chats: i64,
    /// How many of those chats are groups.
    pub groups: i64,
    /// The most messages in one of those chats.
    pub longest_chat: i64,
    pub tokens: i64,
    pub estimated_tokens: i64,
    pub cost_usd: Option<f64>,
    /// Every day of the range, `calls` being the day's replies.
    pub days: Vec<CardDay>,
    pub peak: Option<usize>,
    /// When you last spoke, whatever the range.
    pub last_ts: Option<i64>,
    pub when: WackWhen,
    /// How you two write, over the range. What only a whole library has (the
    /// trash, branches, co-creator sessions) stays zero.
    pub habits: WackHabits,
    pub models: Vec<WackModelRow>,
    pub personas: Vec<CardPersona>,
    pub features: Vec<WackFeature>,
}

impl CharacterCard {
    /// The chart's columns: first reply to last, idle runs folded.
    pub fn columns(&self) -> Vec<Column> {
        fold_quiet(&self.days.iter().map(|d| d.calls > 0).collect::<Vec<_>>())
    }

    pub fn messages(&self) -> i64 {
        self.user_messages + self.replies
    }
}

/// The current library's card for `character`. One the library doesn't know
/// has a card too, with nothing on it.
pub fn character_card(store: &Store, home: &Path, character: &str, range: Range) -> Result<CharacterCard, String> {
    build(store, home, character, range, aggregate::now_ms(), &TimeZone::system())
}

fn build(store: &Store, home: &Path, character: &str, range: Range, now: i64, tz: &TimeZone) -> Result<CharacterCard, String> {
    let err = |e: rusqlite::Error| e.to_string();
    let root = readable_library(home)?;
    let (today, start_date) = window(range, now);
    let start_ms = start_date.as_deref().map(midnight_ms);
    let db = open_readonly(&root.join("chats.db")).map_err(|e| format!("WackChatter library: {e}"))?;
    db.execute_batch("BEGIN").map_err(err)?;

    let (kind, speaker) = (kind_sql(&db), speaker_sql(&db));
    let persona = if has(&db, "messages", "persona_id") { "m.persona_id" } else { "NULL" };
    // Everyone's replies are dated, for the rank and the share; only this
    // character's messages are measured.
    let sql = format!(
        "SELECT chat_id, is_user, speaker, sent, grouped, mine, persona, \
         CASE WHEN mine THEN length(json_extract(swipes,'$['||swipe_id||']')) END, \
         CASE WHEN mine AND NOT is_user THEN json_array_length(swipes) END \
         FROM (SELECT m.chat_id, m.is_user, {speaker} AS speaker, {SENT_MS} AS sent, {kind}='group' AS grouped, \
               CASE WHEN m.is_user THEN {kind}<>'group' AND c.character_id IS ?1 ELSE {speaker} IS ?1 END AS mine, \
               {persona} AS persona, m.swipes, m.swipe_id \
               FROM messages m JOIN chats c ON c.id=m.chat_id \
               WHERE m.is_system=0 AND (m.is_user=1 OR m.position>0)) \
         WHERE mine OR NOT is_user"
    );

    let mut replies_by: HashMap<String, i64> = HashMap::new();
    let mut habits = WackHabits::default();
    let (mut user_chars, mut user_texts, mut reply_chars, mut reply_texts) = (0i64, 0i64, 0i64, 0i64);
    let mut per_chat: HashMap<String, i64> = HashMap::new();
    let mut groups: HashSet<String> = HashSet::new();
    let mut personas: HashMap<Option<String>, i64> = HashMap::new();
    let mut replies_by_day: HashMap<i32, i64> = HashMap::new();
    let mut hour_buckets: HashMap<i64, i64> = HashMap::new();
    let mut daily: BTreeMap<String, i64> = BTreeMap::new();
    let mut all_daily: BTreeMap<String, i64> = BTreeMap::new();
    let mut last_ts = None;
    {
        let mut stmt = db.prepare(&sql).map_err(err)?;
        let mut rows = stmt.query(params![character]).map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            let Some(t) = row.get::<_, Option<i64>>(3).map_err(err)?.filter(|&t| t <= now) else { continue };
            let (is_user, mine): (bool, bool) = (row.get(1).map_err(err)?, row.get(5).map_err(err)?);
            let in_range = start_ms.is_none_or(|s| t >= s);
            if !is_user && in_range {
                if let Some(who) = row.get::<_, Option<String>>(2).map_err(err)? {
                    *replies_by.entry(who).or_insert(0) += 1;
                }
            }
            if !mine {
                continue;
            }
            last_ts = last_ts.max(Some(t));
            let day = ts_to_day(t);
            *all_daily.entry(format_day(day)).or_insert(0) += 1;
            if !in_range {
                continue;
            }
            *daily.entry(format_day(day)).or_insert(0) += 1;
            *hour_buckets.entry(t / 3_600_000).or_insert(0) += 1;
            let chat: String = row.get(0).map_err(err)?;
            if row.get(4).map_err(err)? {
                groups.insert(chat.clone());
            }
            *per_chat.entry(chat).or_insert(0) += 1;
            let chars: Option<i64> = row.get(7).map_err(err)?;
            if is_user {
                habits.user_messages += 1;
                user_chars += chars.unwrap_or(0);
                user_texts += chars.is_some() as i64;
                *personas.entry(row.get(6).map_err(err)?).or_insert(0) += 1;
                continue;
            }
            habits.replies += 1;
            reply_chars += chars.unwrap_or(0);
            reply_texts += chars.is_some() as i64;
            habits.longest_reply_chars = habits.longest_reply_chars.max(chars.unwrap_or(0));
            let extra = (row.get::<_, Option<i64>>(8).map_err(err)?.unwrap_or(0) - 1).max(0);
            habits.rerolls += extra;
            habits.rerolled_replies += (extra > 0) as i64;
            *replies_by_day.entry(day).or_insert(0) += 1;
        }
    }
    let average = |sum: i64, n: i64| if n > 0 { sum as f64 / n as f64 } else { 0.0 };
    habits.avg_user_chars = average(user_chars, user_texts);
    habits.avg_reply_chars = average(reply_chars, reply_texts);
    let longest_chat = per_chat.values().copied().max().unwrap_or(0);
    habits.longest_chat_messages = longest_chat;

    let (models, reasoning_swipes) = model_rows(store, &db, Some(character), start_ms, now)?;
    habits.swipes = models.iter().map(|m| m.swipes).sum();
    habits.reasoning_swipes = reasoning_swipes;

    // As the cast ranks them: by replies, then by id.
    let replies = habits.replies;
    let ahead = replies_by.iter().filter(|(id, n)| (-**n, id.as_str()) < (-replies, character)).count();
    let everyone: i64 = replies_by.values().sum();

    // Personas sharing a name (two deleted ones) read as one.
    let mut by_name: BTreeMap<String, i64> = BTreeMap::new();
    for (id, n) in personas {
        *by_name.entry(persona_name(&root, id.as_deref())).or_insert(0) += n;
    }
    let mut personas: Vec<CardPersona> =
        by_name.into_iter().map(|(name, messages)| CardPersona { name, messages }).collect();
    personas.sort_by_key(|p| std::cmp::Reverse(p.messages));

    let (tokens, estimated_tokens, _, cost_usd, features, usage_days, ..) =
        source_usage(store, &library_key(&root), Some(character), start_ms, now)?;
    let usage: HashMap<&str, (i64, Option<f64>)> =
        usage_days.iter().map(|d| (d.date.as_str(), (d.tokens, d.cost_usd))).collect();
    let last_day = ts_to_day(now);
    let first_day = start_ms.map(ts_to_day).or(replies_by_day.keys().min().copied()).unwrap_or(last_day);
    let days: Vec<CardDay> = (first_day..=last_day)
        .map(|day| {
            let date = format_day(day);
            let (tokens, cost_usd) = usage.get(date.as_str()).copied().unwrap_or((0, None));
            CardDay { tokens, calls: replies_by_day.get(&day).copied().unwrap_or(0), cost_usd, date }
        })
        .collect();
    let peak = days
        .iter()
        .enumerate()
        .filter(|(_, d)| d.calls > 0)
        .max_by_key(|(i, d)| (d.calls, std::cmp::Reverse(*i)))
        .map(|(i, _)| i);

    Ok(CharacterCard {
        character: character.to_string(),
        range,
        rank: (replies > 0).then_some(ahead + 1),
        cast: replies_by.len(),
        share: average(replies, everyone),
        replies,
        user_messages: habits.user_messages,
        chats: per_chat.len() as i64,
        groups: groups.len() as i64,
        longest_chat,
        tokens,
        estimated_tokens,
        cost_usd,
        days,
        peak,
        last_ts,
        when: when_played(range, &today, tz, hour_buckets, &daily, &all_daily),
        habits,
        models,
        personas,
        features,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use jiff::Timestamp;
    use rusqlite::Connection;
    use serde_json::json;

    use super::*;
    use crate::models::{Source, UsageEvent};
    use crate::store::WackContext;

    fn ms(time: &str) -> i64 {
        time.parse::<Timestamp>().unwrap().as_millisecond()
    }

    const NOW: &str = "2026-12-18T12:00:00Z";

    /// Ayla's two chats and Rowan's one, and a group they share. Ayla speaks
    /// on the 1st, the 10th (with a reroll) and, in the group, on the 18th.
    fn library(tag: &str) -> (PathBuf, Store) {
        let home = std::env::temp_dir().join(format!("tt-wc-card-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let lib = home.join("library");
        fs::create_dir_all(lib.join("personas")).unwrap();
        fs::create_dir_all(home.join(".wackchatter")).unwrap();
        fs::write(lib.join(".wackchatter"), r#"{"created":"lib-1"}"#).unwrap();
        fs::write(lib.join("personas/p1.json"), r#"{"name":"Jo"}"#).unwrap();
        fs::write(home.join(".wackchatter/library.json"), json!({ "dataDir": lib }).to_string()).unwrap();
        let db = Connection::open(lib.join("chats.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE chats(id TEXT PRIMARY KEY,character_id TEXT,kind TEXT,title TEXT,created INTEGER,modified INTEGER,metadata TEXT); \
             CREATE TABLE messages(chat_id TEXT,id TEXT,position INTEGER,is_user INTEGER,is_system INTEGER,swipe_id INTEGER,swipes TEXT,swipe_info TEXT,persona_id TEXT,character_id TEXT); \
             INSERT INTO chats VALUES('a1','Ayla.png','direct','',1,1,'{}'),('a2','Ayla.png','direct','',1,1,'{}'), \
                ('r','Rowan.png','direct','',1,1,'{}'),('g',NULL,'group','',1,1,'{}');",
        )
        .unwrap();
        let say = |chat: &str, pos: i64, speaker: Option<&str>, time: &str, texts: &[&str], persona: Option<&str>| {
            let info: Vec<_> = texts
                .iter()
                .map(|_| json!({"send_date": time, "gen_finished": time, "extra": {"model": "m", "reasoning": if pos == 2 { "why" } else { "" }}}))
                .collect();
            db.execute(
                "INSERT INTO messages VALUES(?1,?2,?3,?4,0,0,?5,?6,?7,?8)",
                params![chat, format!("{chat}{pos}"), pos, speaker.is_none(), json!(texts).to_string(), json!(info).to_string(), persona, speaker],
            )
            .unwrap();
        };
        // A greeting is nobody's reply.
        say("a1", 0, Some("Ayla.png"), "2026-12-01T09:00:00Z", &["welcome, traveller"], None);
        say("a1", 1, None, "2026-12-01T10:00:00Z", &["hi"], Some("p1"));
        say("a1", 2, Some("Ayla.png"), "2026-12-01T10:01:00Z", &["hello"], None);
        say("a2", 1, None, "2026-12-10T10:00:00Z", &["more"], Some("gone"));
        say("a2", 2, Some("Ayla.png"), "2026-12-10T10:01:00Z", &["of course", "no"], None);
        say("a2", 3, Some("Ayla.png"), "2026-12-10T10:02:00Z", &["and so on"], None);
        say("r", 1, None, "2026-12-18T10:00:00Z", &["rowan?"], Some("p1"));
        say("r", 2, Some("Rowan.png"), "2026-12-18T10:01:00Z", &["yes"], None);
        say("g", 1, None, "2026-12-18T11:00:00Z", &["all of you"], Some("p1"));
        say("g", 2, Some("Ayla.png"), "2026-12-18T11:01:00Z", &["here"], None);
        say("g", 3, Some("Rowan.png"), "2026-12-18T11:02:00Z", &["here"], None);
        let store = Store::open(&home.join("u.db")).unwrap();
        (home, store)
    }

    fn card(home: &Path, store: &Store, id: &str, range: Range) -> CharacterCard {
        build(store, home, id, range, ms(NOW), &TimeZone::UTC).unwrap()
    }

    #[test]
    fn a_card_counts_their_replies_everywhere_and_your_messages_in_their_chats() {
        let (home, store) = library("counts");
        let c = card(&home, &store, "Ayla.png", Range::All);
        assert_eq!((c.replies, c.user_messages, c.messages()), (4, 2, 6));
        assert_eq!((c.chats, c.groups, c.longest_chat), (3, 1, 3));
        assert_eq!((c.rank, c.cast), (Some(1), 2));
        assert!((c.share - 4.0 / 6.0).abs() < 1e-9);
        assert_eq!((c.habits.swipes, c.habits.rerolls, c.habits.rerolled_replies), (5, 1, 1));
        assert_eq!(c.habits.reasoning_swipes, 4, "the third message of a2 didn't reason");
        assert_eq!(c.habits.longest_reply_chars, 9);
        assert_eq!(c.habits.avg_user_chars, 3.0);
        assert_eq!(c.last_ts, Some(ms("2026-12-18T11:01:00Z")));
        assert_eq!((c.when.active_days, c.when.longest_streak), (3, 1));
        let personas: Vec<(&str, i64)> = c.personas.iter().map(|p| (p.name.as_str(), p.messages)).collect();
        assert_eq!(personas.len(), 2);
        assert!(personas.contains(&("Jo", 1)) && personas.contains(&("Deleted persona", 1)));
        // The 1st to the 18th, the idle runs between folded.
        assert_eq!(c.days.len(), 18);
        assert_eq!(c.days[9].calls, 2);
        assert_eq!(c.peak, Some(9));
        assert_eq!(
            c.columns(),
            [
                Column::Day(0),
                Column::Quiet { first: 1, days: 8 },
                Column::Day(9),
                Column::Quiet { first: 10, days: 7 },
                Column::Day(17)
            ]
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_range_narrows_the_counts_and_keeps_the_record() {
        let (home, store) = library("range");
        let c = card(&home, &store, "Ayla.png", Range::D7);
        assert_eq!((c.replies, c.user_messages, c.days.len()), (1, 0, 7));
        assert_eq!((c.rank, c.cast), (Some(2), 2), "Rowan said more this week");
        assert_eq!(c.habits.avg_user_chars, 0.0);
        assert_eq!(c.last_ts, Some(ms("2026-12-18T11:01:00Z")));

        let nobody = card(&home, &store, "Nobody.png", Range::All);
        assert_eq!((nobody.rank, nobody.replies, nobody.peak, nobody.last_ts), (None, 0, None, None));
        assert!(nobody.columns().is_empty() && nobody.models.is_empty());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn cards_agree_with_the_cast_on_the_page() {
        let (home, store) = library("cast");
        for range in [Range::D7, Range::All] {
            let cast = crate::pages::wackchatter::range_at(&store, &home, range, ms(NOW), &TimeZone::UTC).unwrap().cast;
            for (i, row) in cast.iter().enumerate() {
                let c = card(&home, &store, &row.character_id, range);
                assert_eq!((c.rank, c.replies, c.chats, c.cast), (Some(i + 1), row.replies, row.chats, cast.len()));
            }
        }
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn usage_is_the_characters_own() {
        let (home, store) = library("usage");
        let event = |id: &str, input: i64| UsageEvent {
            source: Source::WackChatter,
            source_event_id: id.into(),
            ts: ms("2026-12-10T10:01:00Z"),
            session_id: Some("a2".into()),
            project: None,
            provider: None,
            provider_name: None,
            model: Some("claude-sonnet".into()),
            input_tokens: input,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: Some("chat".into()),
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        };
        let lib = library_key(&home.join("library"));
        let of = |id: &str| WackContext { rank: 2, library_id: Some(lib.clone()), character_id: Some(id.into()), legacy_id: None };
        store.insert_wackchatter(&[event("e1", 700), event("e2", 50)], &[of("Ayla.png"), of("Rowan.png")]).unwrap();
        let c = card(&home, &store, "Ayla.png", Range::All);
        assert_eq!(c.tokens, 700);
        assert_eq!((c.days[9].tokens, c.days[9].calls), (700, 2));
        assert_eq!((c.features.len(), c.features[0].calls), (1, 1));
        let _ = fs::remove_dir_all(&home);
    }
}
