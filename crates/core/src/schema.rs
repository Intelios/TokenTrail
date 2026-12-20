//! Storage v2: how events are laid out on disk.
//!
//! Every string an event repeats (its source, session, folders, model,
//! provider and labels) is stored once in a dictionary (`dict_*`), and the
//! event points at it by id (`*_ref`). A ref of 0 means none: SQLite stores 0
//! in no bytes, and unlike NULL it can sit in a composite key (`usage_rollup`'s).
//!
//! The `usage_event` view puts the strings back under TokenTrail 1's column
//! names, so every query reads events exactly as it always has. Its
//! `INSTEAD OF` triggers intern what is written through it, for ad-hoc SQL and
//! tests; the app's own write paths go straight to `event`.
//!
//! A query about one model, folder or source narrows on the view's `*_ref`
//! columns, never its strings: a string test on the view cannot use an index
//! and reads every event (`aggregate::model_rows` and friends).

use std::collections::HashMap;

use rusqlite::Connection;

/// `PRAGMA user_version` of a storage v2 database. TokenTrail 1 never set it.
pub(crate) const STORAGE_VERSION: i64 = 2;

/// The interning dictionaries. Ids start at 1; 0 is never a dictionary id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Dict {
    /// Harness names (`claude_code`, …).
    Source,
    /// Raw model names, exactly as the harness wrote them.
    Model,
    /// Project and workspace folders: the raw cwd strings.
    Folder,
    /// Session ids and subagent ids.
    Session,
    /// Providers, provider names, purposes, outcomes and modes.
    Label,
}

impl Dict {
    const COUNT: usize = 5;

    #[inline]
    fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn table(self) -> &'static str {
        match self {
            Dict::Source => "dict_source",
            Dict::Model => "dict_model",
            Dict::Folder => "dict_folder",
            Dict::Session => "dict_session",
            Dict::Label => "dict_label",
        }
    }

    fn insert_sql(self) -> &'static str {
        match self {
            Dict::Source => "INSERT OR IGNORE INTO dict_source(text) VALUES (?1)",
            Dict::Model => "INSERT OR IGNORE INTO dict_model(text) VALUES (?1)",
            Dict::Folder => "INSERT OR IGNORE INTO dict_folder(text) VALUES (?1)",
            Dict::Session => "INSERT OR IGNORE INTO dict_session(text) VALUES (?1)",
            Dict::Label => "INSERT OR IGNORE INTO dict_label(text) VALUES (?1)",
        }
    }

    fn select_sql(self) -> &'static str {
        match self {
            Dict::Source => "SELECT id FROM dict_source WHERE text = ?1",
            Dict::Model => "SELECT id FROM dict_model WHERE text = ?1",
            Dict::Folder => "SELECT id FROM dict_folder WHERE text = ?1",
            Dict::Session => "SELECT id FROM dict_session WHERE text = ?1",
            Dict::Label => "SELECT id FROM dict_label WHERE text = ?1",
        }
    }
}

/// How one of `usage_event`'s columns is stored in `event`.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// As is, nullable or required by `event`'s own constraint.
    Plain,
    /// As is, `NOT NULL DEFAULT 0`: a write through the view may leave it out.
    Zero,
    /// As an id into a dictionary, in the named `event` column.
    Ref(&'static str, Dict),
}

/// `usage_event`'s columns after `id`, in the order a fresh TokenTrail
/// database declares them. `event` stores them in the same order.
pub(crate) const COLUMNS: [(&str, Kind); 24] = [
    ("source", Kind::Ref("source_ref", Dict::Source)),
    ("source_event_id", Kind::Plain),
    ("ts", Kind::Plain),
    ("session_id", Kind::Ref("session_ref", Dict::Session)),
    ("project", Kind::Ref("project_ref", Dict::Folder)),
    ("provider", Kind::Ref("provider_ref", Dict::Label)),
    ("provider_name", Kind::Ref("provider_name_ref", Dict::Label)),
    ("model", Kind::Ref("model_ref", Dict::Model)),
    ("input_tokens", Kind::Zero),
    ("output_tokens", Kind::Zero),
    ("reasoning_tokens", Kind::Plain),
    ("cache_read_tokens", Kind::Zero),
    ("cache_write_tokens", Kind::Zero),
    ("cache_write_1h_tokens", Kind::Plain),
    ("duration_ms", Kind::Plain),
    ("ttft_ms", Kind::Plain),
    ("is_subagent", Kind::Zero),
    ("cost_usd", Kind::Plain),
    ("estimated", Kind::Zero),
    ("purpose", Kind::Ref("purpose_ref", Dict::Label)),
    ("outcome", Kind::Ref("outcome_ref", Dict::Label)),
    ("workspace", Kind::Ref("workspace_ref", Dict::Folder)),
    ("subagent_id", Kind::Ref("subagent_ref", Dict::Session)),
    ("mode", Kind::Ref("mode_ref", Dict::Label)),
];

