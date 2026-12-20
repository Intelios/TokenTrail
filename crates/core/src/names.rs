//! The names models are shown under, and every change the user can make to
//! them. A raw name (what a harness recorded) is shown as itself unless it was
//! renamed, merged into another, or split by date; events are never rewritten.
//!
//! The rules here are pure, and they are the only copy: `Store::change_names`
//! runs a change through them and writes what moved, and the Settings page
//! runs the same change over the snapshot on screen, so what the click shows
//! is what the next snapshot will say.

use std::collections::{BTreeMap, BTreeSet};

use crate::pricing::normalize_model;
use crate::store::ALIAS_OPEN_END;

/// From `from` on (epoch ms, until the next stretch) a raw name is shown as
/// `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    pub from: i64,
    pub until: i64,
    pub name: String,
}

/// A model TokenTrail thinks is another's twin (`into`), or not a model the
/// user means to track at all (`None`: hide it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub name: String,
    pub into: Option<String>,
}

/// What the user can do to model names. Models are named as they are shown;
/// `raw` is a recorded name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameChange {
    /// Show every one of `names` as `into` (one name: a rename).
    Merge { names: Vec<String>, into: String },
    /// Take a raw name back out: it is shown as itself again, for good.
    Separate { raw: String },
    Hide { name: String },
    Unhide { name: String },
    /// From `at` on, show `raw` as `name` (until the next date already set).
    Split { raw: String, at: i64, name: String },
    /// Move the date `at` to `to`.
    MoveSplit { raw: String, at: i64, to: i64 },
    /// Take the date `at` out: the name before it carries on.
    Unsplit { raw: String, at: i64 },
    /// Accept suggestions, or turn them down for good.
    Answer { items: Vec<Suggestion>, yes: bool },
}

/// Every naming decision there is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelNames {
    /// Raw names shown as something else, at least for a while: where each
    /// stretch starts (the first at 0) and what it shows. A raw name with no
    /// entry is always shown as itself.
    shown: BTreeMap<String, Vec<(i64, String)>>,
    /// Hidden names, by what they are (or were) shown as.
    pub hidden: BTreeSet<String>,
    /// Suggestions turned down: (name, into; empty for "hide it").
    pub refused: BTreeSet<(String, String)>,
}

impl ModelNames {
    /// From `model_alias` rows `(alias, canonical, from, until)`: the time no
    /// row covers is shown under the raw name.
    pub fn new(rows: impl IntoIterator<Item = (String, String, i64, i64)>) -> Self {
        let mut by_raw: BTreeMap<String, Vec<(i64, i64, String)>> = BTreeMap::new();
        for (raw, name, from, until) in rows {
            by_raw.entry(raw).or_default().push((from, until, name));
        }
        let mut names = ModelNames::default();
        for (raw, mut rows) in by_raw {
            rows.sort();
            let mut out = Vec::new();
            let mut end = 0;
            for (from, until, name) in rows {
                if from > end {
                    out.push((end, raw.clone()));
                }
                out.push((from, name));
                end = until;
            }
            if end < ALIAS_OPEN_END {
                out.push((end, raw.clone()));
            }
            names.set(&raw, out);
        }
        names
    }

    /// The raw names that are shown as something else, with their stretches.
    pub fn renamed(&self) -> impl Iterator<Item = (&str, Vec<Stretch>)> {
        self.shown.keys().map(|raw| (raw.as_str(), self.stretches(raw)))
    }

    /// What `raw` is shown as, over all of time, oldest first.
    pub fn stretches(&self, raw: &str) -> Vec<Stretch> {
        match self.shown.get(raw) {
            None => vec![Stretch { from: 0, until: ALIAS_OPEN_END, name: raw.to_string() }],
            Some(s) => (0..s.len())
                .map(|i| Stretch {
                    from: s[i].0,
                    until: s.get(i + 1).map_or(ALIAS_OPEN_END, |n| n.0),
                    name: s[i].1.clone(),
                })
                .collect(),
        }
    }

