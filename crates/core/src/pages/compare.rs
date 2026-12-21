//! Compare: two models measured against each other on one board.
//!
//! WackChatter's estimated rows never enter a matchup figure. They travel
//! beside the measured totals so the page can show them without mixing them
//! into tokens, costs, rates, race days or shared places. The snapshot also
//! prepares the chart columns, folded quiet days, local work hours and the
//! equal-spend fallback, so the view only draws what it is given.

use std::collections::{BTreeMap, HashMap};

use jiff::tz::TimeZone;
use jiff::Timestamp;

use crate::aggregate::{self, CompareModel, DbResult, TimingStats};
use crate::pages::overview::Range;
use crate::pages::{days_between, fold_quiet, project_names, range_palette, Column, ProjectPaint};
use crate::store::Store;

/// A speed comparison needs this many eligible calls on each side.
pub const SPEED_SAMPLE: i64 = 20;

/// The equal-spend amounts the headline offers, in dollars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Spend {
    One,
    #[default]
    Ten,
    Fifty,
    Hundred,
}

impl Spend {
    pub const ALL: [Spend; 4] = [Spend::One, Spend::Ten, Spend::Fifty, Spend::Hundred];

    pub fn dollars(self) -> f64 {
        match self {
            Spend::One => 1.0,
            Spend::Ten => 10.0,
            Spend::Fifty => 50.0,
            Spend::Hundred => 100.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Spend::One => "$1",
            Spend::Ten => "$10",
            Spend::Fifty => "$50",
            Spend::Hundred => "$100",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelChoice {
    pub model: String,
    /// All-time measured tokens; the builder's order and figure.
    pub tokens: i64,
    pub calls: i64,
    pub active_days: i64,
    pub harnesses: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ComparePage {
    pub range: Range,
    pub catalog: Vec<ModelChoice>,
    pub matchup: Option<Matchup>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NameTokens {
    pub name: String,
    pub tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SideTiming {
    pub avg_duration_ms: Option<f64>,
    pub avg_ttft_ms: Option<f64>,
    pub end_to_end_output_tps: Option<f64>,
    pub generation_output_tps: Option<f64>,
    pub timed_calls: i64,
    pub ttft_calls: i64,
    pub generation_calls: i64,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub model: String,
    pub tokens: i64,
    pub estimated_tokens: i64,
    pub calls: i64,
    pub sessions: i64,
    pub cost_usd: Option<f64>,
    pub priced_tokens: i64,
    pub priced_events: i64,
    pub priced_share: Option<f64>,
    pub rate_per_mtok: Option<f64>,
    pub tokens_per_call: Option<f64>,
    pub cost_per_call: Option<f64>,
    pub input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_served: Option<f64>,
    pub active_days: i64,
    pub current_streak: i64,
    pub longest_streak: i64,
    pub peak_day: Option<String>,
    pub peak_day_tokens: i64,
    pub local_hours: Vec<i64>,
    pub busiest_hour: Option<usize>,
    pub timing: SideTiming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MileageKind {
    Paid,
    FirstFree,
    SecondFree,
    BothFree,
    Unpriced,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mileage {
    pub spend: Spend,
    pub kind: MileageKind,
    pub first_rate: Option<f64>,
    pub second_rate: Option<f64>,
    pub first_tokens: Option<f64>,
    pub second_tokens: Option<f64>,
    pub ratio: Option<f64>,
    /// 0 for the first model, 1 for the second; None on a tie or without a rate.
    pub leader: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RaceColumn {
    Day {
        date: String,
        first: i64,
        second: i64,
        running_first: i64,
        running_second: i64,
    },
    Quiet {
        days: usize,
        running_first: i64,
        running_second: i64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RaceGap {
    pub date: String,
    /// 0 for the first model, 1 for the second.
    pub side: u8,
    pub margin: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Race {
    pub columns: Vec<RaceColumn>,
    pub first_wins: i64,
    pub second_wins: i64,
    pub ties: i64,
    pub lead_changes: usize,
    pub latest_leader: Option<u8>,
    pub biggest_gap: Option<RaceGap>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaceShare {
    pub project: String,
    pub name: String,
    pub first_tokens: i64,
    pub second_tokens: i64,
    pub paint: ProjectPaint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectPlace {
    pub project: String,
    pub name: String,
    pub tokens: i64,
    pub paint: ProjectPaint,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Places {
    pub shared_projects: Vec<PlaceShare>,
    pub shared_harnesses: Vec<NameTokens>,
    pub first_project: Option<ProjectPlace>,
    pub second_project: Option<ProjectPlace>,
    pub first_harness: Option<NameTokens>,
    pub second_harness: Option<NameTokens>,
    /// The range's pins, so the view uses the Projects palette consistently.
    pub pins: Vec<String>,
}

/// The token milestones the race chart measures speed against, ascending.
pub const MILESTONE_TIERS: [(i64, &str); 5] = [
    (1_000_000, "1m"),
    (10_000_000, "10m"),
    (100_000_000, "100m"),
    (500_000_000, "500m"),
    (1_000_000_000, "1b"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct MilestoneHit {
    pub tier: &'static str,
    pub target: i64,
    /// Whole UTC days from the model's first measured use to the first day
    /// its cumulative measured tokens reached the tier. 0 is `same day`.
    pub days: i64,
}

/// One model's cumulative measured growth since its first use, all time.
/// Milestones ignore the page's range: a windowed number would be meaningless.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelGrowth {
    /// UTC date (`YYYY-MM-DD`) of the model's first measured use.
    pub first_date: String,
    /// Whole UTC days from the first to the latest day with measured use.
    pub days_since_first: i64,
    /// Cumulative measured tokens; index is the UTC day since first use.
    /// Length `days_since_first + 1`, zero-filled through quiet gaps.
    pub daily_cumulative: Vec<i64>,
    /// Reached tiers in ascending order; an unreached tier never appears.
    pub hits: Vec<MilestoneHit>,
    pub total: i64,
    /// The first unreached tier as `(tier, target, current)`, for progress.
    pub next_tier: Option<(&'static str, i64, i64)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Milestones {
    pub first: ModelGrowth,
    pub second: ModelGrowth,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeedPair {
    pub first: Option<f64>,
    pub second: Option<f64>,
    pub first_calls: i64,
    pub second_calls: i64,
    pub leader: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Speed {
    pub response_ms: Option<SpeedPair>,
    pub ttft_ms: Option<SpeedPair>,
    pub output_tps: Option<SpeedPair>,
    pub generation_tps: Option<SpeedPair>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Matchup {
    pub first: Side,
    pub second: Side,
    pub mileage: Mileage,
    pub race: Race,
    pub places: Places,
    pub speed: Speed,
    pub milestones: Milestones,
}

impl Matchup {
    /// The same matchup with the two sides exchanged. Swapping on the page is
    /// a local view change, so it must not query or alter a figure.
    pub fn oriented(&self, flipped: bool) -> Matchup {
        if !flipped {
            return self.clone();
        }
        let swap_leader = |leader: Option<u8>| leader.map(|l| 1 - l);
        let mile = Mileage {
            spend: self.mileage.spend,
            kind: match self.mileage.kind {
                MileageKind::FirstFree => MileageKind::SecondFree,
                MileageKind::SecondFree => MileageKind::FirstFree,
                other => other,
            },
            first_rate: self.mileage.second_rate,
            second_rate: self.mileage.first_rate,
            first_tokens: self.mileage.second_tokens,
            second_tokens: self.mileage.first_tokens,
            ratio: self.mileage.ratio,
            leader: swap_leader(self.mileage.leader),
        };
        let columns = self
            .race
            .columns
            .iter()
            .map(|c| match c {
                RaceColumn::Day { date, first, second, running_first, running_second } => RaceColumn::Day {
                    date: date.clone(),
                    first: *second,
                    second: *first,
                    running_first: *running_second,
                    running_second: *running_first,
                },
                RaceColumn::Quiet { days, running_first, running_second } => RaceColumn::Quiet {
                    days: *days,
                    running_first: *running_second,
                    running_second: *running_first,
                },
            })
            .collect();
        let race = Race {
            columns,
            first_wins: self.race.second_wins,
            second_wins: self.race.first_wins,
            ties: self.race.ties,
            lead_changes: self.race.lead_changes,
            latest_leader: swap_leader(self.race.latest_leader),
            biggest_gap: self.race.biggest_gap.as_ref().map(|g| RaceGap {
                date: g.date.clone(),
                side: 1 - g.side,
                margin: g.margin,
            }),
        };
        let places = Places {
            shared_projects: self
                .places
                .shared_projects
                .iter()
                .map(|p| PlaceShare {
                    project: p.project.clone(),
                    name: p.name.clone(),
                    first_tokens: p.second_tokens,
                    second_tokens: p.first_tokens,
                    paint: p.paint.clone(),
                })
                .collect(),
            shared_harnesses: self.places.shared_harnesses.clone(),
            first_project: self.places.second_project.clone(),
            second_project: self.places.first_project.clone(),
            first_harness: self.places.second_harness.clone(),
            second_harness: self.places.first_harness.clone(),
            pins: self.places.pins.clone(),
        };
        let pair = |p: &SpeedPair| SpeedPair {
            first: p.second,
            second: p.first,
            first_calls: p.second_calls,
            second_calls: p.first_calls,
            leader: swap_leader(p.leader),
        };
        let speed = Speed {
            response_ms: self.speed.response_ms.as_ref().map(pair),
            ttft_ms: self.speed.ttft_ms.as_ref().map(pair),
            output_tps: self.speed.output_tps.as_ref().map(pair),
            generation_tps: self.speed.generation_tps.as_ref().map(pair),
        };
        Matchup {
            first: self.second.clone(),
            second: self.first.clone(),
            mileage: mile,
            race,
            places,
            speed,
            milestones: Milestones {
                first: self.milestones.second.clone(),
                second: self.milestones.first.clone(),
            },
        }
    }
}

fn side(model: CompareModel, buckets: &[(i64, i64)], tz: &TimeZone) -> Side {
    let tokens = model.tokens;
    let (local_hours, busiest_hour) = local_hours(buckets, tz);
    Side {
        model: model.model,
        tokens,
        estimated_tokens: model.estimated_tokens,
        calls: model.events,
        sessions: model.sessions,
        cost_usd: model.priced_cost_usd,
        priced_tokens: model.priced_tokens,
        priced_events: model.priced_events,
        priced_share: (tokens > 0).then(|| model.priced_tokens as f64 / tokens as f64),
        rate_per_mtok: model.cost_per_mtok,
        tokens_per_call: (model.events > 0).then(|| model.tokens as f64 / model.events as f64),
        cost_per_call: (model.priced_events > 0)
            .then(|| model.priced_cost_usd.map(|c| c / model.priced_events as f64))
            .flatten(),
        input_tokens: model.input_tokens,
        cache_read_tokens: model.cache_read_tokens,
        cache_served: (model.input_tokens + model.cache_read_tokens > 0).then(|| {
            model.cache_read_tokens as f64 / (model.input_tokens + model.cache_read_tokens) as f64
        }),
        active_days: model.active_days,
        current_streak: model.current_streak,
        longest_streak: model.longest_streak,
        peak_day: model.peak_day,
        peak_day_tokens: model.peak_day_tokens,
        local_hours,
        busiest_hour,
        timing: timing(&model.timing),
    }
}

fn timing(t: &TimingStats) -> SideTiming {
    SideTiming {
        avg_duration_ms: t.avg_duration_ms,
        avg_ttft_ms: t.avg_ttft_ms,
        end_to_end_output_tps: t.end_to_end_output_tps,
        generation_output_tps: t.generation_output_tps,
        timed_calls: t.timed_calls,
        ttft_calls: t.ttft_calls,
        generation_calls: t.generation_calls,
        sources: t.sources.iter().map(|s| s.source.clone()).collect(),
    }
}

/// Each UTC rollup hour bucket is shifted on its own timestamp, so daylight
/// saving lands every bucket on its wall-clock hour instead of using one
/// offset for the whole page.
fn local_hours(buckets: &[(i64, i64)], tz: &TimeZone) -> (Vec<i64>, Option<usize>) {
    let mut hours = vec![0i64; 24];
    for &(hour, tokens) in buckets {
        let Ok(t) = Timestamp::from_millisecond(hour * 3_600_000) else { continue };
        let z = t.to_zoned(tz.clone());
        hours[z.hour().rem_euclid(24) as usize] += tokens;
    }
    let best = hours
        .iter()
        .enumerate()
        .filter(|(_, &v)| v > 0)
        .max_by_key(|(i, &v)| (v, std::cmp::Reverse(*i)))
        .map(|(i, _)| i);
    (hours, best)
}

fn mileage(first: &Side, second: &Side, spend: Spend) -> Mileage {
    let (a, b) = (first.rate_per_mtok, second.rate_per_mtok);
    let mut m = Mileage {
        spend,
        kind: MileageKind::Unpriced,
        first_rate: a,
        second_rate: b,
        first_tokens: None,
        second_tokens: None,
        ratio: None,
        leader: None,
    };
    match (a, b) {
        (Some(ra), Some(rb)) if ra == 0.0 && rb == 0.0 => m.kind = MileageKind::BothFree,
        (Some(0.0), Some(_)) => m.kind = MileageKind::FirstFree,
        (Some(_), Some(0.0)) => m.kind = MileageKind::SecondFree,
        (Some(ra), Some(rb)) => {
            m.kind = MileageKind::Paid;
            let ta = spend.dollars() / ra * 1_000_000.0;
            let tb = spend.dollars() / rb * 1_000_000.0;
            m.first_tokens = Some(ta);
            m.second_tokens = Some(tb);
            if ta > 0.0 && tb > 0.0 {
                m.ratio = Some(ta.max(tb) / ta.min(tb));
                if (ta - tb).abs() > 1e-9 {
                    m.leader = Some(if ta > tb { 0 } else { 1 });
                }
            }
        }
        _ => {}
    }
    m
}

fn day_no(date: &str) -> Option<i64> {
    days_between("1970-01-01", date)
}

fn date_of(day: i64) -> String {
    use jiff::ToSpan;
    jiff::civil::date(1970, 1, 1)
        .checked_add(day.days())
        .map(|d| d.to_string())
        .unwrap_or_default()
}

fn race(daily: &[aggregate::ComparisonDailyRow], rivalry: &aggregate::Rivalry) -> Race {
    let by_date: BTreeMap<&str, (i64, i64)> =
        daily.iter().map(|d| (d.date.as_str(), (d.a_tokens, d.b_tokens))).collect();
    let (Some(&first), Some(&last)) = (by_date.keys().next(), by_date.keys().next_back()) else {
        return Race::default();
    };
    let (Some(start), Some(end)) = (day_no(first), day_no(last)) else { return Race::default() };
    let n = (end - start + 1).max(0) as usize;
    let mut active = vec![false; n];
    for (date, &(a, b)) in &by_date {
        if let Some(d) = day_no(date) {
            if (start..=end).contains(&d) {
                active[(d - start) as usize] = a > 0 || b > 0;
            }
        }
    }
    let columns = fold_quiet(&active);
    let mut running_first = 0i64;
    let mut running_second = 0i64;
    let mut out = Vec::with_capacity(columns.len());
    for col in columns {
        match col {
            Column::Day(i) => {
                let date = date_of(start + i as i64);
                let (a, b) = by_date.get(date.as_str()).copied().unwrap_or((0, 0));
                running_first += a;
                running_second += b;
                out.push(RaceColumn::Day {
                    date,
                    first: a,
                    second: b,
                    running_first,
                    running_second,
                });
            }
            Column::Quiet { days, .. } => out.push(RaceColumn::Quiet {
                days,
                running_first,
                running_second,
            }),
        }
    }
    Race {
        columns: out,
        first_wins: rivalry.a_wins,
        second_wins: rivalry.b_wins,
        ties: rivalry.ties,
        lead_changes: rivalry.lead_changes.len(),
        latest_leader: rivalry.latest_direction.as_deref().and_then(side_of),
        biggest_gap: rivalry.biggest_gap.as_ref().and_then(|g| {
            Some(RaceGap { date: g.date.clone(), side: side_of(&g.wider_side)?, margin: g.margin })
        }),
    }
}

fn side_of(direction: &str) -> Option<u8> {
    match direction {
        "a" => Some(0),
        "b" => Some(1),
        _ => None,
    }
}

fn speed(first: &SideTiming, second: &SideTiming) -> Speed {
    let pair = |a: Option<f64>, b: Option<f64>, ac: i64, bc: i64, lower: bool| -> Option<SpeedPair> {
        if a.is_none() && b.is_none() {
            return None;
        }
        let leader = match (a, b) {
            (Some(x), Some(y)) if ac >= SPEED_SAMPLE && bc >= SPEED_SAMPLE && (x - y).abs() > 1e-9 => {
                Some(if (lower && x < y) || (!lower && x > y) { 0 } else { 1 })
            }
            _ => None,
        };
        Some(SpeedPair { first: a, second: b, first_calls: ac, second_calls: bc, leader })
    };
    Speed {
        response_ms: pair(first.avg_duration_ms, second.avg_duration_ms, first.timed_calls, second.timed_calls, true),
        ttft_ms: pair(first.avg_ttft_ms, second.avg_ttft_ms, first.ttft_calls, second.ttft_calls, true),
        output_tps: pair(
            first.end_to_end_output_tps,
            second.end_to_end_output_tps,
            first.timed_calls,
            second.timed_calls,
            false,
        ),
        generation_tps: pair(
            first.generation_output_tps,
            second.generation_output_tps,
            first.generation_calls,
            second.generation_calls,
            false,
        ),
    }
}

fn places(
    first: &CompareModel,
    second: &CompareModel,
    paints: &HashMap<String, ProjectPaint>,
    pins: Vec<String>,
) -> Places {
    let source_map = |m: &CompareModel| -> BTreeMap<String, i64> {
        m.by_source.iter().filter(|s| s.tokens > 0).map(|s| (s.source.clone(), s.tokens)).collect()
    };
    let first_sources = source_map(first);
    let second_sources = source_map(second);

    let first_projects: BTreeMap<&str, i64> = first
        .by_project
        .iter()
        .filter(|p| p.tokens > 0 && p.project != "unknown")
        .map(|p| (p.project.as_str(), p.tokens))
        .collect();
    let second_projects: BTreeMap<&str, i64> = second
        .by_project
        .iter()
        .filter(|p| p.tokens > 0 && p.project != "unknown")
        .map(|p| (p.project.as_str(), p.tokens))
        .collect();

    let shared_paths: Vec<String> = first_projects
        .keys()
        .filter(|p| second_projects.contains_key(**p))
        .map(|p| (*p).to_string())
        .collect();
    let lead_paths = |projects: &BTreeMap<&str, i64>| -> Option<String> {
        projects
            .iter()
            .max_by(|(na, ta), (nb, tb)| ta.cmp(tb).then_with(|| nb.cmp(na)))
            .map(|(p, _)| (*p).to_string())
    };
    let first_lead_path = lead_paths(&first_projects);
    let second_lead_path = lead_paths(&second_projects);

    let mut all_paths = shared_paths.clone();
    all_paths.extend(first_lead_path.clone());
    all_paths.extend(second_lead_path.clone());
    all_paths.sort();
    all_paths.dedup();
    let display_names = project_names(&all_paths);
    let display: HashMap<String, String> = all_paths
        .iter()
        .cloned()
        .zip(display_names.iter().cloned())
        .collect();
    let paint = |p: &str| paints.get(p).cloned().unwrap_or_default();

    let mut shared_projects: Vec<PlaceShare> = shared_paths
        .iter()
        .map(|p| {
            let a = first_projects.get(p.as_str()).copied().unwrap_or(0);
            let b = second_projects.get(p.as_str()).copied().unwrap_or(0);
            PlaceShare {
                project: p.clone(),
                name: display.get(p).cloned().unwrap_or_else(|| p.clone()),
                first_tokens: a,
                second_tokens: b,
                paint: paint(p),
            }
        })
        .collect();
    shared_projects.sort_by(|a, b| {
        (b.first_tokens + b.second_tokens)
            .cmp(&(a.first_tokens + a.second_tokens))
            .then_with(|| a.name.cmp(&b.name))
    });

    let shared_names: Vec<String> = first_sources
        .keys()
        .filter(|s| second_sources.contains_key(*s))
        .cloned()
        .collect();
    let mut shared_harnesses: Vec<NameTokens> = shared_names
        .into_iter()
        .map(|s| {
            let tokens = first_sources.get(&s).copied().unwrap_or(0)
                + second_sources.get(&s).copied().unwrap_or(0);
            NameTokens { name: s, tokens }
        })
        .collect();
    shared_harnesses.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));

    let lead_project = |p: Option<String>| -> Option<ProjectPlace> {
        let p = p?;
        let name = display.get(&p).cloned().unwrap_or_else(|| p.clone());
        let tokens = first_projects
            .get(p.as_str())
            .copied()
            .or_else(|| second_projects.get(p.as_str()).copied())
            .unwrap_or(0);
        Some(ProjectPlace { paint: paint(&p), project: p, name, tokens })
    };
    let top_source = |map: &BTreeMap<String, i64>| -> Option<NameTokens> {
        map.iter()
            .max_by(|(na, ta), (nb, tb)| ta.cmp(tb).then_with(|| nb.cmp(na)))
            .map(|(name, &tokens)| NameTokens { name: name.clone(), tokens })
    };
    Places {
        shared_projects,
        shared_harnesses,
        first_project: lead_project(first_lead_path),
        second_project: lead_project(second_lead_path),
        first_harness: top_source(&first_sources),
        second_harness: top_source(&second_sources),
        pins,
    }
}

/// The cumulative walk behind the milestone race: UTC days keyed dense from
/// the model's first measured use, crossings marked in whole days since it.
/// Hour buckets would only matter inside the first day, and the strip already
/// calls everything there `same day`, so day granularity is exact for the UI.
fn growth(by_day: &BTreeMap<i32, i64>) -> ModelGrowth {
    let (Some((&first_day, _)), Some((&last_day, _))) = (by_day.iter().next(), by_day.iter().next_back()) else {
        return ModelGrowth::default();
    };
    let len = (last_day - first_day + 1) as usize;
    let mut daily_cumulative = vec![0i64; len];
    let mut total = 0i64;
    // Forward-fill: a quiet day holds the running total, so the curve flattens
    // instead of dropping and `position` lands on the first crossing day.
    for (i, slot) in daily_cumulative.iter_mut().enumerate() {
        if let Some(&tokens) = by_day.get(&(first_day + i as i32)) {
            total += tokens;
        }
        *slot = total;
    }
    let mut hits = Vec::new();
    let mut next_tier = None;
    for &(target, tier) in &MILESTONE_TIERS {
        match daily_cumulative.iter().position(|&c| c >= target) {
            Some(i) => hits.push(MilestoneHit { tier, target, days: i as i64 }),
            None => {
                next_tier = Some((tier, target, total));
                break;
            }
        }
    }
    ModelGrowth {
        first_date: crate::rollup::format_day(first_day),
        days_since_first: (len as i64) - 1,
        daily_cumulative,
        hits,
        total,
        next_tier,
    }
}

fn matchup(
    store: &Store,
    comparison: aggregate::ModelComparison,
    range: Range,
    spend: Spend,
    tz: &TimeZone,
) -> DbResult<Matchup> {
    let days = range.days();
    let first_buckets = aggregate::measured_model_hour_buckets(store, &comparison.a.model, days)?;
    let second_buckets = aggregate::measured_model_hour_buckets(store, &comparison.b.model, days)?;
    let (paints, pins) = range_palette(store, range)?;
    let race = race(&comparison.daily, &comparison.rivalry);
    let places = places(&comparison.a, &comparison.b, &paints, pins);
    let first_growth = growth(&aggregate::measured_model_daily(store, &comparison.a.model)?);
    let second_growth = growth(&aggregate::measured_model_daily(store, &comparison.b.model)?);
    let first = side(comparison.a, &first_buckets, tz);
    let second = side(comparison.b, &second_buckets, tz);
    Ok(Matchup {
        mileage: mileage(&first, &second, spend),
        race,
        speed: speed(&first.timing, &second.timing),
        places,
        milestones: Milestones { first: first_growth, second: second_growth },
        first,
        second,
    })
}

pub fn compare_page(
    store: &Store,
    first: Option<&str>,
    second: Option<&str>,
    range: Range,
    spend: Spend,
) -> DbResult<ComparePage> {
    compare_page_in(store, first, second, range, spend, &TimeZone::system())
}

/// The same snapshot with an explicit zone, for tests and for the live scene.
pub fn compare_page_in(
    store: &Store,
    first: Option<&str>,
    second: Option<&str>,
    range: Range,
    spend: Spend,
    tz: &TimeZone,
) -> DbResult<ComparePage> {
    let catalog: Vec<ModelChoice> = aggregate::measured_model_catalog(store)?
        .into_iter()
        .map(|m| ModelChoice {
            model: m.model,
            tokens: m.tokens,
            calls: m.calls,
            active_days: m.active_days,
            harnesses: m.harnesses,
            cost_usd: m.cost_usd,
        })
        .collect();
    let mut page = ComparePage { range, catalog, matchup: None };
    let (Some(a), Some(b)) = (first, second) else { return Ok(page) };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() || b.is_empty() || a == b {
        return Ok(page);
    }
    if !page.catalog.iter().any(|c| c.model == a) || !page.catalog.iter().any(|c| c.model == b) {
        return Ok(page);
    }
    let Some(comparison) = aggregate::model_comparison_measured(store, a, b, range.days())? else {
        return Ok(page);
    };
    page.matchup = Some(matchup(store, comparison, range, spend, tz)?);
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use crate::aggregate::{ComparisonDailyRow, DailyGap, LeadChange, ProjectRow, Rivalry};
    use crate::models::{Source, UsageEvent};
    use crate::store::Store;

    const DAY: i64 = 86_400_000;

    fn side(name: &str, rate: Option<f64>) -> Side {
        Side {
            model: name.into(),
            tokens: 1_000_000,
            estimated_tokens: 0,
            calls: 10,
            sessions: 4,
            cost_usd: rate.map(|r| r * 1.0),
            priced_tokens: if rate.is_some() { 1_000_000 } else { 0 },
            priced_events: if rate.is_some() { 10 } else { 0 },
            priced_share: rate.map(|_| 1.0),
            rate_per_mtok: rate,
            tokens_per_call: Some(100_000.0),
            cost_per_call: rate.map(|r| r / 10.0),
            input_tokens: 500_000,
            cache_read_tokens: 500_000,
            cache_served: Some(0.5),
            active_days: 4,
            current_streak: 1,
            longest_streak: 2,
            peak_day: None,
            peak_day_tokens: 0,
            local_hours: vec![0; 24],
            busiest_hour: None,
            timing: SideTiming::default(),
        }
    }

    #[test]
    fn mileage_uses_spend_rate_and_names_free_and_unpriced() {
        let m = mileage(&side("a", Some(2.0)), &side("b", Some(4.0)), Spend::Ten);
        assert_eq!(m.kind, MileageKind::Paid);
        assert_eq!(m.first_tokens, Some(5_000_000.0));
        assert_eq!(m.second_tokens, Some(2_500_000.0));
        assert_eq!(m.leader, Some(0));
        assert_eq!(m.ratio, Some(2.0));

        let free = mileage(&side("a", Some(0.0)), &side("b", Some(2.0)), Spend::Ten);
        assert_eq!(free.kind, MileageKind::FirstFree);
        assert!(free.first_tokens.is_none() && free.ratio.is_none());
        assert_eq!(mileage(&side("a", Some(0.0)), &side("b", Some(0.0)), Spend::One).kind, MileageKind::BothFree);
        assert_eq!(mileage(&side("a", None), &side("b", Some(2.0)), Spend::Ten).kind, MileageKind::Unpriced);
    }

    #[test]
    fn race_folds_quiet_days_and_carries_running_totals() {
        let daily = vec![
            ComparisonDailyRow { date: "2026-12-01".into(), a_tokens: 10, b_tokens: 5 },
            ComparisonDailyRow { date: "2026-12-06".into(), a_tokens: 0, b_tokens: 7 },
        ];
        let rivalry = Rivalry {
            a_wins: 1,
            b_wins: 1,
            ties: 0,
            lead_changes: vec![LeadChange { date: "2026-12-06".into(), direction: "b".into() }],
            latest_date: Some("2026-12-06".into()),
            latest_direction: Some("b".into()),
            biggest_gap: Some(DailyGap { date: "2026-12-01".into(), wider_side: "a".into(), margin: 5 }),
        };
        let r = race(&daily, &rivalry);
        assert!(matches!(r.columns[1], RaceColumn::Quiet { days: 4, running_first: 10, running_second: 5 }));
        match &r.columns[2] {
            RaceColumn::Day { first, second, running_first, running_second, .. } => {
                assert_eq!((*first, *second, *running_first, *running_second), (0, 7, 10, 12));
            }
            _ => panic!("last column is a day"),
        }
        assert_eq!(r.lead_changes, 1);
        assert_eq!(r.latest_leader, Some(1));
        assert_eq!(r.biggest_gap.as_ref().map(|g| (g.side, g.margin)), Some((0, 5)));
    }

    #[test]
    fn local_hours_shift_each_bucket_on_its_own_date() {
        let tz = TimeZone::get("America/New_York").unwrap();
        let hour = |iso: &str| Timestamp::from_str(iso).unwrap().as_millisecond() / 3_600_000;
        let buckets = vec![
            (hour("2026-03-07T12:00:00Z"), 10), // 07:00 EST
            (hour("2026-03-09T12:00:00Z"), 20), // 08:00 EDT
        ];
        let (hours, busiest) = local_hours(&buckets, &tz);
        assert_eq!(hours[7], 10);
        assert_eq!(hours[8], 20);
        assert_eq!(busiest, Some(8));
    }

    #[test]
    fn speed_only_declares_a_leader_with_enough_calls() {
        let mut a = SideTiming { avg_duration_ms: Some(100.0), timed_calls: 19, ..SideTiming::default() };
        let mut b = SideTiming { avg_duration_ms: Some(200.0), timed_calls: 19, ..SideTiming::default() };
        assert_eq!(speed(&a, &b).response_ms.unwrap().leader, None);
        a.timed_calls = SPEED_SAMPLE;
        b.timed_calls = SPEED_SAMPLE;
        assert_eq!(speed(&a, &b).response_ms.unwrap().leader, Some(0));
    }

    #[test]
    fn shared_places_skip_unknown_and_order_by_combined_measured_tokens() {
        let mut a = CompareModel { model: "a".into(), ..CompareModel::default() };
        let mut b = CompareModel { model: "b".into(), ..CompareModel::default() };
        let pr = |p: &str, t: i64| ProjectRow {
            project: p.into(),
            tokens: t,
            events: 1,
            sessions: 1,
            cost_usd: None,
            first_ts: None,
            last_ts: None,
        };
        a.by_project = vec![pr("/w/x", 10), pr("/w/y", 50), pr("unknown", 99)];
        b.by_project = vec![pr("/w/x", 40), pr("/w/y", 10), pr("unknown", 99)];
        let paints = HashMap::new();
        let p = places(&a, &b, &paints, Vec::new());
        assert_eq!(p.shared_projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["y", "x"]);
        assert!(p.shared_projects.iter().all(|p| p.project != "unknown"));
        assert_eq!(p.shared_projects[0].first_tokens, 50);
        assert_eq!(p.shared_projects[0].second_tokens, 10);
    }

    #[test]
    fn growth_marks_crossings_in_whole_days_since_first_use() {
        let mut by_day = BTreeMap::new();
        // Day 100: 1m and 10m land on the first day itself (`same day`).
        by_day.insert(100, 12_000_000);
        // Days 101-103 are quiet; the curve zero-fills them without moving.
        by_day.insert(104, 200_000_000);
        // Day 105 crosses 500m and 1b together, in one big day.
        by_day.insert(105, 900_000_000);
        let g = growth(&by_day);
        assert_eq!(g.days_since_first, 5);
        assert_eq!(g.daily_cumulative.len(), 6);
        assert_eq!(g.daily_cumulative[3], 12_000_000, "quiet days hold the total");
        assert_eq!(g.total, 1_112_000_000);
        let days: Vec<(&str, i64)> = g.hits.iter().map(|h| (h.tier, h.days)).collect();
        assert_eq!(days, [("1m", 0), ("10m", 0), ("100m", 4), ("500m", 5), ("1b", 5)]);
        assert_eq!(g.next_tier, None);
    }

    #[test]
    fn growth_names_the_first_unreached_tier_with_progress() {
        let mut by_day = BTreeMap::new();
        by_day.insert(200, 600_000);
        by_day.insert(201, 500_000);
        let g = growth(&by_day);
        assert_eq!(g.hits.len(), 1);
        assert_eq!(g.hits[0].tier, "1m");
        assert_eq!(g.hits[0].days, 1);
        assert_eq!(g.next_tier, Some(("10m", 10_000_000, 1_100_000)));
        assert_eq!(g.first_date, crate::rollup::format_day(200));
    }

    #[test]
    fn growth_of_no_usage_is_empty() {
        let g = growth(&BTreeMap::new());
        assert!(g.hits.is_empty() && g.daily_cumulative.is_empty() && g.next_tier.is_none());
    }

    #[test]
    fn oriented_swaps_milestone_sides_without_changing_them() {
        let mut by_day = BTreeMap::new();
        by_day.insert(100, 2_000_000);
        let g = growth(&by_day);
        let m = Milestones { first: g.clone(), second: ModelGrowth::default() };
        let swapped = Milestones { first: m.second.clone(), second: m.first.clone() };
        assert_eq!(swapped.first, ModelGrowth::default());
        assert_eq!(swapped.second, g);
    }

    #[test]
    fn estimated_rows_stay_out_of_every_measured_figure() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = aggregate::now_ms();
        let event = |id: &str, source: Source, model: &str, input: i64, estimated: bool| UsageEvent {
            source,
            source_event_id: id.into(),
            ts: now - DAY,
            session_id: Some(format!("s-{id}")),
            project: Some("/tmp/p".into()),
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: input,
            output_tokens: 0,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        };
        store
            .insert_events(&[
                event("a1", Source::ClaudeCode, "claude-opus-4-6", 100, false),
                event("a2", Source::WackChatter, "claude-opus-4-6", 900, true),
                event("b1", Source::Codex, "gpt-5", 50, false),
            ])
            .unwrap();
        let page = compare_page_in(
            &store,
            Some("claude-opus-4-6"),
            Some("gpt-5"),
            Range::All,
            Spend::Ten,
            &TimeZone::UTC,
        )
        .unwrap();
        let m = page.matchup.unwrap();
        assert_eq!(m.first.tokens, 100);
        assert_eq!(m.first.estimated_tokens, 900);
        assert_eq!(m.second.tokens, 50);
        let total: i64 = m.race.columns.iter().map(|c| match c {
            RaceColumn::Day { first, second, .. } => first + second,
            RaceColumn::Quiet { .. } => 0,
        }).sum();
        assert_eq!(total, 150, "the race draws measured tokens only");
        assert_eq!(page.catalog.iter().find(|c| c.model == "claude-opus-4-6").unwrap().tokens, 100);
        assert_eq!(m.milestones.first.total, 100, "the growth curve counts measured tokens only");
        assert_eq!(m.milestones.second.total, 50);
        assert!(m.milestones.first.hits.is_empty(), "a 100-token model reaches no tier");
        assert_eq!(m.milestones.first.next_tier, Some(("1m", 1_000_000, 100)));
    }
}