/// The dictionaries, `event` and its indexes.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS dict_source (id INTEGER PRIMARY KEY, text TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS dict_model (id INTEGER PRIMARY KEY, text TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS dict_folder (id INTEGER PRIMARY KEY, text TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS dict_session (id INTEGER PRIMARY KEY, text TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS dict_label (id INTEGER PRIMARY KEY, text TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS event (
    id INTEGER PRIMARY KEY,
    source_ref INTEGER NOT NULL,
    source_event_id TEXT NOT NULL,
    ts INTEGER NOT NULL,
    session_ref INTEGER NOT NULL DEFAULT 0,
    project_ref INTEGER NOT NULL DEFAULT 0,
    provider_ref INTEGER NOT NULL DEFAULT 0,
    provider_name_ref INTEGER NOT NULL DEFAULT 0,
    model_ref INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_1h_tokens INTEGER,
    duration_ms INTEGER,
    ttft_ms INTEGER,
    is_subagent INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL,
    estimated INTEGER NOT NULL DEFAULT 0,
    purpose_ref INTEGER NOT NULL DEFAULT 0,
    outcome_ref INTEGER NOT NULL DEFAULT 0,
    workspace_ref INTEGER NOT NULL DEFAULT 0,
    subagent_ref INTEGER NOT NULL DEFAULT 0,
    mode_ref INTEGER NOT NULL DEFAULT 0,
    UNIQUE(source_ref, source_event_id)
);
";

/// `event`'s secondary indexes. Built after a migration's bulk copy, which is
/// faster than keeping them current row by row.
pub(crate) const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS idx_event_ts ON event(ts);
CREATE INDEX IF NOT EXISTS idx_event_source_ts ON event(source_ref, ts);
CREATE INDEX IF NOT EXISTS idx_event_session ON event(source_ref, session_ref, ts DESC);
CREATE INDEX IF NOT EXISTS idx_event_model ON event(model_ref, ts);
CREATE INDEX IF NOT EXISTS idx_event_project ON event(project_ref, ts);
";

/// The v2 tables, without their secondary indexes or the view.
pub(crate) fn create_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

/// The view and its triggers, on tables that already exist.
pub(crate) fn create_view(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(&view_sql())?;
    conn.execute_batch(&view_triggers())
}

/// A whole v2 layout on a database that has no events yet.
pub(crate) fn create(conn: &Connection) -> rusqlite::Result<()> {
    create_tables(conn)?;
    conn.execute_batch(INDEXES)?;
    create_view(conn)?;
    conn.pragma_update(None, "user_version", STORAGE_VERSION)
}

/// What the database holds events in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// No events table yet: a new database.
    Missing,
    /// TokenTrail 1's `usage_event` table (also TT2's before storage v2).
    Legacy,
    /// Storage v2: `event` behind the `usage_event` view.
    V2,
}

pub(crate) fn layout(conn: &Connection) -> rusqlite::Result<Layout> {
    let kind: Option<String> = conn
        .query_row("SELECT type FROM sqlite_master WHERE name = 'usage_event'", [], |r| r.get(0))
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })?;
    Ok(match kind.as_deref() {
        None => Layout::Missing,
        Some("table") => Layout::Legacy,
        Some(_) => Layout::V2,
    })
}