    /// What `raw` is shown as at `ts`.
    pub fn shown_as<'a>(&'a self, raw: &'a str, ts: i64) -> &'a str {
        match self.shown.get(raw) {
            None => raw,
            Some(s) => s.iter().rev().find(|(from, _)| *from <= ts).map_or(raw, |(_, name)| name),
        }
    }

    /// The one writer of a raw name's stretches: in order, with neighbours
    /// that show the same name joined, and no entry when it only ever shows
    /// itself.
    fn set(&mut self, raw: &str, mut stretches: Vec<(i64, String)>) {
        stretches.sort_by_key(|s| s.0);
        stretches.dedup_by(|b, a| a.1 == b.1);
        if matches!(stretches.as_slice(), [(_, only)] if only == raw) || stretches.is_empty() {
            self.shown.remove(raw);
        } else {
            stretches[0].0 = 0;
            self.shown.insert(raw.to_string(), stretches);
        }
    }

    /// Make one change. An impossible one is refused whole.
    pub fn apply(&mut self, change: &NameChange) -> Result<(), String> {
        match change {
            NameChange::Merge { names, into } => self.merge(names, into),
            NameChange::Separate { raw } => {
                for s in self.stretches(raw) {
                    if s.name != *raw {
                        // Or the same suggestion would be back at once.
                        self.refused.insert((raw.clone(), s.name));
                    }
                }
                self.shown.remove(raw);
                Ok(())
            }
            NameChange::Hide { name } => {
                self.hidden.insert(name.clone());
                Ok(())
            }
            NameChange::Unhide { name } => {
                self.hidden.remove(name);
                Ok(())
            }
            NameChange::Split { raw, at, name } => {
                let name = filled(name)?;
                if *at < 0 {
                    return Err("a date before 1970 can't be split at".into());
                }
                let mut s = self.starts(raw);
                match s.iter_mut().find(|s| s.0 == *at) {
                    Some(there) => there.1 = name,
                    None => s.push((*at, name)),
                }
                self.set(raw, s);
                Ok(())
            }
            NameChange::MoveSplit { raw, at, to } => {
                let mut s = self.starts(raw);
                let i = cut(&s, *at)?;
                let end = s.get(i + 1).map_or(ALIAS_OPEN_END, |n| n.0);
                if *to <= s[i - 1].0 || *to >= end {
                    return Err("a date can't move past the one beside it".into());
                }
                s[i].0 = *to;
                self.set(raw, s);
                Ok(())
            }
            NameChange::Unsplit { raw, at } => {
                let mut s = self.starts(raw);
                let i = cut(&s, *at)?;
                s.remove(i);
                self.set(raw, s);
                Ok(())
            }
            NameChange::Answer { items, yes } => {
                for item in items {
                    match (&item.into, yes) {
                        (Some(into), true) => self.merge(std::slice::from_ref(&item.name), into)?,
                        (None, true) => {
                            self.hidden.insert(item.name.clone());
                        }
                        (into, false) => {
                            self.refused.insert((item.name.clone(), into.clone().unwrap_or_default()));
                        }
                    }
                }
                Ok(())
            }
        }
    }

    fn starts(&self, raw: &str) -> Vec<(i64, String)> {
        self.shown.get(raw).cloned().unwrap_or_else(|| vec![(0, raw.to_string())])
    }

    /// Every stretch shown as one of `names` is shown as `into`. A dated raw
    /// name moves only where it shows as one of them. Neither side stays
    /// hidden: a merge into a hidden name would take the lot off every page.
    fn merge(&mut self, names: &[String], into: &str) -> Result<(), String> {
        let into = filled(into)?;
        if names.iter().all(|n| *n == into) {
            return Err("a merge needs another name".into());
        }
        let raws: Vec<String> =
            self.shown.keys().chain(names.iter().filter(|n| !self.shown.contains_key(*n))).cloned().collect();
        for raw in raws {
            let mut s = self.starts(&raw);
            if s.iter().any(|(_, shown)| names.contains(shown)) {
                for (_, shown) in s.iter_mut().filter(|(_, shown)| names.contains(shown)) {
                    shown.clone_from(&into);
                }
                self.set(&raw, s);
            }
        }
        for name in names.iter().chain([&into]) {
            self.hidden.remove(name);
        }
        Ok(())
    }
}

