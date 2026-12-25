//! One query per screen. Each returns a self-contained, comparable snapshot
//! (`PartialEq`), so the UI can swap it in only when something really changed.

pub mod activity;
pub mod character_card;
pub mod compare;
pub mod families;
pub mod family;
pub mod family_card;
pub mod model_card;
pub mod model_names;
pub mod models;
pub mod overview;
pub mod project_card;
pub mod project_folders;
pub mod projects;
pub mod sources;
pub mod trends;
pub mod wackchatter;
pub mod wackcode;

/// Direct `event` read with its raw model and hidden-model check. Queries that
/// scan a source's events use this instead of the ten-join `usage_event` view.
pub(crate) const EVENT_ROW: &str = "event u LEFT JOIN dict_model jm ON jm.id = u.model_ref";
pub(crate) const EVENT_MODEL_ALIAS: &str =
    "LEFT JOIN model_alias a ON a.alias = jm.text AND u.ts >= a.from_ts AND u.ts < a.until_ts";
pub(crate) const EVENT_NOT_HIDDEN: &str = "(COALESCE(jm.text,'unknown') NOT IN (SELECT name FROM hidden_model)
    AND (jm.text NOT IN (
            SELECT x.alias FROM model_alias x JOIN hidden_model h ON h.name = x.canonical
        )
        OR NOT EXISTS (
            SELECT 1 FROM model_alias x JOIN hidden_model h ON h.name = x.canonical
            WHERE x.alias = jm.text AND u.ts >= x.from_ts AND u.ts < x.until_ts
        )))";

use std::collections::HashMap;

use crate::aggregate::{self, DbResult};
use crate::pages::overview::Range;
use crate::rollup::{format_day, parse_day};
use crate::store::Store;

/// `YYYY-MM-DD` of an epoch-ms instant, in UTC (days are UTC everywhere).
pub(crate) fn utc_date(ms: i64) -> String {
    format_day(ms.div_euclid(86_400_000) as i32)
}

/// The UTC day after `date` (`YYYY-MM-DD`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn next_date(date: &str) -> String {
    parse_day(date).map_or_else(|| "9999-12-31".into(), |d| format_day(d + 1))
}

/// Whole days from `from` to `to` (`YYYY-MM-DD`), negative when `to` is earlier.
pub(crate) fn days_between(from: &str, to: &str) -> Option<i64> {
    Some((parse_day(to)? - parse_day(from)?) as i64)
}

/// Idle runs shorter than this stay as empty days: a long weekend reads as
/// rhythm, a fortnight off as a hole worth folding (TT1's `MIN_QUIET_RUN`).
pub const MIN_QUIET_RUN: usize = 3;

/// One column of a daily chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// The day at this index (it may be idle: a gap shorter than
    /// [`MIN_QUIET_RUN`]).
    Day(usize),
    /// `days` idle days from index `first`, folded into one column.
    Quiet { first: usize, days: usize },
}

/// Lays a gap-free run of days out as chart columns, as TT1's charts did:
/// from the first active day to the last (dormancy before and after falls
/// outside), with every idle run of [`MIN_QUIET_RUN`] days or more folded
/// into one quiet column. Empty when no day is active.
pub fn fold_quiet(active: &[bool]) -> Vec<Column> {
    let (Some(first), Some(last)) = (
        active.iter().position(|&a| a),
        active.iter().rposition(|&a| a),
    ) else {
        return Vec::new();
    };
    fold_quiet_between(active, first, last)
}

/// `fold_quiet` over an explicit span, so a caller can keep a marker that
/// sits beyond the first or last active day (a release date before the
/// user's first use, say) inside the chart.
pub(crate) fn fold_quiet_between(active: &[bool], first: usize, last: usize) -> Vec<Column> {
    if first > last || last >= active.len() {
        return Vec::new();
    }
    let mut cols = Vec::new();
    let mut i = first;
    while i <= last {
        if active[i] {
            cols.push(Column::Day(i));
            i += 1;
            continue;
        }
        let run = active[i..=last].iter().take_while(|&&a| !a).count();
        if run >= MIN_QUIET_RUN {
            cols.push(Column::Quiet { first: i, days: run });
        } else {
            cols.extend((i..i + run).map(Column::Day));
        }
        i += run;
    }
    cols
}

