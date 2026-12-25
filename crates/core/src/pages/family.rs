//! Shared family history, day series and leadership rules. The list and the
//! family card are built from the same reads, so a model's share, the leading
//! model and a handover cannot disagree between them.

use std::collections::{BTreeMap, HashMap};

use crate::aggregate::{self, DbResult, ModelMeasureDay, ModelSourceMeasure};
use crate::families;
use crate::pages::overview::Range;
use crate::pages::{day_run, utc_date};
use crate::rollup::{add_cost as add_rollup_cost, format_day, RollupCache};
use crate::store::Store;

/// One day's normalized measures; cost stays absent when nothing was priced.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DayMeasure {
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

impl DayMeasure {
    #[cfg_attr(not(test), allow(dead_code))]
    fn add(&mut self, tokens: i64, calls: i64, cost_usd: Option<f64>) {
        self.tokens += tokens;
        self.calls += calls;
        self.cost_usd = add_cost(self.cost_usd, cost_usd);
    }

    pub fn value(&self, m: Measure) -> f64 {
        match m {
            Measure::Tokens => self.tokens as f64,
            Measure::Cost => self.cost_usd.unwrap_or(0.0),
            Measure::Calls => self.calls as f64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Tokens,
    Cost,
    Calls,
}

pub(crate) fn add_cost(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// All-time visible model-days. Every family page slices what it needs from
/// this one read, including the history before a range that decides who led
/// when the range opens.
pub(crate) struct History {
    by_model: BTreeMap<String, BTreeMap<String, DayMeasure>>,
    pub earliest: Option<String>,
}

impl History {
    pub fn load(store: &Store) -> DbResult<Self> {
        let cache = RollupCache::get(store)?;
        let win = cache.window(store, Some(0))?;
        let mut by_mid: HashMap<u16, BTreeMap<i32, DayMeasure>> = HashMap::new();
        let mut min_day: Option<i32> = None;
        win.for_each_visible(|r| {
            let entry = by_mid.entry(r.model).or_default().entry(r.day).or_default();
            entry.tokens += r.tokens();
            entry.calls += r.n as i64;
            add_rollup_cost(&mut entry.cost_usd, r);
            min_day = Some(min_day.map_or(r.day, |m| m.min(r.day)));
        });
        let mut by_model: BTreeMap<String, BTreeMap<String, DayMeasure>> = BTreeMap::new();
        for (mid, days) in by_mid {
            let mut str_days = BTreeMap::new();
            for (day, m) in days {
                str_days.insert(format_day(day), m);
            }
            by_model.insert(cache.models[mid as usize].clone(), str_days);
        }
        Ok(Self { by_model, earliest: min_day.map(format_day) })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn from_rows(rows: Vec<ModelMeasureDay>) -> Self {
        let mut by_model: BTreeMap<String, BTreeMap<String, DayMeasure>> = BTreeMap::new();
        let mut earliest: Option<String> = None;
        for row in rows {
            let day = DayMeasure {
                tokens: row.tokens,
                calls: row.events,
                cost_usd: row.cost_usd,
            };
            let entry = by_model
                .entry(row.model)
                .or_default()
                .entry(row.date.clone())
                .or_default();
            entry.add(day.tokens, day.calls, day.cost_usd);
            earliest = Some(match earliest {
                Some(old) => old.min(row.date),
                None => row.date,
            });
        }
        Self { by_model, earliest }
    }

    pub fn models_in(&self, family: &str) -> Vec<String> {
        self.by_model
            .keys()
            .filter(|m| families::family_for(m) == family)
            .cloned()
            .collect()
    }

    pub fn day(&self, model: &str, date: &str) -> DayMeasure {
        self.by_model
            .get(model)
            .and_then(|d| d.get(date))
            .copied()
            .unwrap_or_default()
    }

    pub fn first_date(&self, family: &str) -> Option<String> {
        self.by_model
            .iter()
            .filter(|(m, _)| families::family_for(m) == family)
            .filter_map(|(_, days)| days.keys().next().cloned())
            .min()
    }

    /// Every model of a family with its first recorded day, oldest first.
    pub fn model_starts(&self, family: &str) -> Vec<FamilyModelStart> {
        let mut out: Vec<FamilyModelStart> = self
            .by_model
            .iter()
            .filter(|(m, _)| families::family_for(m) == family)
            .map(|(model, days)| FamilyModelStart {
                model: model.clone(),
                first_date: days.keys().next().cloned(),
            })
            .collect();
        out.sort_by(|a, b| {
            a.first_date
                .cmp(&b.first_date)
                .then_with(|| a.model.cmp(&b.model))
        });
        out
    }

    /// Named families by all-time tokens, then `Other` last. This is the rank
    /// unbranded families keep for colour, regardless of the range shown.
    pub fn colour_order(&self) -> Vec<String> {
        let mut totals: HashMap<String, i64> = HashMap::new();
        for (model, days) in &self.by_model {
            let family = families::family_for(model);
            *totals.entry(family.to_string()).or_default() +=
                days.values().map(|d| d.tokens).sum::<i64>();
        }
        let mut order: Vec<(String, i64)> = totals.into_iter().collect();
        order.sort_by(|a, b| {
            let a_other = a.0 == "Other";
            let b_other = b.0 == "Other";
            a_other
                .cmp(&b_other)
                .then(b.1.cmp(&a.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        order.into_iter().map(|(f, _)| f).collect()
    }
}

/// A day of one model, aligned with the page's day run for its strip.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyModelDay {
    pub date: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FamilyHarness {
    pub source: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

/// One model's line in a family.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyModel {
    pub model: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    pub active_days: i64,
    /// First and last call inside the chosen range.
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub harnesses: Vec<FamilyHarness>,
    /// Every day in the page's run, oldest first, idle days zero.
    pub days: Vec<FamilyModelDay>,
}

/// One model's part in a family's day, for the chart tooltip.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyDayModel {
    pub model: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
}

/// One day of a family's chart.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyDay {
    pub date: String,
    pub tokens: i64,
    pub calls: i64,
    pub cost_usd: Option<f64>,
    /// The models with usage on this day, biggest first.
    pub models: Vec<FamilyDayModel>,
}

impl FamilyDay {
    pub fn measure(&self, m: Measure) -> f64 {
        match m {
            Measure::Tokens => self.tokens as f64,
            Measure::Cost => self.cost_usd.unwrap_or(0.0),
            Measure::Calls => self.calls as f64,
        }
    }
}

/// A model that led a family after the holding rule was met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    pub date: String,
    pub model: String,
}

/// One model in a family and its first recorded day, for the manual
/// handover picker. Unlike `FamilyModel.first_ts`, this is all-time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyModelStart {
    pub model: String,
    pub first_date: Option<String>,
}

/// The source timestamps a family's stats row gives for one model.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ModelSpan {
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
}

/// One model's range stats handed to [`family_series`].
pub(crate) type ModelStat = (String, i64, i64, Option<f64>, i64, ModelSpan);

/// Builds a family's gap-free days and its model rows over one date run.
pub(crate) fn family_series(
    models: &[String],
    history: &History,
    dates: &[String],
    source_measures: &[ModelSourceMeasure],
    stats: &[ModelStat],
) -> (Vec<FamilyDay>, Vec<FamilyModel>) {
    let mut days: Vec<FamilyDay> = dates
        .iter()
        .map(|date| FamilyDay {
            date: date.clone(),
            tokens: 0,
            calls: 0,
            cost_usd: None,
            models: Vec::new(),
        })
        .collect();

    let mut sources_by_model: HashMap<&str, Vec<&ModelSourceMeasure>> = HashMap::new();
    for s in source_measures {
        sources_by_model.entry(s.model.as_str()).or_default().push(s);
    }

    let mut rows = Vec::with_capacity(models.len());
    for (model, tokens, calls, cost_usd, active_days, span) in stats {
        let m_days = history.by_model.get(model.as_str());
        let mut model_days = Vec::with_capacity(dates.len());
        for (i, date) in dates.iter().enumerate() {
            let d = m_days.and_then(|dm| dm.get(date.as_str())).copied().unwrap_or_default();
            if d.tokens > 0 || d.calls > 0 {
                days[i].tokens += d.tokens;
                days[i].calls += d.calls;
                days[i].cost_usd = add_cost(days[i].cost_usd, d.cost_usd);
                days[i].models.push(FamilyDayModel {
                    model: model.clone(),
                    tokens: d.tokens,
                    calls: d.calls,
                    cost_usd: d.cost_usd,
                });
            }
            model_days.push(FamilyModelDay {
                date: date.clone(),
                tokens: d.tokens,
                calls: d.calls,
                cost_usd: d.cost_usd,
            });
        }
        let mut harnesses: Vec<FamilyHarness> = sources_by_model
            .get(model.as_str())
            .map(|list| {
                list.iter()
                    .map(|s| FamilyHarness {
                        source: s.source.clone(),
                        tokens: s.tokens,
                        calls: s.events,
                        cost_usd: s.cost_usd,
                    })
                    .collect()
            })
            .unwrap_or_default();
        harnesses.sort_by(|a, b| {
            b.tokens
                .cmp(&a.tokens)
                .then_with(|| a.source.cmp(&b.source))
        });
        rows.push(FamilyModel {
            model: model.clone(),
            tokens: *tokens,
            calls: *calls,
            cost_usd: *cost_usd,
            active_days: *active_days,
            first_ts: span.first_ts,
            last_ts: span.last_ts,
            harnesses,
            days: model_days,
        });
    }
    for day in &mut days {
        day.models
            .sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));
    }
    (days, rows)
}

/// The first day inside a range, or `None` for all time.
pub(crate) fn range_start(range: Range) -> Option<String> {
    match range {
        Range::All => None,
        _ => Some(utc_date(aggregate::cutoff(range.days()))),
    }
}

pub(crate) fn page_dates(range: Range, earliest: Option<&str>) -> Vec<String> {
    day_run(range, earliest)
}

/// Keeps only the measures recorded since a range's first day.
pub(crate) fn in_range(date: &str, start: Option<&str>) -> bool {
    start.is_none_or(|s| date >= s)
}

/// The confirmed leaders of a family, computed over all-time daily tokens.
///
/// Each day's candidate has the most tokens over the trailing 14 calendar
/// days; the previous candidate keeps a tie. A candidate's run becomes a
/// confirmed lead only after holding for 10 consecutive days. The first
/// confirmed leader is not a handover.
pub(crate) fn leadership(history: &History, family: &str, today: &str) -> Vec<Handover> {
    let models = history.models_in(family);
    let Some(first) = history.first_date(family) else {
        return Vec::new();
    };
    if models.is_empty() {
        return Vec::new();
    }
    let dates = crate::pages::day_run(Range::All, Some(&first));
    let dates: Vec<String> = dates.into_iter().filter(|d| d.as_str() <= today).collect();
    if dates.is_empty() {
        return Vec::new();
    }

    let mut window: Vec<i64> = vec![0; models.len()];
    let mut per_day: Vec<Vec<i64>> = Vec::with_capacity(dates.len());
    for date in &dates {
        per_day.push(models.iter().map(|m| history.day(m, date).tokens).collect());
    }

    let mut raw_leaders: Vec<Option<String>> = Vec::with_capacity(dates.len());
    let mut previous: Option<usize> = None;
    for i in 0..dates.len() {
        for (j, sums) in window.iter_mut().enumerate() {
            *sums += per_day[i][j];
            if i >= 14 {
                *sums -= per_day[i - 14][j];
            }
        }
        let best = window.iter().copied().max().unwrap_or(0);
        if best <= 0 {
            previous = None;
            raw_leaders.push(None);
            continue;
        }
        let leader = previous
            .filter(|&p| window[p] == best)
            .or_else(|| window.iter().position(|&v| v == best));
        previous = leader;
        raw_leaders.push(leader.map(|p| models[p].clone()));
    }

    let mut confirmed: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < raw_leaders.len() {
        let Some(leader) = raw_leaders[i].clone() else {
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < raw_leaders.len() && raw_leaders[j].as_deref() == Some(leader.as_str()) {
            j += 1;
        }
        if j - i >= 10 && confirmed.last().map(|(m, _)| m.as_str()) != Some(leader.as_str()) {
            confirmed.push((leader, dates[i].clone()));
        }
        i = j;
    }

    let mut handovers = Vec::new();
    for pair in confirmed.windows(2) {
        let (prev, _) = &pair[0];
        let (model, date) = &pair[1];
        if model != prev {
            handovers.push(Handover {
                date: date.clone(),
                model: model.clone(),
            });
        }
    }
    handovers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(rows: &[(String, &str, i64)]) -> History {
        let rows = rows
            .iter()
            .map(|(date, model, tokens)| ModelMeasureDay {
                date: date.clone(),
                model: (*model).into(),
                tokens: *tokens,
                events: 1,
                cost_usd: None,
            })
            .collect();
        History::from_rows(rows)
    }

    fn day(month: u8, d: u32) -> String {
        format!("2026-{month:02}-{d:02}")
    }

    #[test]
    fn short_lead_runs_are_ignored() {
        let mut rows = Vec::new();
        for d in 1..=25 {
            rows.push((day(1, d), "claude-a", 100));
        }
        rows.push((day(1, 15), "claude-b", 500));
        let h = history(&rows);
        let hand = leadership(&h, "Claude", &day(1, 25));
        assert!(hand.is_empty());
    }

    #[test]
    fn a_held_lead_is_a_handover_dated_at_its_first_day() {
        let mut rows = Vec::new();
        for d in 1..=30 {
            rows.push((day(1, d), "claude-a", 100));
        }
        for d in 1..=20 {
            rows.push((day(1, d), "claude-b", 300));
        }
        for d in 1..=20 {
            rows.push((day(2, d), "claude-c", 1000));
        }
        let h = history(&rows);
        let hand = leadership(&h, "Claude", &day(2, 20));
        assert!(!hand.is_empty());
        assert_eq!(hand.last().unwrap().model, "claude-c");
        assert!(hand.last().unwrap().date >= day(1, 21));
    }

    #[test]
    fn one_model_leads_without_a_handover() {
        let rows: Vec<_> = (1..=20).map(|d| (day(1, d), "claude-a", 10)).collect();
        let h = history(&rows);
        let hand = leadership(&h, "Claude", &day(1, 20));
        assert!(hand.is_empty());
    }
}