fn filled(name: &str) -> Result<String, String> {
    match name.trim() {
        "" => Err("a model needs a name".into()),
        name => Ok(name.to_string()),
    }
}

/// The stretch a date starts (never the first, which has nothing before it).
fn cut(stretches: &[(i64, String)], at: i64) -> Result<usize, String> {
    match stretches.iter().position(|s| s.0 == at) {
        Some(i) if i > 0 => Ok(i),
        _ => Err(format!("nothing is split at {at}")),
    }
}

/// Endings that name how a model was served or how hard it thought, not which
/// model it is.
const VARIANTS: [&str; 16] = [
    "cloud", "free", "minimal", "low", "medium", "high", "xhigh", "max", "thinking", "tiered", "latest", "default",
    "trial", "preview", "contributor", "exp",
];

/// What two names of one model have in common: no provider, no ending that
/// only says how it was served, and one spelling of the separators
/// (`zai-org/GLM-5.3:cloud` and `glm-5-3` agree).
pub fn twin_key(name: &str) -> String {
    let mut key = normalize_model(name).replace(['.', '_', ':'], "-");
    while let Some((rest, last)) = key.rsplit_once('-') {
        if rest.is_empty() || !VARIANTS.contains(&last) {
            break;
        }
        key.truncate(rest.len());
    }
    key
}

/// Words a real model's name never has: a harness's own housekeeping calls and
/// test fixtures report them.
const NOT_MODELS: [&str; 8] = ["auto", "mock", "fixture", "dummy", "fake", "stub", "test", "model"];