/// One day of a card's chart.
#[derive(Debug, Clone, PartialEq)]
pub struct CardDay {
    /// `YYYY-MM-DD`, UTC.
    pub date: String,
    pub tokens: i64,
    /// Model calls; on a character's card, their replies.
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

/// A card's gap-free run of days up to today: the range's days, or for all
/// time from the first active one. `known` is what the days recorded (tokens,
/// calls, cost by date); the rest are zero.
pub(crate) fn card_days(range: Range, known: &HashMap<String, (i64, i64, Option<f64>)>) -> Vec<CardDay> {
    day_run(range, known.keys().min().map(String::as_str))
        .into_iter()
        .map(|date| {
            let x = known.get(&date);
            CardDay { tokens: x.map_or(0, |x| x.0), calls: x.map_or(0, |x| x.1), cost_usd: x.and_then(|x| x.2), date }
        })
        .collect()
}

/// A page's run of UTC dates up to today: the range's days, or for all time
/// from `first` (the first active day; today when there is none).
pub(crate) fn day_run(range: Range, first: Option<&str>) -> Vec<String> {
    let today_day = aggregate::now_ms().div_euclid(86_400_000) as i32;
    let first_day = match range {
        Range::All => first.and_then(parse_day).unwrap_or(today_day),
        _ => aggregate::cutoff(range.days()).div_euclid(86_400_000) as i32,
    };
    if first_day >= today_day {
        return vec![format_day(first_day)];
    }
    let len = (today_day - first_day + 1) as usize;
    let mut days = Vec::with_capacity(len);
    for d in first_day..=today_day {
        days.push(format_day(d));
    }
    days
}

/// The busiest day's index (the earliest of a tie).
pub fn peak_day(days: &[CardDay]) -> Option<usize> {
    days.iter()
        .enumerate()
        .filter(|(_, x)| x.tokens > 0)
        .max_by_key(|(i, x)| (x.tokens, std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
}

/// A card chart's columns: `days` from the first active one to the last,
/// idle runs of three days or more folded (`fold_quiet`).
pub fn card_columns(days: &[CardDay]) -> Vec<Column> {
    fold_quiet(&days.iter().map(|d| d.tokens > 0 || d.calls > 0).collect::<Vec<_>>())
}

/// What colours a project, the same on every page: a colour the user pinned,
/// or else its auto slot, its rank by tokens in the range among the projects
/// with no pin ('unknown' never takes one). The view turns slots into colours
/// (the first few named ones, skipping any too close to a pin; the rest share
/// one dim band), which is why the range's pins travel with it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProjectPaint {
    pub pin: Option<String>,
    pub slot: Option<usize>,
}

/// Every project's paint for a range, and the pinned colours among them
/// (lowercase, sorted, each once): only a pin that shows in the range keeps
/// an auto colour from being used (TT1's clash rule, `theme::project_colors`),
/// so a project dormant for months never takes a colour from the busy ones.
/// `ranked` is the range's projects, most tokens first.
pub(crate) fn project_palette(store: &Store, ranked: &[String]) -> DbResult<(HashMap<String, ProjectPaint>, Vec<String>)> {
    let pinned: HashMap<String, String> = store.get_project_colors()?.into_iter().map(|c| (c.project, c.color)).collect();
    let mut pins: Vec<String> = ranked.iter().filter_map(|p| pinned.get(p)).map(|c| c.to_lowercase()).collect();
    pins.sort();
    pins.dedup();
    let mut paints = HashMap::new();
    let mut slot = 0;
    for project in ranked {
        let pin = pinned.get(project).cloned();
        let auto = (pin.is_none() && project != "unknown").then(|| {
            slot += 1;
            slot - 1
        });
        paints.insert(project.clone(), ProjectPaint { pin, slot: auto });
    }
    Ok((paints, pins))
}

/// The palette for a range when a page has no ranking of its own.
pub(crate) fn range_palette(store: &Store, range: Range) -> DbResult<(HashMap<String, ProjectPaint>, Vec<String>)> {
    let ranked: Vec<String> = aggregate::project_tokens(store, range.days())?.into_iter().map(|(p, _)| p).collect();
    project_palette(store, &ranked)
}

/// Projects as they are named on screen: the folder's last part, or
/// `parent/name` where two share a last part (TT1's
/// `disambiguateProjectNames`). 'unknown' stays 'unknown'.
pub fn project_names(paths: &[String]) -> Vec<String> {
    let base = |p: &str| -> String {
        p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or(p).to_string()
    };
    let mut counts: HashMap<String, usize> = HashMap::new();
    for p in paths {
        *counts.entry(base(p)).or_default() += 1;
    }
    paths
        .iter()
        .map(|p| {
            let b = base(p);
            if counts[&b] > 1 {
                let parts: Vec<&str> = p.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
                if parts.len() >= 2 {
                    return format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]);
                }
            }
            b
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_are_named_by_folder_and_twins_by_parent() {
        let paths = ["/a/web/app", "/b/api/app", "/c/TokenTrail/", "unknown"].map(String::from);
        assert_eq!(project_names(&paths), ["web/app", "api/app", "TokenTrail", "unknown"]);
    }

    #[test]
    fn quiet_runs_fold_and_short_gaps_stay() {
        let t = true;
        let f = false;
        // Dormant before and after; a two-day gap stays, a four-day one folds.
        let active = [f, f, t, f, f, t, f, f, f, f, t, t, f];
        assert_eq!(
            fold_quiet(&active),
            vec![
                Column::Day(2),
                Column::Day(3),
                Column::Day(4),
                Column::Day(5),
                Column::Quiet { first: 6, days: 4 },
                Column::Day(10),
                Column::Day(11),
            ]
        );
        // Exactly the threshold folds.
        assert_eq!(fold_quiet(&[t, f, f, f, t]), vec![Column::Day(0), Column::Quiet { first: 1, days: 3 }, Column::Day(4)]);
        assert_eq!(fold_quiet(&[f, f]), Vec::new());
        assert_eq!(fold_quiet(&[t]), vec![Column::Day(0)]);
    }
}