/// `event`'s column for `usage_event`'s column `name`, and the SQL value that
/// stores `row`'s `name` there, where `row` is any table alias or trigger row
/// with TokenTrail 1's column names. A missing source fails `event`'s NOT NULL
/// rather than storing 0; other missing strings are 0.
fn stored(row: &str, name: &'static str, kind: Kind) -> (&'static str, String) {
    match kind {
        Kind::Ref(col, Dict::Source) => (col, format!("(SELECT id FROM dict_source WHERE text = {row}.{name})")),
        Kind::Ref(col, dict) => (
            col,
            format!("COALESCE((SELECT id FROM {} WHERE text = {row}.{name}), 0)", dict.table()),
        ),
        Kind::Zero => (name, format!("COALESCE({row}.{name}, 0)")),
        Kind::Plain => (name, format!("{row}.{name}")),
    }
}

/// `event`'s columns for `COLUMNS`, and the values that store `row` in them.
pub(crate) fn stored_row(row: &str) -> (String, String) {
    let (cols, values): (Vec<&str>, Vec<String>) =
        COLUMNS.iter().map(|&(name, kind)| stored(row, name, kind)).unzip();
    (cols.join(", "), values.join(", "))
}

/// Statements that add `row`'s strings to their dictionaries, one per column.
pub(crate) fn intern_row(row: &str) -> String {
    COLUMNS
        .iter()
        .filter_map(|&(name, kind)| match kind {
            Kind::Ref(_, dict) => Some(format!(
                "INSERT OR IGNORE INTO {}(text) SELECT {row}.{name} WHERE {row}.{name} IS NOT NULL;",
                dict.table()
            )),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Statements that add every string of table `table` to the dictionaries, in
/// one pass per column (a migration's or merge's bulk interning).
pub(crate) fn intern_table(table: &str) -> String {
    COLUMNS
        .iter()
        .filter_map(|&(name, kind)| match kind {
            Kind::Ref(_, dict) => Some(format!(
                "INSERT OR IGNORE INTO main.{}(text) SELECT DISTINCT {name} FROM {table} WHERE {name} IS NOT NULL ORDER BY 1;",
                dict.table()
            )),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `usage_event`'s column list with `id` first: what two event tables are
/// compared on.
pub(crate) fn view_columns() -> String {
    std::iter::once("id").chain(COLUMNS.iter().map(|(n, _)| *n)).collect::<Vec<_>>().join(", ")
}

fn view_sql() -> String {
    let mut cols = vec!["e.id AS id".to_string()];
    let mut joins = String::new();
    for &(name, kind) in &COLUMNS {
        match kind {
            Kind::Ref(col, dict) => {
                cols.push(format!("j_{name}.text AS {name}"));
                joins.push_str(&format!("\n    LEFT JOIN {} j_{name} ON j_{name}.id = e.{col}", dict.table()));
            }
            _ => cols.push(format!("e.{name} AS {name}")),
        }
    }
    for &(_, kind) in &COLUMNS {
        if let Kind::Ref(col, _) = kind {
            cols.push(format!("e.{col} AS {col}"));
        }
    }
    format!("CREATE VIEW usage_event AS SELECT\n    {}\nFROM event e{joins};", cols.join(",\n    "))
}

/// Writes through the view land in `event`. The outer statement's conflict
/// policy (`INSERT OR IGNORE`, …) carries into the trigger body. The `*_ref`
/// columns are read-only here: they follow the strings.
fn view_triggers() -> String {
    let (cols, values) = stored_row("new");
    let intern = intern_row("new");
    format!(
        "CREATE TRIGGER usage_event_insert INSTEAD OF INSERT ON usage_event BEGIN
         {intern}
         INSERT INTO event (id, {cols}) VALUES (new.id, {values});
         END;
         CREATE TRIGGER usage_event_update INSTEAD OF UPDATE ON usage_event BEGIN
         {intern}
         UPDATE event SET ({cols}) = ({values}) WHERE id = old.id;
         END;
         CREATE TRIGGER usage_event_delete INSTEAD OF DELETE ON usage_event BEGIN
         DELETE FROM event WHERE id = old.id;
         END;"
    )
}

/// Dictionary ids for one write batch. Strings new to a dictionary are added
/// on the caller's connection, inside its transaction, so a rolled-back batch
/// takes its new strings with it. Keep one per transaction: an id cached past
/// a rollback could name a row that no longer exists.
#[derive(Default)]
pub(crate) struct Interner {
    ids: [HashMap<String, i64>; Dict::COUNT],
}

impl Interner {
    /// The id of `text` in `dict`, adding it if new; 0 for `None`.
    pub(crate) fn id(&mut self, conn: &Connection, dict: Dict, text: Option<&str>) -> rusqlite::Result<i64> {
        let Some(text) = text else { return Ok(0) };
        let known = &mut self.ids[dict.index()];
        if let Some(&id) = known.get(text) {
            return Ok(id);
        }
        conn.prepare_cached(dict.insert_sql())?.execute([text])?;
        let id: i64 = conn.prepare_cached(dict.select_sql())?.query_row([text], |r| r.get(0))?;
        known.insert(text.to_owned(), id);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v2() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        create(&conn).unwrap();
        conn
    }

    #[test]
    fn event_stores_every_view_column_in_order() {
        let conn = v2();
        let stored: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('event') ORDER BY cid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let expected: Vec<String> = std::iter::once("id".to_string())
            .chain(COLUMNS.iter().map(|&(name, kind)| match kind {
                Kind::Ref(col, _) => col.to_string(),
                _ => name.to_string(),
            }))
            .collect();
        assert_eq!(stored, expected);
    }

    #[test]
    fn the_view_reads_back_what_was_written_through_it() {
        let conn = v2();
        conn.execute(
            "INSERT INTO usage_event (source, source_event_id, ts, session_id, project, model, input_tokens, workspace, mode)
             VALUES ('codex', 'a', 5, 's', '/p', 'gpt-5', 10, '/p', '')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO usage_event (source, source_event_id, ts) VALUES ('codex', 'b', 6)", [])
            .unwrap();
        let row: (String, Option<String>, Option<String>, i64, Option<String>, i64, i64) = conn
            .query_row(
                "SELECT source, project, workspace, input_tokens, mode, project_ref, workspace_ref
                 FROM usage_event WHERE source_event_id = 'a'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .unwrap();
        assert_eq!(row.0, "codex");
        assert_eq!(row.1.as_deref(), Some("/p"));
        assert_eq!(row.2.as_deref(), Some("/p"));
        assert_eq!(row.3, 10);
        assert_eq!(row.4.as_deref(), Some(""), "an empty string is a string, not none");
        assert_eq!(row.5, row.6, "one folder, one id");
        let blank: (Option<String>, Option<String>, i64, i64) = conn
            .query_row(
                "SELECT session_id, model, model_ref, output_tokens FROM usage_event WHERE source_event_id = 'b'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(blank, (None, None, 0, 0));

        conn.execute("UPDATE usage_event SET model = 'gpt-5-mini', project = NULL WHERE source_event_id = 'a'", [])
            .unwrap();
        let moved: (Option<String>, i64) = conn
            .query_row("SELECT model, project_ref FROM usage_event WHERE source_event_id = 'a'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(moved, (Some("gpt-5-mini".into()), 0));
        conn.execute("DELETE FROM usage_event WHERE source_event_id = 'a'", []).unwrap();
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM event", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 1);
        // The source is required, as it always was.
        assert!(conn.execute("INSERT INTO usage_event (source_event_id, ts) VALUES ('c', 1)", []).is_err());
    }

    #[test]
    fn an_interner_gives_one_string_one_id() {
        let conn = v2();
        let mut ids = Interner::default();
        let a = ids.id(&conn, Dict::Model, Some("gpt-5")).unwrap();
        assert_eq!(ids.id(&conn, Dict::Model, Some("gpt-5")).unwrap(), a);
        assert_eq!(Interner::default().id(&conn, Dict::Model, Some("gpt-5")).unwrap(), a, "across batches too");
        assert_eq!(ids.id(&conn, Dict::Model, None).unwrap(), 0);
        assert_ne!(ids.id(&conn, Dict::Model, Some("")).unwrap(), 0);
        // Dictionaries are separate: the same text is a different row in each.
        ids.id(&conn, Dict::Label, Some("gpt-5")).unwrap();
        let models: i64 = conn.query_row("SELECT COUNT(*) FROM dict_model", [], |r| r.get(0)).unwrap();
        assert_eq!(models, 2);
    }
}