/// Whether a name reads like a harness's own label rather than a model.
pub fn looks_made_up(name: &str) -> bool {
    normalize_model(name).split(['-', '_', '.', ':', ' ']).any(|word| NOT_MODELS.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge(names: &[&str], into: &str) -> NameChange {
        NameChange::Merge { names: names.iter().map(|n| n.to_string()).collect(), into: into.into() }
    }

    fn all(names: &ModelNames, raw: &str) -> Vec<(i64, String)> {
        names.stretches(raw).into_iter().map(|s| (s.from, s.name)).collect()
    }

    #[test]
    fn a_merge_moves_what_shows_under_the_names_and_nothing_else() {
        let mut n = ModelNames::default();
        n.apply(&merge(&["glm-5.3", "glm-5.3:cloud"], "GLM-5.3")).unwrap();
        assert_eq!(n.shown_as("glm-5.3:cloud", 5), "GLM-5.3");
        // Merging the result on takes everything under it along.
        n.apply(&merge(&["GLM-5.3", "zai-glm"], "glm-5.3")).unwrap();
        assert_eq!(all(&n, "glm-5.3"), [(0, "glm-5.3".to_string())]);
        assert_eq!(n.shown_as("glm-5.3:cloud", 5), "glm-5.3");
        assert_eq!(n.shown_as("zai-glm", 5), "glm-5.3");
        assert!(n.apply(&merge(&["a"], "a")).is_err() && n.apply(&merge(&["a"], "  ")).is_err());
    }

    #[test]
    fn a_raw_name_shown_as_another_stays_there_when_its_namesake_moves() {
        // 'old' is shown as 'new', and something else is shown as 'old'.
        let mut n = ModelNames::new([("old".into(), "new".into(), 0, ALIAS_OPEN_END), ("x".into(), "old".into(), 0, ALIAS_OPEN_END)]);
        n.apply(&merge(&["old"], "other")).unwrap();
        assert_eq!((n.shown_as("old", 1), n.shown_as("x", 1)), ("new", "other"));
    }

    #[test]
    fn dates_split_move_and_go() {
        let mut n = ModelNames::default();
        let split = |at: i64, name: &str| NameChange::Split { raw: "flash".into(), at, name: name.into() };
        n.apply(&split(100, "v2")).unwrap();
        n.apply(&split(200, "v3")).unwrap();
        assert_eq!(all(&n, "flash"), [(0, "flash".into()), (100, "v2".into()), (200, "v3".into())]);
        assert_eq!((n.shown_as("flash", 99), n.shown_as("flash", 100), n.shown_as("flash", 500)), ("flash", "v2", "v3"));
        let go = |at, to| NameChange::MoveSplit { raw: "flash".into(), at, to };
        n.apply(&go(100, 150)).unwrap();
        assert!(n.apply(&go(150, 200)).is_err() && n.apply(&go(150, 0)).is_err() && n.apply(&go(0, 5)).is_err());
        // A renamed model takes its dated stretch along.
        n.apply(&merge(&["v2"], "V2")).unwrap();
        assert_eq!(all(&n, "flash"), [(0, "flash".into()), (150, "V2".into()), (200, "v3".into())]);
        n.apply(&NameChange::Unsplit { raw: "flash".into(), at: 150 }).unwrap();
        n.apply(&NameChange::Unsplit { raw: "flash".into(), at: 200 }).unwrap();
        assert_eq!(all(&n, "flash"), [(0, "flash".to_string())]);
    }

    #[test]
    fn rows_with_gaps_read_as_the_raw_name() {
        let n = ModelNames::new([("f".into(), "v2".into(), 10, 20), ("f".into(), "v4".into(), 30, ALIAS_OPEN_END)]);
        assert_eq!(all(&n, "f"), [(0, "f".into()), (10, "v2".into()), (20, "f".into()), (30, "v4".into())]);
    }

    #[test]
    fn answers_and_separations_are_remembered() {
        let mut n = ModelNames::default();
        let twin = Suggestion { name: "hy4-preview".into(), into: Some("hy4".into()) };
        let label = Suggestion { name: "auto-title".into(), into: None };
        n.apply(&NameChange::Answer { items: vec![twin.clone()], yes: false }).unwrap();
        n.apply(&NameChange::Answer { items: vec![label], yes: true }).unwrap();
        assert!(n.refused.contains(&("hy4-preview".into(), "hy4".into())) && n.hidden.contains("auto-title"));
        n.apply(&NameChange::Answer { items: vec![twin], yes: true }).unwrap();
        n.refused.clear();
        n.apply(&NameChange::Separate { raw: "hy4-preview".into() }).unwrap();
        assert!(n.refused.contains(&("hy4-preview".into(), "hy4".into())));
        assert_eq!(n.shown_as("hy4-preview", 0), "hy4-preview");
        // Merging into a hidden name brings it back.
        n.apply(&merge(&["hy4"], "auto-title")).unwrap();
        assert!(n.hidden.is_empty());
    }

    #[test]
    fn twins_share_a_key() {
        for (a, b) in [
            ("zai-org/GLM-5.3", "glm-5.3:cloud"),
            ("claude-opus-5-5", "devin/claude-opus-5.5-high"),
            ("gemini-4-hydrogen", "gemini-4-hydrogen-tiered-high"),
            ("deepseek-v4.1-flash:1017-cloud", "deepseek-v4-1-flash-1017"),
        ] {
            assert_eq!(twin_key(a), twin_key(b), "{a} / {b}");
        }
        assert_ne!(twin_key("swe-2"), twin_key("swe-2-1"));
        assert_ne!(twin_key("gpt-6.1-sol"), twin_key("gpt-6.2-sol"));
        assert_eq!(twin_key("max"), "max");
        assert!(looks_made_up("codex-auto-review") && looks_made_up("wackcode-fixture-model"));
        assert!(!looks_made_up("claude-opus-5-5") && !looks_made_up("automata-7b"));
    }
}
