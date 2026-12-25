//! A deterministic overview for headless snapshots (`--scene`), so visual
//! checks never depend on the machine's real history.

use std::sync::Arc;

use tt_core::aggregate::Achievement;
use tt_core::families::family_for;
use tt_core::logos::for_model;
use tt_core::pages::activity::{activity_page, ActivityPage, DayCell, History as ActivityHistory, HourBucket, SessionInterval};
use tt_core::pages::compare::{
    compare_page, ComparePage, Matchup, Mileage, MileageKind, MilestoneHit, Milestones, ModelChoice, ModelGrowth,
    PlaceShare, Places, ProjectPlace, Race, RaceColumn, RaceGap, Side, SideTiming, Speed, SpeedPair, Spend, NameTokens,
};
use tt_core::pages::families::{families_page, FamiliesPage, FamilyRow};
use tt_core::pages::family::{FamilyDay, FamilyDayModel, FamilyHarness, FamilyModel, FamilyModelDay, FamilyModelStart, Handover};
use tt_core::pages::family_card::{family_card, FamilyCard, FamilyProject};
use tt_core::pages::model_card::{model_card, CardHarness, CardProject, ModelCard};
use tt_core::names::ModelNames;
use tt_core::pages::model_names::{day_start, local_day, names_page, NameUsage, NamesPage, Use};
use tt_core::pages::project_folders::{folders_page, Folder, FoldersPage, Offer, Why};
use tt_core::pages::sources::{sources_page, Harness, Kept, Place, SourcesPage, TREND_DAYS as SOURCE_DAYS};
use tt_core::pages::project_card::{self, project_card, CardModel, CardSession, ProjectCard};
use tt_core::pages::projects::{projects_page, ProjectDay, ProjectRow, ProjectsPage};
use tt_core::pages::trends::{trends_page, History, TrendsPage};
use tt_core::pages::character_card::{character_card, CardPersona, CharacterCard};
use tt_core::pages::wackchatter::{
    BucketUnit, WackBucket, WackBuckets, WackCastActivity, WackCharacter, WackChatterLibrary,
    WackChatterRange, WackFeature, WackFeatureDay, WackHabits, WackLibraryState, WackModelRow,
    WackOutcomes, WackWhen,
};
use tt_core::pages::wackcode::{WackCodeCall, WackCodeChat, WackCodeDay, WackCodePage, WackCodeProject, WackCodeShare};
use tt_core::pages::{peak_day, project_names, CardDay, ProjectPaint};
use tt_core::pages::models::{models_page, FeedEvent, FeedItem, FeedKind, Group, ModelRow, ModelsPage, TREND_DAYS};
use tt_core::pages::overview::{overview_page, Busiest, DayPoint, ModelShare, OverviewPage, Range, SourceShare};
use tt_core::store::Store;
use tt_core::tt1_import;
use tt_core::weights::Weights;

/// The development database's real overview, for a headless look at real data
/// (`--scene live`), or the one `TOKENTRAIL_DB` names. Opening migrates an
/// older layout, so point `TOKENTRAIL_DB` at a copy to look at one untouched.
/// `None` until the app has run once and made that database.
fn live_store() -> Option<Store> {
    let path = match std::env::var_os("TOKENTRAIL_DB") {
        Some(p) => std::path::PathBuf::from(p),
        None => tt1_import::tt2_db_path(&tt1_import::data_dir()?, true),
    };
    if !path.is_file() {
        return None;
    }
    Store::open(&path).ok()
}

pub fn live(range: Range) -> Option<OverviewPage> {
    overview_page(&live_store()?, range).ok()
}

/// The dev database's Models page, and the card of its top model.
pub fn live_models(range: Range) -> Option<(ModelsPage, Option<ModelCard>)> {
    let store = live_store()?;
    let page = models_page(&store, range).ok()?;
    // `TT_CARD_MODEL` opens another model's card (the top model's otherwise).
    let model = std::env::var("TT_CARD_MODEL").ok().or_else(|| page.rows.first().map(|r| r.model.clone()));
    let card = model.and_then(|m| model_card(&store, &m, range).ok().flatten());
    Some((page, card))
}

/// The dev database's Families page, and the card of its top named family
/// (`TT_CARD_FAMILY` names another).
pub fn live_families(range: Range) -> Option<(FamiliesPage, Option<FamilyCard>)> {
    let store = live_store()?;
    let page = families_page(&store, range).ok()?;
    let family = std::env::var("TT_CARD_FAMILY").ok().or_else(|| {
        page.rows.iter().find(|r| !r.is_other).map(|r| r.family.clone())
    });
    let card = family.and_then(|f| family_card(&store, &f, range).ok().flatten());
    Some((page, card))
}

/// The dev database's Projects page, and the card of its top project
/// (`TT_CARD_PROJECT` names another).
pub fn live_projects(range: Range) -> Option<(ProjectsPage, Option<ProjectCard>)> {
    let store = live_store()?;
    let page = projects_page(&store, range).ok()?;
    let project = std::env::var("TT_CARD_PROJECT")
        .ok()
        .or_else(|| page.rows.iter().find(|r| r.project != "unknown").map(|r| r.project.clone()));
    let card = project.and_then(|p| project_card(&store, &p, range).ok().flatten());
    Some((page, card))
}

/// The dev database's Trends page.
pub fn live_trends(range: Range) -> Option<TrendsPage> {
    trends_page(&live_store()?, range).ok()
}

/// The dev database's Activity page.
pub fn live_activity() -> Option<ActivityPage> {
    activity_page(&live_store()?).ok()
}

/// The dev database's Compare page. `TT_COMPARE_A` and `TT_COMPARE_B` name
/// another pair; otherwise the two biggest measured models play.
pub fn live_compare(range: Range, spend: Spend) -> Option<ComparePage> {
    let store = live_store()?;
    let catalog = tt_core::aggregate::measured_model_catalog(&store).ok()?;
    let a = std::env::var("TT_COMPARE_A").ok().or_else(|| catalog.first().map(|m| m.model.clone()));
    let b = std::env::var("TT_COMPARE_B").ok().or_else(|| catalog.get(1).map(|m| m.model.clone()));
    compare_page(&store, a.as_deref(), b.as_deref(), range, spend).ok()
}

/// A deterministic matchup for visual checks: Claude clay against GPT green,
/// with a quiet run, shared places and enough timing to compare.
pub fn compare() -> ComparePage {
    let hours = |peak: usize| -> Vec<i64> {
        (0..24).map(|h| {
            let d = (h as i64 - peak as i64).abs();
            (1000 - d * 90).max(30)
        }).collect()
    };
    let side = |model: &str, tokens: i64, rate: f64, peak: usize| Side {
        model: model.into(),
        tokens,
        estimated_tokens: 0,
        calls: tokens / 70_000,
        sessions: 420,
        cost_usd: Some(tokens as f64 / 1e6 * rate),
        priced_tokens: tokens,
        priced_events: tokens / 70_000,
        priced_share: Some(1.0),
        rate_per_mtok: Some(rate),
        tokens_per_call: Some(70_000.0),
        cost_per_call: Some(rate / 64_000.0),
        input_tokens: tokens / 3,
        cache_read_tokens: tokens / 2,
        cache_served: Some(0.6),
        active_days: 47,
        current_streak: 8,
        longest_streak: 21,
        peak_day: None,
        peak_day_tokens: 0,
        local_hours: hours(peak),
        busiest_hour: Some(peak),
        timing: SideTiming {
            avg_duration_ms: Some(if rate > 5.0 { 7400.0 } else { 5200.0 }),
            avg_ttft_ms: Some(if rate > 5.0 { 620.0 } else { 480.0 }),
            end_to_end_output_tps: Some(if rate > 5.0 { 74.0 } else { 96.0 }),
            generation_output_tps: Some(if rate > 5.0 { 97.0 } else { 112.0 }),
            timed_calls: 1800,
            ttft_calls: 1600,
            generation_calls: 1400,
            sources: vec![if rate > 5.0 { "claude_code".into() } else { "codex".into() }],
        },
    };
    let paint = |slot: usize| ProjectPaint { pin: None, slot: Some(slot) };
    let mut columns = Vec::new();
    let start = jiff::civil::date(2026, 11, 1);
    let mut fa = 0;
    let mut fb = 0;
    for i in 0..30 {
        if i == 12 {
            columns.push(RaceColumn::Quiet { days: 3, running_first: fa, running_second: fb });
            continue;
        }
        let a = ((i as i64 * 37 + 19) % 91 + 18) * 2_300_000;
        let b = ((i as i64 * 29 + 7) % 67 + 12) * 1_700_000;
        fa += a;
        fb += b;
        columns.push(RaceColumn::Day {
            date: start.checked_add(jiff::Span::new().days(i as i64)).unwrap().to_string(),
            first: a,
            second: b,
            running_first: fa,
            running_second: fb,
        });
    }
    // The milestone race: opus ran through every tier in its first six weeks;
    // gpt trailed from the start and is still short of a billion. Both curves
    // total what their sides claim, so the tape and the chart agree.
    let first_growth = synth_growth(
        "2026-08-28",
        &[(0, 300_000), (1, 12_000_000), (6, 110_000_000), (18, 520_000_000), (41, 1_100_000_000), (95, 22_000_000_000)],
        96,
    );
    let second_growth = synth_growth(
        "2026-09-04",
        &[(0, 150_000), (2, 2_200_000), (3, 11_000_000), (19, 105_000_000), (87, 510_000_000), (95, 740_000_000)],
        96,
    );
    ComparePage {
        range: Range::All,
        catalog: vec![
            ModelChoice { model: "claude-opus-5-5".into(), tokens: 22_000_000_000, calls: 314_285, active_days: 47, harnesses: 3, cost_usd: Some(165_000.0) },
            ModelChoice { model: "gpt-5.4".into(), tokens: 740_000_000, calls: 10_571, active_days: 47, harnesses: 2, cost_usd: Some(2_775.0) },
            ModelChoice { model: "deepseek-v4.1-flash".into(), tokens: 3_300_000_000, calls: 48_000, active_days: 31, harnesses: 2, cost_usd: Some(4_000.0) },
            ModelChoice { model: "gemini-4-neon".into(), tokens: 1_000_000_000, calls: 12_000, active_days: 19, harnesses: 1, cost_usd: Some(2_500.0) },
        ],
        matchup: Some(Matchup {
            first: side("claude-opus-5-5", 22_000_000_000, 7.5, 15),
            second: side("gpt-5.4", 740_000_000, 3.75, 17),
            mileage: Mileage {
                spend: Spend::Ten,
                kind: MileageKind::Paid,
                first_rate: Some(7.5),
                second_rate: Some(3.75),
                first_tokens: Some(1_333_333.0),
                second_tokens: Some(2_666_667.0),
                ratio: Some(2.0),
                leader: Some(1),
            },
            race: Race {
                columns,
                first_wins: 14,
                second_wins: 12,
                ties: 1,
                lead_changes: 4,
                latest_leader: Some(0),
                biggest_gap: Some(RaceGap { date: "2026-11-21".into(), side: 0, margin: 88_000_000 }),
            },
            places: Places {
                shared_projects: vec![
                    PlaceShare { project: "TokenTrail".into(), name: "TokenTrail".into(), first_tokens: 4_100_000_000, second_tokens: 3_400_000_000, paint: paint(0) },
                    PlaceShare { project: "wackcode".into(), name: "wackcode".into(), first_tokens: 2_200_000_000, second_tokens: 1_200_000_000, paint: paint(1) },
                    PlaceShare { project: "notes".into(), name: "notes".into(), first_tokens: 420_000_000, second_tokens: 310_000_000, paint: paint(2) },
                ],
                shared_harnesses: vec![
                    NameTokens { name: "wackcode".into(), tokens: 1_800_000_000 },
                    NameTokens { name: "wackchatter".into(), tokens: 900_000_000 },
                ],
                first_project: Some(ProjectPlace { project: "TokenTrail".into(), name: "TokenTrail".into(), tokens: 4_100_000_000, paint: paint(0) }),
                second_project: Some(ProjectPlace { project: "TokenTrail".into(), name: "TokenTrail".into(), tokens: 3_400_000_000, paint: paint(0) }),
                first_harness: Some(NameTokens { name: "claude_code".into(), tokens: 12_000_000_000 }),
                second_harness: Some(NameTokens { name: "codex".into(), tokens: 9_000_000_000 }),
                pins: Vec::new(),
            },
            speed: Speed {
                response_ms: Some(SpeedPair { first: Some(7400.0), second: Some(5200.0), first_calls: 1800, second_calls: 1600, leader: Some(1) }),
                ttft_ms: Some(SpeedPair { first: Some(620.0), second: Some(480.0), first_calls: 1600, second_calls: 1500, leader: Some(1) }),
                output_tps: Some(SpeedPair { first: Some(74.0), second: Some(96.0), first_calls: 1800, second_calls: 1600, leader: Some(1) }),
                generation_tps: Some(SpeedPair { first: Some(97.0), second: Some(112.0), first_calls: 1400, second_calls: 1300, leader: Some(1) }),
            },
            milestones: Milestones { first: first_growth, second: second_growth },
        }),
    }
}

/// Build a self-consistent synthetic growth curve whose milestone hits are
/// derived straight from `daily_cumulative`, just as core's `growth()` does.
fn synth_growth(first_date: &str, anchors: &[(i64, i64)], len: i64) -> ModelGrowth {
    let daily_cumulative: Vec<i64> = (0..len)
        .map(|d| {
            if d <= anchors[0].0 {
                return anchors[0].1;
            }
            for w in anchors.windows(2) {
                if d >= w[0].0 && d <= w[1].0 {
                    let span = (w[1].0 - w[0].0).max(1) as f64;
                    let t = (d - w[0].0) as f64 / span;
                    let a = (w[0].1 as f64).max(1.0).ln();
                    let b = (w[1].1 as f64).max(1.0).ln();
                    return (a + (b - a) * t).exp() as i64;
                }
            }
            anchors.last().map(|a| a.1).unwrap_or(0)
        })
        .collect();
    let total = daily_cumulative.last().copied().unwrap_or(0);
    let mut hits = Vec::new();
    let mut next_tier = None;
    for &(target, tier) in &tt_core::pages::compare::MILESTONE_TIERS {
        match daily_cumulative.iter().position(|&c| c >= target) {
            Some(i) => hits.push(MilestoneHit { tier, target, days: i as i64 }),
            None => {
                next_tier = Some((tier, target, total));
                break;
            }
        }
    }
    ModelGrowth {
        first_date: first_date.into(),
        days_since_first: (len - 1).max(0),
        daily_cumulative,
        hits,
        total,
        next_tier,
    }
}

/// A same-family pair where both models blew past 1m and 10m on day 0, with
/// one mature heavy model (2.5B over 108d) against a younger sibling (132M over 12d).
pub fn compare_sameday() -> ComparePage {
    let mut page = compare();
    if let Some(m) = page.matchup.as_mut() {
        m.first.model = "GLM-5.3".into();
        m.first.tokens = 2_500_000_000;
        m.second.model = "GLM-5.4".into();
        m.second.tokens = 132_000_000;
        m.milestones = Milestones {
            first: synth_growth(
                "2026-09-01",
                &[
                    (0, 58_000_000),
                    (1, 118_000_000),
                    (5, 185_000_000),
                    (10, 310_000_000),
                    (17, 520_000_000),
                    (35, 1_040_000_000),
                    (65, 1_650_000_000),
                    (90, 1_950_000_000),
                    (108, 2_500_000_000),
                ],
                109,
            ),
            second: synth_growth(
                "2026-12-06",
                &[
                    (0, 40_000_000),
                    (5, 56_000_000),
                    (7, 102_000_000),
                    (12, 132_000_000),
                ],
                13,
            ),
        };
    }
    page.catalog = vec![
        ModelChoice { model: "GLM-5.3".into(), tokens: 2_500_000_000, calls: 35_000, active_days: 72, harnesses: 2, cost_usd: Some(2_400.0) },
        ModelChoice { model: "GLM-5.4".into(), tokens: 132_000_000, calls: 1_900, active_days: 11, harnesses: 1, cost_usd: Some(140.0) },
    ];
    page
}

pub fn overview(range: Range) -> OverviewPage {
    let n = match range {
        Range::D7 => 8,
        Range::D30 => 31,
        Range::D90 => 91,
        Range::Y1 | Range::All => 150,
    };
    let sources = ["claude_code", "codex", "wackcode", "zcode", "antigravity"];
    let weights = [1.0, 0.55, 0.35, 0.22, 0.12];
    let mut days = Vec::with_capacity(n);
    let mut per_source = vec![0i64; sources.len()];
    for i in 0..n {
        let t = i as f64;
        let date = jiff::civil::date(2026, 7, 20)
            .checked_add(jiff::Span::new().days(i as i64 + (150 - n as i64)))
            .unwrap();
        let weekend = matches!(date.weekday(), jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday);
        let by_source: Vec<i64> = weights
            .iter()
            .enumerate()
            .map(|(k, w)| {
                let wave = 0.55 + 0.45 * ((t * 0.21 + k as f64 * 1.7).sin() * 0.6 + (t * 0.057 + k as f64).cos() * 0.4);
                let ramp = 0.4 + 0.6 * (t / n as f64);
                let quiet = if weekend { 0.45 } else { 1.0 };
                (9.0e6 * w * wave.max(0.05) * ramp * quiet) as i64
            })
            .collect();
        for (k, v) in by_source.iter().enumerate() {
            per_source[k] += v;
        }
        days.push(DayPoint { date: date.to_string(), total: by_source.iter().sum(), by_source });
    }
    let total: i64 = per_source.iter().sum();
    let share = |v: i64| v as f64 / total as f64;
    let models = [
        ("claude-opus-5", "Claude", 0.38),
        ("gpt-6.2-sol", "GPT", 0.21),
        ("claude-sonnet-5", "Claude", 0.14),
        ("gemini-3.7-pro", "Gemini", 0.09),
        ("glm-5.3", "GLM", 0.05),
    ];
    let mut work = [[0i64; 24]; 7];
    for (d, row) in work.iter_mut().enumerate() {
        for (h, cell) in row.iter_mut().enumerate() {
            let evening = (-((h as f64 - 21.5).powi(2)) / 6.0).exp();
            let afternoon = 0.55 * (-((h as f64 - 14.0).powi(2)) / 8.0).exp();
            let weekend = if d >= 5 { 0.5 } else { 1.0 };
            *cell = ((evening + afternoon) * weekend * 4.0e7) as i64;
        }
    }
    OverviewPage {
        range,
        total_tokens: total,
        cost_usd: Some(total as f64 * 2.1e-6),
        requests: total / 21_000,
        cache_served: 0.68,
        current_streak: 23,
        sources: sources
            .iter()
            .zip(&per_source)
            .map(|(s, v)| SourceShare { source: s.to_string(), tokens: *v, share: share(*v) })
            .collect(),
        days,
        top_models: models
            .iter()
            .map(|(m, f, sh)| ModelShare {
                model: m.to_string(),
                family: f,
                tokens: (total as f64 * sh) as i64,
                share: *sh,
            })
            .collect(),
        work,
        busiest: Some(Busiest { start_hour: 21, hours: 3, weekend: false }),
    }
}

/// Names for the fixture's models: real families, so colours are brand colours.
const NAMED: [&str; 24] = [
    "claude-opus-5-5",
    "gpt-6.3-astra",
    "claude-fable-5-2",
    "gemini-4-argon",
    "deepseek-v4-pro",
    "GLM-5.3-Flash",
    "gpt-6.2-sol",
    "grok-4.7",
    "claude-sonnet-5-5",
    "kimi-k3",
    "qwen-4-coder",
    "gemini-4-neon",
    "deepseek-v4.1-flash",
    "swe-2-1",
    "claude-haiku-5",
    "minimax-m3",
    "devstral-3",
    "mimo-v3",
    "gpt-6.1-luna",
    "GLM-5.3",
    "gemini-3.8-flash",
    "muse-ember-1.1",
    "claude-opus-4-6",
    "codex-mini-3",
];

fn fixture_name(i: usize) -> String {
    match NAMED.get(i) {
        Some(n) => n.to_string(),
        None => {
            let stem = NAMED[i % NAMED.len()];
            format!("{stem}-{}", 2024 + i / NAMED.len())
        }
    }
}

fn harnesses_for(i: usize, tokens: i64) -> Vec<(String, i64)> {
    let all = ["claude_code", "codex", "wackcode", "antigravity", "opencode", "zcode"];
    let n = 1 + (i * 7 + 3) % 3;
    let weights = [0.62, 0.27, 0.11];
    let mut out: Vec<(String, i64)> =
        (0..n).map(|k| (all[(i + k * 2) % all.len()].to_string(), (tokens as f64 * weights[k]) as i64)).collect();
    let used: i64 = out.iter().map(|h| h.1).sum();
    out[0].1 += tokens - used;
    out
}

/// A deterministic Models page: 100 models, so the table scrolls.
pub fn models(range: Range) -> ModelsPage {
    let scale = match range {
        Range::D7 => 0.05,
        Range::D30 => 0.2,
        Range::D90 => 0.5,
        Range::Y1 | Range::All => 1.0,
    };
    let rows: Vec<ModelRow> = (0..100)
        .map(|i| {
            let tokens = ((4_200_000_000.0 / (1.0 + i as f64 * 0.55).powf(1.6)) * scale) as i64 + 1_000;
            // Some cheap models make a lot of calls, some dear ones few.
            let calls = (tokens / (9_000 + ((i * 3_457) % 31_000) as i64)).max(1);
            let rate = [15.0, 4.0, 9.0, 1.2, 0.6, 0.3, 2.5, 3.0][i % 8];
            let cost = (i % 11 != 10).then(|| tokens as f64 / 1e6 * rate * 0.18);
            // A rhythm a model might have: busy stretches and quiet ones,
            // some models long gone quiet.
            let mut trend = [0i64; TREND_DAYS];
            for (d, t) in trend.iter_mut().enumerate() {
                let wave = (d as f64 * 0.21 + i as f64).sin() + (d as f64 * 0.83 + i as f64 * 1.7).sin() * 0.6;
                let quiet = i % 4 == 3 && d < 60 || i % 9 == 8 && d > 40 || (d * 7 + i) % 11 == 0;
                *t = if wave < -0.2 || quiet { 0 } else { ((tokens as f64 / 200.0) * (wave + 0.3)) as i64 };
            }
            let model = fixture_name(i);
            ModelRow {
                family: family_for(&model),
                logo: for_model(&model),
                weights: fixture_weights(&model),
                harnesses: harnesses_for(i, tokens),
                active_days: ((140.0 * scale.max(0.06)) as i64 - i as i64 / 2).max(1),
                model,
                tokens,
                calls,
                cost_usd: cost,
                trend,
            }
        })
        .collect();
    let ev = |kind, model: &str, other: Option<&str>, rank, date: &str, tokens, tenure| FeedEvent {
        kind,
        model: model.to_string(),
        other: other.map(String::from),
        rank,
        date: date.to_string(),
        tokens,
        tenure_days: tenure,
    };
    let feed = vec![
        FeedItem::Group {
            model: "gpt-6.3-astra".into(),
            date: "2026-12-15".into(),
            passes: vec![
                ev(FeedKind::Overtake, "gpt-6.3-astra", Some("claude-fable-5-2"), Some(2), "2026-12-15", 41_200_000, None),
                ev(FeedKind::Overtake, "gpt-6.3-astra", Some("gemini-4-argon"), Some(3), "2026-12-15", 18_900_000, None),
                ev(FeedKind::Overtake, "gpt-6.3-astra", Some("deepseek-v4-pro"), Some(4), "2026-12-15", 6_100_000, None),
            ],
        },
        FeedItem::One(ev(FeedKind::Record, "claude-opus-5-5", None, None, "2026-12-14", 182_000_000, None)),
        FeedItem::One(ev(FeedKind::Promotion, "GLM-5.3-Flash", Some("grok-4.7"), Some(6), "2026-12-11", 96_400_000, None)),
        FeedItem::One(ev(FeedKind::Demotion, "grok-4.7", Some("GLM-5.3-Flash"), None, "2026-12-11", 88_000_000, Some(41))),
        FeedItem::One(ev(FeedKind::Debut, "deepseek-v4-pro", None, Some(5), "2026-12-08", 120_500_000, None)),
        FeedItem::One(ev(FeedKind::Overtake, "claude-fable-5-2", Some("gemini-4-argon"), Some(3), "2026-12-04", 2_300_000, None)),
        FeedItem::One(ev(FeedKind::FirstSeen, "kimi-k3", None, None, "2026-12-02", 840_000, None)),
        FeedItem::One(ev(FeedKind::Record, "gpt-6.3-astra", None, None, "2026-11-28", 97_000_000, None)),
    ];
    let group = |weights: Option<Weights>, days: f64| {
        let takes = |model: &str| weights.is_none() || fixture_weights(model) == weights;
        let among = |e: &FeedEvent| takes(&e.model) && e.other.as_deref().is_none_or(takes);
        let rows = || rows.iter().filter(|r| takes(&r.model));
        Group {
            tokens: rows().map(|r| r.tokens).sum(),
            cost_usd: Some(rows().filter_map(|r| r.cost_usd).sum()),
            calls: rows().map(|r| r.calls).sum(),
            active_days: (days * scale.max(0.06)) as i64,
            feed: feed
                .iter()
                .filter(|item| match item {
                    FeedItem::One(e) => among(e),
                    FeedItem::Group { passes, .. } => passes.iter().all(among),
                })
                .cloned()
                .collect(),
        }
    };
    let (all, open, closed) = (group(None, 140.0), group(Some(Weights::Open), 96.0), group(Some(Weights::Closed), 131.0));
    ModelsPage { range, rows, all, open, closed }
}

/// Open or closed by family, near enough for a fixture, with one family nobody
/// can place.
fn fixture_weights(model: &str) -> Option<Weights> {
    match family_for(model) {
        "Claude" | "GPT" | "Gemini" | "Grok" | "SWE" | "Meta" => Some(Weights::Closed),
        "Qwen" => None,
        _ => Some(Weights::Open),
    }
}

/// Deterministic families, built from the same fixture models the Models page
/// draws. Not every measure reconciles down to the last call, but shapes,
/// colours and ranges match what the real snapshots provide.
pub fn families(range: Range) -> FamiliesPage {
    use std::collections::BTreeMap;
    let n = match range { Range::D7 => 7, Range::D30 => 30, Range::D90 => 90, Range::Y1 | Range::All => 90 };
    let dates: Vec<String> = (0..n).map(|i| fixture_date(n - 1 - i)).collect();
    let base = models(range);
    let mut groups: BTreeMap<String, Vec<ModelRow>> = BTreeMap::new();
    for row in base.rows {
        groups.entry(row.family.to_string()).or_default().push(row);
    }
    let mut order: Vec<String> = groups.keys().cloned().collect();
    order.sort_by(|a, b| {
        let ta: i64 = groups[a].iter().map(|r| r.tokens).sum();
        let tb: i64 = groups[b].iter().map(|r| r.tokens).sum();
        (a == "Other").cmp(&(b == "Other")).then(tb.cmp(&ta)).then_with(|| a.cmp(b))
    });
    let ranks: std::collections::HashMap<String, usize> = order.into_iter().enumerate().map(|(i, f)| (f, i)).collect();
    let rows = groups.into_iter().map(|(family, models)| {
        let mut total_days: Vec<FamilyDay> = dates
            .iter()
            .map(|d| FamilyDay { date: d.clone(), tokens: 0, calls: 0, cost_usd: None, models: Vec::new() })
            .collect();
        let model_rows: Vec<FamilyModel> = models
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let take = r.trend.len().saturating_sub(n);
                let mut days = Vec::new();
                for (day_i, date) in dates.iter().enumerate() {
                    let t = r.trend.get(take + day_i).copied().unwrap_or(0);
                    let calls = if t > 0 { (t / 90_000).max(1) } else { 0 };
                    let cost = r.cost_usd.map(|c| if r.tokens > 0 { c * t as f64 / r.tokens as f64 } else { 0.0 });
                    if t > 0 {
                        total_days[day_i].tokens += t;
                        total_days[day_i].calls += calls;
                        if let Some(c) = cost {
                            total_days[day_i].cost_usd = Some(total_days[day_i].cost_usd.unwrap_or(0.0) + c);
                        }
                        total_days[day_i].models.push(FamilyDayModel { model: r.model.clone(), tokens: t, calls, cost_usd: cost });
                    }
                    days.push(FamilyModelDay { date: date.clone(), tokens: t, calls, cost_usd: cost });
                }
                let now = fixture_ts(0, 14, 0);
                FamilyModel {
                    model: r.model.clone(),
                    tokens: r.tokens,
                    calls: r.calls,
                    cost_usd: r.cost_usd,
                    active_days: r.active_days,
                    first_ts: Some(now - (90 + i as i64 * 4) * 86_400_000),
                    last_ts: Some(now - i as i64 * 86_400_000),
                    harnesses: r
                        .harnesses
                        .into_iter()
                        .map(|(source, tokens)| FamilyHarness { source, tokens, calls: (tokens / 50_000).max(1), cost_usd: Some(tokens as f64 / 1e6 * 1.2) })
                        .collect(),
                    days,
                }
            })
            .collect();
        for d in &mut total_days {
            d.models.sort_by_key(|m| std::cmp::Reverse(m.tokens));
        }
        let tokens: i64 = model_rows.iter().map(|m| m.tokens).sum();
        let calls: i64 = model_rows.iter().map(|m| m.calls).sum();
        let cost: Option<f64> = model_rows.iter().fold(None, |a, m| match (a, m.cost_usd) {
            (Some(x), Some(y)) => Some(x + y),
            (None, Some(y)) => Some(y),
            (x, _) => x,
        });
        let first = model_rows.iter().filter_map(|m| m.last_ts).min().and_then(|_| dates.first().cloned());
        FamilyRow {
            is_other: family == "Other",
            color_rank: ranks.get(&family).copied().unwrap_or(0),
            tokens,
            calls,
            cost_usd: cost,
            first_date: first.or_else(|| dates.first().cloned()),
            models: model_rows,
            days: total_days,
            family,
        }
    }).collect::<Vec<_>>();
    let tokens = rows.iter().map(|r| r.tokens).sum();
    let calls = rows.iter().map(|r| r.calls).sum();
    let cost_usd = rows.iter().fold(None, |a, r| match (a, r.cost_usd) {
        (Some(x), Some(y)) => Some(x + y),
        (None, Some(y)) => Some(y),
        (x, _) => x,
    });
    FamiliesPage { range, rows, tokens, calls, cost_usd, active_days: n as i64 * 2 / 3 }
}

/// A deterministic card for the fixture's leading family.
pub fn family_card_for(range: Range) -> FamilyCard {
    let page = families(range);
    let row = page.rows.iter().find(|r| !r.is_other).unwrap().clone();
    let models = row.models;
    let now = fixture_ts(0, 14, 0);
    let projects: Vec<FamilyProject> = (0..20)
        .map(|i| {
            let name = ["TokenTrail", "wackcode", "wackchatter", "rune-playground", "dotfiles", "notes"][i % 6];
            let path = format!("/Users/me/dev/{}{}", name, if i < 6 { String::new() } else { format!("/{i}") });
            FamilyProject {
                project: path,
                tokens: 900_000_000 / (i as i64 + 1),
                calls: 80 - i as i64,
                cost_usd: Some(300.0 / (i as f64 + 1.0)),
                last_ts: Some(now - i as i64 * 86_400_000),
                mostly: models.get(i % models.len()).map(|m| m.model.clone()),
                paint: ProjectPaint { pin: None, slot: Some(i) },
            }
        })
        .collect();
    let mut harnesses: Vec<FamilyHarness> = Vec::new();
    for m in &models {
        for h in &m.harnesses {
            if let Some(existing) = harnesses.iter_mut().find(|x| x.source == h.source) {
                existing.tokens += h.tokens;
                existing.calls += h.calls;
                existing.cost_usd = Some(existing.cost_usd.unwrap_or(0.0) + h.cost_usd.unwrap_or(0.0));
            } else {
                harnesses.push(h.clone());
            }
        }
    }
    harnesses.sort_by_key(|h| std::cmp::Reverse(h.tokens));
    let peak = row.days.iter().enumerate().max_by_key(|(_, d)| d.tokens).map(|(i, d)| (d.date.clone(), d.tokens, i));
    let handovers = vec![Handover {
        date: row.days.iter().rev().nth(18).map(|d| d.date.clone()).unwrap_or_default(),
        model: models.iter().max_by_key(|m| m.tokens).map(|m| m.model.clone()).unwrap_or_default(),
    }];
    let model_starts = models
        .iter()
        .map(|m| FamilyModelStart {
            model: m.model.clone(),
            first_date: m.days.iter().find(|d| d.tokens > 0).map(|d| d.date.clone()),
        })
        .collect();
    FamilyCard {
        family: row.family.clone(),
        is_other: row.is_other,
        color_rank: row.color_rank,
        range,
        tokens: row.tokens,
        calls: row.calls,
        sessions: (row.calls / 4).max(1),
        cost_usd: row.cost_usd,
        active_days: (page.active_days * 2 / 3).max(1),
        current_streak: 15,
        longest_streak: 65,
        share: if page.tokens > 0 { row.tokens as f64 / page.tokens as f64 } else { 0.0 },
        first_ts: Some(now - 140 * 86_400_000),
        last_ts: Some(now),
        peak_day: peak.as_ref().map(|p| p.0.clone()),
        peak_day_tokens: peak.as_ref().map(|p| p.1).unwrap_or(0),
        handovers: handovers.clone(),
        auto_handovers: handovers,
        manual_handovers: Vec::new(),
        handovers_manual: false,
        model_starts,
        days: row.days.clone(),
        models,
        harnesses,
        projects,
        project_pins: Vec::new(),
        achievements: vec![
            Achievement { kind: "peak_day".into(), tier: None, title: "Peak Day".into(), value: "599M tokens".into(), earned_ts: Some(now - 10 * 86_400_000) },
            Achievement { kind: "longest_streak".into(), tier: None, title: "Longest Streak".into(), value: "65 days in a row".into(), earned_ts: Some(now - 40 * 86_400_000) },
            Achievement { kind: "multi_harness".into(), tier: None, title: "Multi-Harness".into(), value: "Used in 6 harnesses".into(), earned_ts: Some(now - 80 * 86_400_000) },
        ],
    }
}

/// A deterministic card for the fixture's top model.
pub fn model_card_for(range: Range) -> ModelCard {
    let n = match range {
        Range::D7 => 7,
        Range::D30 => 30,
        Range::D90 => 90,
        Range::Y1 | Range::All => 160,
    };
    let start = jiff::civil::date(2026, 12, 17).checked_sub(jiff::Span::new().days(n as i64 - 1)).unwrap();
    let days: Vec<CardDay> = (0..n)
        .map(|i| {
            let date = start.checked_add(jiff::Span::new().days(i as i64)).unwrap();
            let weekend = matches!(date.weekday(), jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday);
            let t = i as f64;
            let wave = 0.55 + 0.35 * (t / 9.0).sin() + 0.25 * (t / 3.3).cos() + t / n as f64 * 0.5;
            let tokens = if i % 23 == 5 { 0 } else { (28_000_000.0 * wave.max(0.05) * if weekend { 0.4 } else { 1.0 }) as i64 };
            CardDay { date: date.to_string(), tokens, calls: tokens / 21_000, cost_usd: Some(tokens as f64 / 1e6 * 2.7) }
        })
        .collect();
    let peak = days.iter().enumerate().max_by_key(|(_, d)| d.tokens).map(|(i, _)| i);
    let tokens: i64 = days.iter().map(|d| d.tokens).sum();
    let calls = days.iter().map(|d| d.calls).sum();
    let cost = days.iter().filter_map(|d| d.cost_usd).sum::<f64>();
    let harnesses = harnesses_for(0, tokens)
        .into_iter()
        .map(|(source, t)| CardHarness { source, tokens: t, calls: t / 21_000, cost_usd: Some(t as f64 / 1e6 * 2.7) })
        .collect();
    let names = [
        "TokenTrail", "wackcode", "WackChatter", "gpui-sandbox", "homelab", "scripts", "nvim-config", "blog", "api-gateway",
        "raytracer", "dotfiles", "notes", "rune-playground", "advent-2026", "photo-sorter",
    ];
    let mut left = tokens;
    let projects: Vec<CardProject> = (0..60)
        .map(|i| {
            let t = if i == 59 { left.max(0) } else { (left as f64 * 0.32) as i64 };
            left -= t;
            let name = match names.get(i) {
                Some(n) => format!("/Users/me/Documents/GitHub/{n}"),
                None => format!("/Users/me/code/experiment-{i:02}"),
            };
            CardProject {
                project: name,
                tokens: t,
                calls: t / 21_000,
                cost_usd: Some(t as f64 / 1e6 * 2.7),
                last_ts: Some(1_797_516_120_000 - (i as i64 * 7 % 40) * 86_400_000),
                paint: if i == 1 {
                    ProjectPaint { pin: Some("#ff1f6f".into()), slot: None }
                } else {
                    ProjectPaint { pin: None, slot: Some(i.saturating_sub(1)) }
                },
            }
        })
        .collect();
    let ach = |kind: &str, tier: Option<&str>, title: &str, value: &str, ts: Option<i64>| Achievement {
        kind: kind.into(),
        tier: tier.map(String::from),
        title: title.into(),
        value: value.into(),
        earned_ts: ts,
    };
    ModelCard {
        model: "claude-opus-5-5".into(),
        family: "Claude",
        logo: for_model("claude-opus-5-5"),
        range,
        tokens,
        input_tokens: tokens / 9,
        output_tokens: tokens / 14,
        reasoning_tokens: tokens / 40,
        cache_read_tokens: tokens - tokens / 9 - tokens / 14 - tokens / 12,
        cache_write_tokens: tokens / 12,
        calls,
        sessions: calls / 38,
        cost_usd: Some(cost),
        active_days: days.iter().filter(|d| d.tokens > 0).count() as i64,
        current_streak: 12,
        longest_streak: 31,
        share: 0.384,
        first_ts: Some(1_783_000_000_000),
        last_ts: Some(1_797_516_120_000),
        days,
        peak,
        big6_days: 118,
        in_big6: true,
        harnesses,
        projects,
        project_pins: vec!["#ff1f6f".into()],
        achievements: vec![
            ach("peak_day", None, "Peak Day", "182M tokens", Some(1_797_000_000_000)),
            ach("longest_streak", None, "Longest Streak", "31 days in a row", Some(1_795_000_000_000)),
            ach("multi_harness", None, "Multi-Harness", "used in 3 harnesses", None),
            ach("family_champion", None, "Family Champion", "top model in claude", None),
            ach("token_milestone", Some("100m"), "100M Tokens", "100M tokens", Some(1_784_000_000_000)),
            ach("token_milestone", Some("1b"), "1B Tokens", "1B tokens", Some(1_789_000_000_000)),
            ach("big_spender", Some("1k"), "$1K Spent", "$1,000 spent", Some(1_792_000_000_000)),
            ach("project_explorer", None, "Project Explorer", "used in 60 projects", None),
        ],
    }
}

/// The fixture's last day, as the mockups have it.
const LAST_DAY: (i16, i8, i8) = (2026, 12, 17);
/// Days of history the Projects fixtures hold.
const PROJECT_DAYS: usize = 120;

fn fixture_date(back: usize) -> String {
    jiff::civil::date(LAST_DAY.0, LAST_DAY.1, LAST_DAY.2).checked_sub(jiff::Span::new().days(back as i64)).unwrap().to_string()
}

/// A deterministic pseudo-random stream (the mockups' own generator).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0 * 16807 % 2_147_483_647;
        (self.0 - 1) as f64 / 2_147_483_646.0
    }
}

/// One fixture project: its folder, tags, how busy it is, its first and
/// last day (index into the fixture's days), and how its models split.
struct Def {
    name: String,
    path: String,
    tags: Vec<&'static str>,
    weight: f64,
    start: usize,
    last: usize,
    models: Vec<(&'static str, f64)>,
}

/// A named project, as the mockup lists them: name, folder, tags, weight,
/// first day, last day, models.
type Named = (&'static str, &'static str, Vec<&'static str>, f64, usize, usize, Vec<(&'static str, f64)>);

fn project_defs() -> Vec<Def> {
    #[rustfmt::skip]
    let named: Vec<Named> = vec![
        ("TokenTrail", "/Users/me/Documents/GitHub/TokenTrail", vec!["tauri", "svelte", "rust"], 1.0, 0, 119, vec![("claude-opus-5-5", 0.55), ("gpt-6.3-astra", 0.25), ("claude-fable-5-2", 0.2)]),
        ("WackChatter", "/Users/me/Documents/GitHub/WackChatter", vec!["tauri", "react"], 0.8, 0, 119, vec![("claude-fable-5-2", 0.5), ("claude-opus-5-5", 0.3), ("deepseek-v4-pro", 0.2)]),
        ("wackcode", "/Users/me/Documents/GitHub/wackcode", vec!["rust", "tauri", "react"], 0.75, 0, 119, vec![("gpt-6.3-astra", 0.45), ("claude-opus-5-5", 0.35), ("glm-5.3-flash", 0.2)]),
        ("TokenTrail2", "/Users/me/Documents/GitHub/TokenTrail2", vec!["rust", "rune"], 0.8, 96, 119, vec![("claude-opus-5-5", 0.6), ("gpt-6.3-astra", 0.4)]),
        ("rune-playground", "/Users/me/dev/rune-playground", vec!["rust", "rune"], 0.45, 40, 118, vec![("gemini-4-argon", 0.5), ("claude-opus-5-5", 0.5)]),
        ("dotfiles", "/Users/me/.dotfiles", vec!["shell", "nix"], 0.22, 0, 117, vec![("deepseek-v4-pro", 0.5), ("claude-haiku-5-5", 0.5)]),
        ("site", "/Users/me/Documents/GitHub/site", vec!["astro", "typescript"], 0.3, 0, 112, vec![("gpt-6.3-astra", 0.4), ("kimi-k3.1-pro", 0.35), ("claude-sonnet-5-5", 0.25)]),
        ("zed-extensions", "/Users/me/dev/zed-extensions", vec!["rust", "wasm"], 0.25, 20, 109, vec![("claude-fable-5-2", 1.0)]),
        ("notes", "/Users/me/notes", vec!["markdown"], 0.2, 0, 119, vec![("glm-5.3-flash", 0.5), ("gemini-4-argon", 0.3), ("grok-4.7", 0.2)]),
        ("homelab", "/Users/me/dev/homelab", vec!["docker", "nix"], 0.2, 10, 104, vec![("claude-sonnet-5-5", 0.6), ("deepseek-v4-pro", 0.4)]),
        ("gpui-sandbox", "/Users/me/dev/gpui-sandbox", vec!["rust"], 0.22, 30, 88, vec![("claude-opus-5-5", 1.0)]),
        ("api-gateway", "/Users/me/work/api-gateway", vec!["go", "docker"], 0.3, 0, 80, vec![("gpt-6.2-sol", 0.7), ("claude-sonnet-5-5", 0.3)]),
        ("raytracer", "/Users/me/dev/raytracer", vec!["rust"], 0.15, 50, 95, vec![("gpt-6.3-astra", 0.5), ("claude-opus-5-5", 0.5)]),
        ("ml-notebooks", "/Users/me/dev/ml-notebooks", vec!["python"], 0.18, 5, 100, vec![("gemini-4-argon", 0.7), ("gpt-6.2-sol", 0.3)]),
        ("wasm-game", "/Users/me/dev/wasm-game", vec!["rust", "wasm"], 0.14, 60, 110, vec![("claude-opus-5-5", 0.6), ("kimi-k3.1-pro", 0.4)]),
        ("cli-utils", "/Users/me/dev/cli-utils", vec!["rust"], 0.1, 0, 116, vec![("claude-haiku-5-5", 0.6), ("deepseek-v4-pro", 0.4)]),
        ("budget-app", "/Users/me/dev/budget-app", vec!["sveltekit", "typescript"], 0.12, 25, 70, vec![("claude-sonnet-5-5", 1.0)]),
        ("chess-engine", "/Users/me/dev/chess-engine", vec!["c++"], 0.1, 45, 90, vec![("gpt-6.2-sol", 0.6), ("grok-4.7", 0.4)]),
        ("discord-bot", "/Users/me/dev/discord-bot", vec!["python"], 0.08, 0, 60, vec![("deepseek-v4-pro", 1.0)]),
        ("portfolio", "/Users/me/Documents/GitHub/portfolio", vec!["astro"], 0.07, 15, 64, vec![("claude-sonnet-5-5", 1.0)]),
        ("sqlite-viz", "/Users/me/dev/sqlite-viz", vec!["svelte", "rust"], 0.11, 72, 115, vec![("claude-fable-5-2", 0.5), ("gpt-6.3-astra", 0.5)]),
        ("markdown-parser", "/Users/me/dev/markdown-parser", vec!["zig"], 0.06, 35, 75, vec![("claude-opus-5-5", 1.0)]),
        ("shader-toy", "/Users/me/dev/shader-toy", vec!["c"], 0.06, 80, 112, vec![("gemini-4-argon", 1.0)]),
        ("advent-2026", "/Users/me/dev/advent-2026", vec!["python", "rust"], 0.16, 104, 119, vec![("claude-opus-5-5", 0.5), ("gpt-6.3-astra", 0.5)]),
        ("rss-reader", "/Users/me/dev/rss-reader", vec!["go"], 0.05, 20, 58, vec![("kimi-k3.1-pro", 1.0)]),
        ("typing-game", "/Users/me/dev/typing-game", vec!["solid", "typescript"], 0.05, 55, 85, vec![("claude-haiku-5-5", 1.0)]),
        ("music-tagger", "/Users/me/dev/music-tagger", vec!["python"], 0.05, 72, 99, vec![("glm-5.3-flash", 1.0)]),
        ("k8s-lab", "/Users/me/work/k8s-lab", vec!["go", "docker"], 0.07, 0, 45, vec![("gpt-6.2-sol", 1.0)]),
        ("invoice-tool", "/Users/me/work/invoice-tool", vec!["next.js", "typescript"], 0.08, 10, 63, vec![("claude-sonnet-5-5", 0.5), ("gpt-6.2-sol", 0.5)]),
        ("voxel-engine", "/Users/me/dev/voxel-engine", vec!["rust", "wasm"], 0.09, 85, 118, vec![("claude-opus-5-5", 0.7), ("gemini-4-argon", 0.3)]),
        ("pomodoro", "/Users/me/dev/pomodoro", vec!["swift"], 0.04, 30, 50, vec![("claude-haiku-5-5", 1.0)]),
        ("blog", "/Users/me/Documents/GitHub/blog", vec!["astro", "markdown"], 0.05, 0, 108, vec![("glm-5.3-flash", 0.5), ("claude-haiku-5-5", 0.5)]),
        ("emoji-picker", "/Users/me/dev/emoji-picker", vec!["tauri", "svelte"], 0.04, 90, 105, vec![("kimi-k3.1-pro", 1.0)]),
        ("leetcode", "/Users/me/dev/leetcode", vec!["python"], 0.03, 0, 119, vec![("deepseek-v4-pro", 1.0)]),
        ("unknown", "unknown", vec![], 0.18, 0, 119, vec![("claude-opus-5-5", 0.4), ("gpt-6.3-astra", 0.3), ("claude-haiku-5-5", 0.3)]),
    ];
    let mut defs: Vec<Def> = named
        .into_iter()
        .map(|(name, path, tags, weight, start, last, models)| Def { name: name.into(), path: path.into(), tags, weight, start, last, models })
        .collect();
    // The long tail: small one-off experiments, so the table scrolls at real scale.
    let models = ["claude-sonnet-5-5", "gpt-6.3-astra", "deepseek-v4-pro", "claude-haiku-5-5", "glm-5.3-flash"];
    for i in 0..85 {
        let start = (i * 37) % 110;
        defs.push(Def {
            name: format!("experiment-{i:02}"),
            path: format!("/Users/me/code/experiment-{i:02}"),
            tags: if i % 4 == 0 { vec!["python"] } else if i % 5 == 0 { vec!["rust"] } else { vec![] },
            weight: 0.012 + (i % 7) as f64 * 0.004,
            start,
            last: (start + 2 + i % 9).min(PROJECT_DAYS - 1),
            models: vec![(models[i % models.len()], 1.0)],
        });
    }
    defs
}

/// Each project's tokens a day over the fixture's days, oldest first, with
/// a quiet week every project shares.
fn project_daily(defs: &[Def]) -> Vec<Vec<i64>> {
    let mut rng = Lcg(777);
    let (q0, q1) = (66, 71);
    defs.iter()
        .map(|p| {
            let phase = rng.next() * 6.0;
            let active = (0.3 + p.weight * 0.85).min(0.95);
            (0..PROJECT_DAYS)
                .map(|d| {
                    if d < p.start || d > p.last || (q0..=q1).contains(&d) {
                        return 0;
                    }
                    let date: jiff::civil::Date = fixture_date(PROJECT_DAYS - 1 - d).parse().unwrap();
                    let weekend = matches!(date.weekday(), jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday);
                    let burst = (0.65 + 0.6 * (d as f64 / 10.0 + phase).sin()).max(0.12);
                    let on = d == p.last || d == p.start || rng.next() < active * (0.6 + 0.4 * burst);
                    if !on {
                        return 0;
                    }
                    let m = 7.0 * p.weight * (0.45 + 0.55 * d as f64 / (PROJECT_DAYS - 1) as f64)
                        * if weekend { 0.55 } else { 1.0 }
                        * burst
                        * (0.5 + rng.next());
                    (m * 1e6 * 4.0) as i64
                })
                .collect()
        })
        .collect()
}

fn range_days(range: Range) -> usize {
    match range {
        Range::D7 => 7,
        Range::D30 => 30,
        Range::D90 => 90,
        Range::Y1 | Range::All => PROJECT_DAYS,
    }
}

fn pin_for(name: &str) -> Option<String> {
    match name {
        "TokenTrail" => Some("#ff4d00".into()),
        "WackChatter" => Some("#c8e600".into()),
        "wackcode" => Some("#00c2c2".into()),
        "dotfiles" => Some("#7c5cff".into()),
        _ => None,
    }
}

const TOKENS_PER_CALL: i64 = 36_000;
const PRICE_PER_M: f64 = 2.4;
/// 14:02 on the fixture's last day, UTC.
const FIXTURE_NOW: i64 = 1_797_516_120_000;

fn day_ms(d: usize) -> i64 {
    FIXTURE_NOW - (PROJECT_DAYS - 1 - d) as i64 * 86_400_000
}

/// A deterministic Projects page: 120 projects, four of them pinned, with
/// stacks, an unknown and a quiet week.
pub fn projects(range: Range) -> ProjectsPage {
    let defs = project_defs();
    let daily = project_daily(&defs);
    let first = PROJECT_DAYS - range_days(range);
    let mut order: Vec<usize> = (0..defs.len()).filter(|&i| daily[i][first..].iter().any(|&v| v > 0)).collect();
    let total = |i: usize| daily[i][first..].iter().sum::<i64>();
    order.sort_by_key(|&i| std::cmp::Reverse(total(i)));
    let ranked: Vec<String> = order.iter().map(|&i| defs[i].path.clone()).collect();
    let names = project_names(&ranked);
    let mut slot = 0;
    let rows: Vec<ProjectRow> = order
        .iter()
        .zip(names)
        .map(|(&i, name)| {
            let p = &defs[i];
            let tokens = total(i);
            let pin = pin_for(&p.name);
            let auto = (pin.is_none() && p.path != "unknown").then(|| {
                slot += 1;
                slot - 1
            });
            let last = (first..PROJECT_DAYS).rev().find(|&d| daily[i][d] > 0).unwrap_or(first);
            let calls = tokens / TOKENS_PER_CALL;
            ProjectRow {
                project: p.path.clone(),
                name,
                tokens,
                calls,
                sessions: (calls / (5 + i as i64 % 6)).max(1),
                cost_usd: Some(tokens as f64 / 1e6 * PRICE_PER_M * (0.6 + (i % 5) as f64 * 0.2)),
                first_seen: Some(day_ms(p.start) - 3 * 3_600_000),
                last_ts: Some(day_ms(last) - (i as i64 % 5) * 3_600_000),
                paint: ProjectPaint { pin, slot: auto },
                stack: p.tags.iter().map(|t| t.to_string()).collect(),
                models: p.models.iter().map(|(m, share)| (m.to_string(), (tokens as f64 * share) as i64)).collect(),
            }
        })
        .collect();
    let mut pins: Vec<String> = rows.iter().filter_map(|r| r.paint.pin.clone()).collect();
    pins.sort();
    let days = (first..PROJECT_DAYS)
        .map(|d| {
            let mut parts: Vec<(u32, i64)> =
                order.iter().enumerate().filter(|(_, i)| daily[**i][d] > 0).map(|(row, i)| (row as u32, daily[*i][d])).collect();
            parts.sort_by_key(|p| std::cmp::Reverse(p.1));
            ProjectDay { date: fixture_date(PROJECT_DAYS - 1 - d), total: parts.iter().map(|p| p.1).sum(), parts }
        })
        .collect();
    ProjectsPage { range, rows, days, pins }
}

/// A deterministic card for `project` (TokenTrail's by default, or
/// 'unknown'), with a few hundred sessions.
pub fn project_card_for(project: &str, range: Range) -> ProjectCard {
    let defs = project_defs();
    let daily = project_daily(&defs);
    let i = defs.iter().position(|d| d.path == project || d.name == project).unwrap_or(0);
    let p = &defs[i];
    let first = PROJECT_DAYS - range_days(range);
    let span_from = if range == Range::All { first.max(p.start) } else { first };
    let days: Vec<CardDay> = (span_from..PROJECT_DAYS)
        .map(|d| {
            let tokens = daily[i][d];
            CardDay {
                date: fixture_date(PROJECT_DAYS - 1 - d),
                tokens,
                calls: tokens / TOKENS_PER_CALL,
                cost_usd: (tokens > 0).then(|| tokens as f64 / 1e6 * PRICE_PER_M),
            }
        })
        .collect();
    let day_models: Vec<Vec<(String, i64)>> = days
        .iter()
        .enumerate()
        .map(|(k, day)| {
            if day.tokens == 0 {
                return Vec::new();
            }
            // The split drifts a little day to day.
            let mut split: Vec<(String, i64)> = p
                .models
                .iter()
                .enumerate()
                .map(|(j, (m, s))| (m.to_string(), (day.tokens as f64 * s * (1.0 + 0.3 * ((k + j * 3) as f64).sin())) as i64))
                .collect();
            let sum: i64 = split.iter().map(|x| x.1).sum();
            split[0].1 += day.tokens - sum;
            split.sort_by_key(|p| std::cmp::Reverse(p.1));
            split
        })
        .collect();
    let tokens: i64 = days.iter().map(|d| d.tokens).sum();
    let calls: i64 = days.iter().map(|d| d.calls).sum();
    let cost: f64 = days.iter().filter_map(|d| d.cost_usd).sum();
    let models: Vec<CardModel> = p
        .models
        .iter()
        .map(|(m, s)| {
            let t = (tokens as f64 * s) as i64;
            CardModel {
                model: m.to_string(),
                family: family_for(m),
                tokens: t,
                calls: t / TOKENS_PER_CALL,
                cost_usd: Some(t as f64 / 1e6 * PRICE_PER_M),
                first_ts: Some(day_ms(span_from.max(p.start))),
                last_ts: Some(day_ms(p.last)),
            }
        })
        .collect();
    let harnesses = harnesses_for(i, tokens)
        .into_iter()
        .map(|(source, t)| project_card::CardHarness {
            source,
            tokens: t,
            calls: t / TOKENS_PER_CALL,
            sessions: (t / TOKENS_PER_CALL / 9).max(1),
            cost_usd: Some(t as f64 / 1e6 * PRICE_PER_M),
        })
        .collect();
    let sources = ["claude_code", "codex", "wackcode", "antigravity"];
    let mut session_list: Vec<CardSession> = Vec::new();
    for (k, day) in days.iter().enumerate().rev() {
        let n = (day.calls / 30) as usize;
        for j in 0..n.min(4) {
            let t = day.tokens / n.max(1) as i64;
            let start = day_ms(span_from + k) - (j as i64 * 3 + 1) * 3_600_000 - (k as i64 * 7 % 50) * 60_000;
            let mins = 8 + (k * 13 + j * 29) % 170;
            session_list.push(CardSession {
                id: format!("{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}", 0x5f3a_0000 + k * 31 + j, k * 7 % 65_536, j, k % 4096, k * 1_000_003 + j),
                source: sources[(k + j) % sources.len()].into(),
                models: p.models.iter().take(1 + (k + j) % 2).map(|(m, _)| m.to_string()).collect(),
                calls: t / TOKENS_PER_CALL,
                tokens: t,
                cost_usd: Some(t as f64 / 1e6 * PRICE_PER_M),
                first_ts: start,
                last_ts: start + mins as i64 * 60_000,
            });
        }
    }
    let unknown = p.path == "unknown";
    let peak = peak_day(&days);
    let active_days = days.iter().filter(|d| d.tokens > 0).count() as i64;
    let all = projects(range);
    let row = all.rows.iter().find(|r| r.project == p.path);
    ProjectCard {
        project: p.path.clone(),
        name: row.map(|r| r.name.clone()).unwrap_or_else(|| p.name.clone()),
        range,
        tokens,
        calls,
        sessions: session_list.len() as i64,
        cost_usd: Some(cost),
        active_days,
        current_streak: 6,
        longest_streak: 24,
        share: tokens as f64 / all.rows.iter().map(|r| r.tokens).sum::<i64>().max(1) as f64,
        first_ts: Some(day_ms(p.start) - 5 * 3_600_000),
        last_ts: Some(FIXTURE_NOW - 4 * 60_000),
        days,
        day_models,
        peak,
        models,
        harnesses,
        session_list,
        exists: !unknown,
        also: if unknown { vec![] } else { vec![format!("{}/app", p.path), format!("{}/crates/core", p.path)] },
        paint: row.map(|r| r.paint.clone()).unwrap_or_default(),
        pins: all.pins.clone(),
        stack: p.tags.iter().map(|t| t.to_string()).collect(),
        known_tags: vec![
            ("rust".into(), 14),
            ("python".into(), 26),
            ("tauri".into(), 5),
            ("typescript".into(), 4),
            ("go".into(), 3),
            ("docker".into(), 3),
            ("astro".into(), 3),
            ("svelte".into(), 3),
            ("wasm".into(), 3),
        ],
    }
}

/// Days of history the Trends fixture holds (the mockup's fourteen months).
const HISTORY_DAYS: i64 = 420;

/// The Trends mockup's models: name, first day, the day it starts fading
/// (0: still in use), how busy, est. $ per million, and its harnesses.
type TrendModel = (&'static str, i64, i64, f64, f64, &'static [(&'static str, f64)]);
const TREND_MODELS: [TrendModel; 20] = [
    ("gpt-6-sol", 0, 60, 0.9, 0.15, &[("codex", 1.0)]),
    ("claude-sonnet-5", 0, 140, 1.0, 0.14, &[("claude_code", 0.8), ("wackchatter", 0.2)]),
    ("gemini-3.7-flash", 0, 110, 0.35, 0.02, &[("gemini", 1.0)]),
    ("kimi-k2.7-code", 10, 170, 0.3, 0.05, &[("opencode", 1.0)]),
    ("gpt-6.1-sol", 55, 190, 1.0, 0.15, &[("codex", 0.85), ("devin", 0.15)]),
    ("claude-fable-5-1", 70, 260, 0.8, 0.12, &[("claude_code", 0.6), ("wackchatter", 0.4)]),
    ("deepseek-v4-flash", 90, 230, 0.3, 0.02, &[("opencode", 0.5), ("deepseek_harness", 0.5)]),
    ("gemini-3.8-flash", 105, 300, 0.4, 0.02, &[("gemini", 0.6), ("antigravity", 0.4)]),
    ("claude-opus-5-5", 135, 0, 1.6, 0.34, &[("claude_code", 0.75), ("opencode", 0.1), ("wackcode", 0.15)]),
    ("claude-sonnet-5-5", 150, 0, 0.6, 0.14, &[("claude_code", 0.7), ("zcode", 0.3)]),
    ("kimi-k3", 170, 330, 0.3, 0.06, &[("opencode", 1.0)]),
    ("gpt-6.2-sol", 185, 345, 1.0, 0.15, &[("codex", 0.9), ("wackcode", 0.1)]),
    ("claude-haiku-5-5", 200, 0, 0.15, 0.03, &[("claude_code", 0.5), ("wackchatter", 0.5)]),
    ("deepseek-v4-pro", 230, 0, 0.35, 0.04, &[("opencode", 0.6), ("deepseek_harness", 0.4)]),
    ("claude-fable-5-2", 255, 0, 0.8, 0.12, &[("claude_code", 0.5), ("wackchatter", 0.5)]),
    ("gemini-4-argon", 290, 0, 0.45, 0.11, &[("gemini", 0.5), ("antigravity", 0.5)]),
    ("glm-5.3-flash", 300, 0, 0.2, 0.02, &[("zcode", 1.0)]),
    ("kimi-k3.1-pro", 330, 0, 0.2, 0.06, &[("opencode", 1.0)]),
    ("gpt-6.3-astra", 335, 0, 1.3, 0.19, &[("codex", 0.85), ("wackcode", 0.15)]),
    ("grok-4.7", 370, 0, 0.12, 0.16, &[("opencode", 1.0)]),
];

/// The Trends mockup's history, drawn the way its generator draws it (the
/// same stream, so the seats change hands as they do there): models fade in
/// over ten days, fade out from their last day, grow with the whole and
/// halve at weekends.
pub fn trend_history() -> History {
    let mut rng = Lcg(4242);
    let mut names: Vec<String> = TREND_MODELS.iter().map(|m| m.0.to_string()).collect();
    names.sort();
    let mut models: std::collections::BTreeMap<String, Vec<(usize, i64)>> = Default::default();
    let mut harnesses: std::collections::BTreeMap<String, Vec<(String, i64, f64)>> = Default::default();
    let n = HISTORY_DAYS;
    for &(name, start, fade, level, rate, via) in &TREND_MODELS {
        let phase = rng.next() * 6.0;
        let id = names.iter().position(|x| x == name).unwrap();
        for d in 0..n {
            let date = fixture_date((n - 1 - d) as usize);
            let weekday = date.parse::<jiff::civil::Date>().unwrap().weekday().to_sunday_zero_offset();
            let week = if weekday == 0 || weekday == 6 { 0.5 } else { 1.0 };
            let growth = 0.35 + 0.65 * d as f64 / (n - 1) as f64;
            let mut life = if d < start { 0.0 } else { ((d - start + 1) as f64 / 10.0).min(1.0) };
            if fade > 0 && d > fade {
                life *= (-((d - fade) as f64) / 14.0).exp();
            }
            if life < 0.01 {
                life = 0.0;
            }
            let v = 14.0 * level * growth * week * life * (0.55 + 0.9 * rng.next()) * (1.0 + 0.3 * (d as f64 / 9.0 + phase).sin());
            let tokens = (v * 1e6) as i64;
            if tokens <= 0 {
                continue;
            }
            models.entry(date.clone()).or_default().push((id, tokens));
            let day = harnesses.entry(date).or_default();
            for &(source, part) in via {
                let t = (tokens as f64 * part) as i64;
                let usd = v * part * rate;
                match day.iter_mut().find(|x| x.0 == source) {
                    Some(x) => {
                        x.1 += t;
                        x.2 += usd;
                    }
                    None => day.push((source.to_string(), t, usd)),
                }
            }
        }
    }
    for rows in models.values_mut() {
        rows.sort();
    }
    History { names, models, harnesses }
}

pub fn trends(range: Range) -> TrendsPage {
    TrendsPage::build(&trend_history(), &fixture_date(0), range)
}

fn fixture_ts(back: usize, hour: u32, minute: u32) -> i64 {
    format!("{}T{hour:02}:{minute:02}:00Z", fixture_date(back))
        .parse::<jiff::Timestamp>()
        .map(|t| t.as_millisecond())
        .unwrap_or(0)
}

/// A lively all-time Activity fixture: six model families, five big peak
/// days in the recent window, an eight-hour sitting, and night usage.
pub fn activity() -> ActivityPage {
    let mut rng = Lcg(4242);
    let n = 180usize;
    let models = [
        ("claude-opus-5", "claude_code", 1.0, 0.34),
        ("gpt-6.2-sol", "codex", 1.1, 0.18),
        ("gemini-3.7-pro", "antigravity", 0.5, 0.09),
        ("deepseek-v4-pro", "opencode", 0.4, 0.05),
        ("kimi-k3", "wackcode", 0.35, 0.06),
        ("grok-4.7", "opencode", 0.2, 0.08),
    ];
    let mut days = Vec::new();
    for d in 0..n {
        let back = n - 1 - d;
        // A quiet week, a single day off and a few other gaps keep the
        // streaks and active-day figures realistic.
        if (45..=50).contains(&back) || back == 13 || back == 96 {
            continue;
        }
        let date = fixture_date(back);
        let weekday = date.parse::<jiff::civil::Date>().unwrap().weekday().to_monday_zero_offset();
        let weekend = if weekday >= 5 { 0.55 } else { 1.0 };
        let growth = 0.4 + 0.6 * d as f64 / (n - 1) as f64;
        for (name, source, level, rate) in models {
            let phase = (name.len() as f64) + d as f64 * 0.11;
            let wave = 0.7 + 0.5 * ((d as f64 / 9.0 + phase).sin() * 0.5 + (d as f64 / 23.0 + phase).cos() * 0.5);
            let tokens = (18.0 * level * growth * weekend * wave * (0.6 + 0.8 * rng.next()) * 1e6) as i64;
            if tokens <= 0 {
                continue;
            }
            let calls = (tokens / 42_000).max(1);
            days.push(DayCell {
                date: date.clone(),
                model: name.into(),
                source: source.into(),
                tokens,
                calls,
                cost_usd: Some(tokens as f64 / 1e6 * rate),
            });
        }
    }
    // Five recent spike days and three older ones, each one model's big day.
    for (back, model, millions) in [
        (3, 0, 412.0),
        (9, 1, 395.0),
        (16, 2, 441.0),
        (23, 3, 360.0),
        (27, 4, 345.0),
        (52, 5, 368.0),
        (74, 0, 340.0),
        (121, 1, 355.0),
        (168, 2, 330.0),
    ] {
        let (name, source, _, rate) = models[model];
        days.push(DayCell {
            date: fixture_date(back),
            model: name.into(),
            source: source.into(),
            tokens: (millions * 1e6) as i64,
            calls: (millions as i64 * 24).max(1),
            cost_usd: Some(millions * rate),
        });
    }

    let mut sessions = Vec::new();
    for (start_h, start_m, end_h, end_m, calls) in [
        (9, 0, 9, 30, 2),
        (10, 10, 10, 50, 3),
        (12, 15, 13, 0, 2),
        (14, 30, 15, 20, 2),
        (16, 40, 17, 30, 2),
    ] {
        sessions.push(SessionInterval {
            source: "claude_code".into(),
            session_id: "fixture-long".into(),
            project: Some("/w/tokentrail".into()),
            start_ms: fixture_ts(55, start_h, start_m),
            end_ms: fixture_ts(55, end_h, end_m),
            calls,
        });
    }
    sessions.push(SessionInterval {
        source: "codex".into(),
        session_id: "fixture-short".into(),
        project: Some("/w/wackchatter".into()),
        start_ms: fixture_ts(12, 14, 0),
        end_ms: fixture_ts(12, 15, 10),
        calls: 4,
    });

    let mut hours = Vec::new();
    for d in 0..n {
        let back = n - 1 - d;
        if (45..=50).contains(&back) || back == 13 || back == 96 {
            continue;
        }
        for hour in 0..24u32 {
            let night = !(6..22).contains(&hour);
            let weight = if night { 1.35 } else if (9..=18).contains(&hour) { 1.0 } else { 0.5 };
            let tokens = (weight * (0.6 + 0.7 * rng.next()) * 1.7e6) as i64;
            let mut latest = fixture_ts(back, hour, 0) + 20 * 60_000 + (rng.next() * 30.0) as i64 * 60_000;
            if back == 2 && hour == 4 {
                latest = fixture_ts(back, hour, 47);
            }
            hours.push(HourBucket { hour_ms: fixture_ts(back, hour, 0), tokens, latest_ms: latest });
        }
    }

    let mut project_names = std::collections::HashMap::new();
    project_names.insert("/w/tokentrail".into(), "tokentrail".into());
    project_names.insert("/w/wackchatter".into(), "wackchatter".into());
    ActivityPage::build(
        &ActivityHistory { days, sessions, hours, project_names },
        &fixture_date(0),
        &jiff::tz::TimeZone::UTC,
    )
}

/// The dev database's WackCode page.
pub fn live_wackcode(range: Range) -> Option<WackCodePage> {
    tt_core::pages::wackcode::wackcode_page(&live_store()?, range).ok()
}

const WACK_PURPOSES: [(&str, f64); 9] = [
    ("code", 0.52),
    ("chat", 0.14),
    ("subagent", 0.11),
    ("compaction", 0.07),
    ("title", 0.04),
    ("branch_summary", 0.04),
    ("goal_verification", 0.04),
    ("commit_message", 0.02),
    ("step_summary", 0.02),
];

/// A lively deterministic WackCode page in the mockup's shape: 120 days, a
/// folded idle stretch, all nine purposes, and enough chats to scroll.
pub fn wackcode() -> WackCodePage {
    let mut rng = Lcg(9001);
    let n = 120usize;
    let mut days: Vec<WackCodeDay> = Vec::with_capacity(n);
    let mut purpose_totals = vec![0i64; WACK_PURPOSES.len()];
    for d in 0..n {
        let date = fixture_date(n - 1 - d);
        if (68..=74).contains(&d) {
            days.push(WackCodeDay { date, tokens: 0, calls: 0, by_purpose: vec![0; WACK_PURPOSES.len()] });
            continue;
        }
        let date_parsed = date.parse::<jiff::civil::Date>().unwrap();
        let weekday = date_parsed.weekday().to_monday_zero_offset();
        let week = if weekday >= 5 { 0.55 } else { 1.0 };
        let growth = 0.5 + 0.5 * d as f64 / (n - 1) as f64;
        let total = ((0.65e6 + rng.next() * rng.next() * 4.5e6) * growth * week) as i64;
        let noise: Vec<f64> = WACK_PURPOSES.iter().map(|_| 0.65 + 0.7 * rng.next()).collect();
        let weighted: f64 = WACK_PURPOSES.iter().zip(&noise).map(|(p, x)| p.1 * x).sum();
        let mut by_purpose = Vec::with_capacity(WACK_PURPOSES.len());
        for (i, p) in WACK_PURPOSES.iter().enumerate() {
            let v = if i == 0 {
                0
            } else {
                ((total as f64) * (p.1 * noise[i] / weighted)) as i64
            };
            by_purpose.push(v);
        }
        // Make the parts add up to the day's total, with the rounding in code.
        let others: i64 = by_purpose.iter().skip(1).sum();
        by_purpose[0] = (total - others).max(0);
        let day_total: i64 = by_purpose.iter().sum();
        for (i, v) in by_purpose.iter().enumerate() {
            purpose_totals[i] += *v;
        }
        let calls = (day_total / 34_000).max(1);
        days.push(WackCodeDay { date, tokens: day_total, calls, by_purpose });
    }
    let total_tokens: i64 = purpose_totals.iter().sum();
    let active_days = days.iter().filter(|d| d.calls > 0).count() as i64;
    let calls = days.iter().map(|d| d.calls).sum::<i64>();
    let failed = (calls / 50).max(1);
    let cancelled = (calls / 90).max(1);
    let completed = (calls - failed - cancelled).max(0);
    let subagent_tokens = purpose_totals[2];
    let subagent_calls = (subagent_tokens / 31_000).max(1);
    let cost_usd = Some(total_tokens as f64 / 1_000_000.0 * 0.42);
    let purposes: Vec<WackCodeShare> = WACK_PURPOSES
        .iter()
        .zip(purpose_totals.iter())
        .map(|((name, _), tokens)| {
            WackCodeShare { name: (*name).to_string(), tokens: *tokens, calls: (*tokens / 34_000).max(1) }
        })
        .collect();

    let models = {
        let defs = [
            ("claude opus 5.5", 0.32),
            ("gpt 6.3 astra", 0.24),
            ("deepseek v4 pro", 0.16),
            ("kimi k3.1 pro", 0.11),
            ("glm 5.3 flash", 0.09),
            ("gpt 6.2 sol", 0.05),
            ("claude haiku 5.5", 0.03),
        ];
        defs.iter()
            .map(|(name, share)| {
                let tokens = (total_tokens as f64 * share) as i64;
                WackCodeShare { name: (*name).to_string(), tokens, calls: (tokens / 34_000).max(1) }
            })
            .collect()
    };
    let modes = vec![
        WackCodeShare { name: "code".into(), tokens: total_tokens * 86 / 100, calls: calls * 86 / 100 },
        WackCodeShare { name: "chat".into(), tokens: total_tokens - total_tokens * 86 / 100, calls: calls - calls * 86 / 100 },
    ];
    let providers = [
        ("openai", 0.35),
        ("anthropic", 0.32),
        ("z.ai", 0.14),
        ("deepseek", 0.11),
        ("openrouter", 0.08),
    ]
    .iter()
    .map(|(name, share)| {
        let tokens = (total_tokens as f64 * share) as i64;
        WackCodeShare { name: (*name).to_string(), tokens, calls: (tokens / 34_000).max(1) }
    })
    .collect();
    let project_defs = [
        ("/Users/me/dev/wackcode", "wackcode", 0.42),
        ("/Users/me/dev/TokenTrail", "TokenTrail", 0.24),
        ("/Users/me/dev/GitHub/WackChatter", "WackChatter", 0.12),
        ("/Users/me/dev/tokentrail-2", "tokentrail-2", 0.10),
        ("/Users/me/dev/site", "site", 0.06),
        ("unknown", "unknown", 0.06),
    ];
    let projects: Vec<WackCodeProject> = project_defs
        .iter()
        .enumerate()
        .map(|(i, (project, label, share))| {
            let tokens = (total_tokens as f64 * share) as i64;
            WackCodeProject {
                project: (*project).to_string(),
                label: (*label).to_string(),
                tokens,
                calls: (tokens / 34_000).max(1),
                paint: ProjectPaint {
                    pin: None,
                    slot: if *project == "unknown" { None } else { Some(i) },
                },
            }
        })
        .collect();

    let mut chat_rows = Vec::new();
    for i in 0..18usize {
        let back = (i * 5 + (rng.next() * 3.0) as usize).min(118);
        let hour = 8 + (rng.next() * 14.0) as u32;
        let minute = (rng.next() * 60.0) as u32;
        let session: String = (0..16).map(|_| format!("{:x}", (rng.next() * 16.0) as u32)).collect();
        let pi = match rng.next() {
            x if x < 0.42 => 0,
            x if x < 0.66 => 1,
            x if x < 0.78 => 2,
            x if x < 0.88 => 3,
            x if x < 0.94 => 4,
            _ => 5,
        };
        let (project, project_label, paint) = (
            projects[pi].project.clone(),
            projects[pi].label.clone(),
            projects[pi].paint.clone(),
        );
        let mode = if i % 7 == 0 { "chat" } else { "code" }.to_string();
        let main_models = ["claude opus 5.5", "gpt 6.3 astra", "deepseek v4 pro", "kimi k3.1 pro", "glm 5.3 flash"];
        let first_model = main_models[i % main_models.len()].to_string();
        let second = main_models[(i + 2) % main_models.len()].to_string();
        let models = if i % 4 == 0 { vec![first_model, second] } else { vec![first_model] };
        let call_count = if i == 0 { 64 } else { 4 + (rng.next() * 28.0) as i64 };
        let subagents = if mode == "code" && rng.next() < 0.5 { 1 + (rng.next() * 4.0) as i64 } else { 0 };
        let tokens = call_count * (18_000 + (rng.next() * 60_000.0) as i64);
        let failed = if rng.next() < 0.2 { 1 } else { 0 };
        let cancelled = if rng.next() < 0.12 { 1 } else { 0 };
        let completed = (call_count - failed - cancelled).max(0);
        let first_ts = fixture_ts(back, hour, minute);
        let span = 2 + (rng.next() * rng.next() * 150.0) as i64;
        chat_rows.push(WackCodeChat {
            session_id: session,
            project,
            project_label,
            project_paint: paint,
            models,
            calls: call_count,
            subagents,
            tokens,
            cost_usd: Some(tokens as f64 / 1_000_000.0 * 0.42),
            completed,
            failed,
            cancelled,
            first_ts,
            last_ts: first_ts + span * 60_000,
            mode,
        });
    }
    chat_rows.sort_by(|a, b| b.last_ts.cmp(&a.last_ts).then_with(|| b.session_id.cmp(&a.session_id)));

    WackCodePage {
        range: Range::All,
        has_history: true,
        total_tokens,
        cost_usd,
        calls,
        chats: chat_rows.len() as i64,
        active_days,
        completed,
        failed,
        cancelled,
        subagent_tokens,
        subagent_calls,
        purposes,
        days,
        models,
        modes,
        providers,
        projects,
        project_pins: Vec::new(),
        chat_rows,
    }
}

/// Calls for one fixture chat's expanded timeline, including a long first
/// chat so the sixty-call fold has something to hide.
pub fn wackcode_calls_for(c: &WackCodeChat) -> Vec<WackCodeCall> {
    let n = c.calls.max(1) as usize;
    let start = c.first_ts;
    let end = c.last_ts.max(start + n as i64 * 60_000);
    let step = ((end - start) / n as i64).max(1_000);
    let main = if c.mode == "chat" { "chat" } else { "code" };
    let mut out = Vec::with_capacity(n);
    let mut bad = 0usize;
    for i in 0..n {
        let purpose = match (i % 13, c.mode.as_str()) {
            (0, _) => "title",
            (6, "code") => "subagent",
            (9, _) => "compaction",
            (11, _) => "commit_message",
            _ => main,
        };
        let is_bad = bad < (c.failed + c.cancelled) as usize && i + 1 == n - bad;
        let outcome = if is_bad {
            let o = if bad < c.failed as usize { "failed" } else { "cancelled" };
            bad += 1;
            o
        } else {
            "completed"
        };
        let subagent_id = if purpose == "subagent" {
            Some(format!("child-{:02}", i % (c.subagents.max(1) as usize) + 1))
        } else {
            None
        };
        out.push(WackCodeCall {
            ts: start + i as i64 * step,
            purpose: purpose.to_string(),
            subagent_id,
            model: c.models.get(i % c.models.len().max(1)).cloned().unwrap_or_else(|| "claude opus 5.5".into()),
            outcome: outcome.to_string(),
            tokens: (c.tokens as f64 / n as f64 * (0.6 + 0.8 * ((i * 7) % 10) as f64 / 10.0)) as i64,
            duration_ms: 1_000 + (i as i64 % 17) * 1_500,
        });
    }
    out
}


// ---------------------------------------------------------------------------
// WackChatter

/// The dev database and current WackChatter library, for `live-wackchatter`.
pub fn live_wackchatter(range: Range) -> Option<(WackChatterLibrary, WackChatterRange)> {
    let home = dirs::home_dir()?;
    let lib = tt_core::pages::wackchatter::wackchatter_library(&home).ok()?;
    let store = live_store()?;
    let page = tt_core::pages::wackchatter::wackchatter_range(&store, &home, range).ok()?;
    Some((lib, page))
}

const WC_CHARS: [(&str, u32, usize); 24] = [
    ("Seraphine Vale", 0xe0566f, 420), ("Captain Ito", 0x3d8eff, 380), ("Mara Quill", 0xc9a45c, 210),
    ("The Archivist", 0x8a6cff, 300), ("Nyx", 0x45c7bd, 220), ("Bram Holloway", 0xd9894a, 410),
    ("Juniper", 0x7fcf6a, 160), ("Ezra Kade", 0xa9b4c8, 120), ("Lady Ashgrove", 0xc75fb8, 340),
    ("Pip", 0xf2c94c, 270), ("Dr. Okonkwo", 0x4fb3a1, 90), ("Wren", 0x9fb4ff, 60),
    ("Old Tom", 0xa08a6e, 420), ("Vesper", 0xff7aa8, 40), ("Corvin Black", 0x7d8aa0, 360),
    ("Saoirse", 0x5fd08a, 200), ("Hollis", 0xe3b07a, 390), ("Kestrel", 0x7aa6c2, 150),
    ("Madame Lune", 0xb48cff, 240), ("Tamsin Rook", 0xd96a8f, 80), ("Ilya", 0x8fc0e8, 320),
    ("Fen", 0x9bc46b, 130), ("Oriel", 0xe6c46e, 25), ("Grey Warden", 0x9a9a9a, 420),
];

const WC_FEATURES: [(&str, f64); 9] = [
    ("chat", 1.0), ("summary", 0.09), ("memory", 0.06), ("recap", 0.03), ("arena", 0.04),
    ("impersonate", 0.015), ("cocreator", 0.02), ("persona", 0.01), ("groupDirector", 0.012),
];

/// A deterministic WackChatter library and range in the mockup's shape:
/// 24 characters, a year of months and days, and all known features.
pub fn wackchatter() -> (WackChatterLibrary, WackChatterRange) {
    let mut rng = Lcg(5150);
    let ids: Vec<String> = WC_CHARS.iter().map(|(name, _, _)| format!("{name}.png")).collect();
    let characters: Vec<WackCharacter> = WC_CHARS
        .iter()
        .enumerate()
        .map(|(i, (name, color, _span))| WackCharacter {
            id: ids[i].clone(),
            name: (*name).to_string(),
            color: *color,
            first_chat: Some(1_790_000_000_000 + i as i64 * 86_400_000 * 3),
            total_replies: (3200 - i as i64 * 90).max(10),
            has_portrait: false,
            portrait_version: 0,
        })
        .collect();
    let top_character = Some(ids[0].clone());
    let habits = WackHabits {
        user_messages: 12_480,
        replies: 12_460,
        swipes: 15_230,
        avg_user_chars: 182.0,
        avg_reply_chars: 1240.0,
        longest_reply_chars: 9812,
        rerolls: 2770,
        rerolled_replies: 2866,
        reasoning_swipes: 4721,
        branched_chats: 47,
        deleted_chats: 12,
        co_creator_sessions: 9,
        longest_chat_messages: 1204,
    };
    let lib = WackChatterLibrary {
        state: WackLibraryState::Ready,
        id: "fixture-library".into(),
        name: "main library".into(),
        since: Some(1_790_000_000_000),
        characters,
        top_character,
        habits,
        has_messages: true,
    };

    let days_n = 420usize;
    let mut days = Vec::with_capacity(days_n);
    let mut features: Vec<WackFeature> = WC_FEATURES
        .iter()
        .map(|(name, _)| WackFeature { name: (*name).to_string(), tokens: 0, estimated: 0, calls: 0 })
        .collect();
    let mut quiet_runs = 0usize;
    for d in 0..days_n {
        let date = fixture_date(days_n - 1 - d);
        if (140..=146).contains(&d) {
            days.push(WackFeatureDay { date, tokens: 0, estimated: 0, cost_usd: None, by_feature: vec![0; features.len()] });
            continue;
        }
        if rng.next() < if d % 7 == 0 || d % 7 == 6 { 0.12 } else { 0.16 } {
            quiet_runs += 1;
            if quiet_runs < 2 {
                days.push(WackFeatureDay { date, tokens: 0, estimated: 0, cost_usd: None, by_feature: vec![0; features.len()] });
                continue;
            }
        }
        quiet_runs = 0;
        let growth = 0.55 + 0.45 * d as f64 / (days_n - 1) as f64;
        let total = ((0.8e6 + rng.next() * rng.next() * 7.5e6) * growth) as i64;
        let mut by = Vec::with_capacity(features.len());
        let mut others = 0i64;
        for (i, (_, share)) in WC_FEATURES.iter().enumerate() {
            let burst = if *share < 0.05 { 0.6 + rng.next() * 2.6 } else { 0.7 + rng.next() * 0.6 };
            let v = if i == 0 { 0 } else { (total as f64 * share * burst) as i64 };
            if i > 0 {
                others += v;
            }
            by.push(v);
        }
        by[0] = (total - others).max(0);
        let day_total: i64 = by.iter().sum();
        for (i, f) in features.iter_mut().enumerate() {
            f.tokens += by[i];
            f.calls += (by[i] / 9000).max(if by[i] > 0 { 1 } else { 0 });
        }
        days.push(WackFeatureDay {
            date,
            tokens: day_total,
            estimated: if d < 95 { day_total / 25 } else { day_total / 200 },
            cost_usd: Some(day_total as f64 / 1_000_000.0 * 0.94),
            by_feature: by,
        });
    }
    let estimated: i64 = days.iter().map(|d| d.estimated).sum();
    let tokens: i64 = features.iter().map(|f| f.tokens).sum();
    let generations: i64 = features.iter().map(|f| f.calls).sum();
    let cost = Some(tokens as f64 / 1_000_000.0 * 0.94);

    let cast: Vec<WackCastActivity> = WC_CHARS
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let mut spark = [0i64; 12];
            for slot in &mut spark {
                *slot = ((3200 - i as i64 * 90).max(10) / 12 + (rng.next() * 120.0) as i64).max(0);
            }
            WackCastActivity {
                character_id: ids[i].clone(),
                replies: (3200 - i as i64 * 90).max(10),
                chats: (24 - i as i64 / 3).max(1),
                spark,
            }
        })
        .collect();

    type BucketDef = (&'static str, &'static str, i64, bool, bool, Option<i64>);
    let bucket_defs: [BucketDef; 14] = [
        ("2025-11-01", "2025-11-30", 12_400, false, false, None),
        ("2025-12-01", "2025-12-31", 14_100, false, false, None),
        ("2026-01-01", "2026-01-31", 17_800, false, false, None),
        ("2026-02-01", "2026-02-28", 16_200, false, false, None),
        ("2026-03-01", "2026-03-31", 18_900, false, false, None),
        ("2026-04-01", "2026-04-30", 19_400, false, false, None),
        ("2026-05-01", "2026-05-31", 21_800, false, false, None),
        ("2026-06-01", "2026-06-30", 23_100, false, false, None),
        ("2026-07-01", "2026-07-31", 25_500, false, false, None),
        ("2026-08-01", "2026-08-31", 24_900, false, false, None),
        ("2026-09-01", "2026-09-30", 28_700, false, false, None),
        ("2026-10-01", "2026-10-31", 27_300, false, false, None),
        ("2026-11-01", "2026-11-30", 31_200, false, false, None),
        ("2026-12-01", "2026-12-17", 18_600, true, true, Some(32_200)),
    ];
    let items: Vec<WackBucket> = bucket_defs
        .iter()
        .enumerate()
        .map(|(i, (start, end, messages, partial, current, pace))| {
            let top = vec![
                (ids[i % ids.len()].clone(), messages / 2),
                (ids[(i + 3) % ids.len()].clone(), messages / 4),
                (ids[(i + 7) % ids.len()].clone(), messages / 8),
            ];
            WackBucket {
                start: (*start).into(),
                end: (*end).into(),
                messages: *messages,
                top,
                partial: *partial,
                current: *current,
                pace: *pace,
            }
        })
        .collect();
    let buckets = WackBuckets { unit: BucketUnit::Month, items, best: Some(12) };

    let models = vec![
        WackModelRow { model: "claude-sonnet-5.5".into(), swipes: 6400, kept: 5248, timed_swipes: 6000, total_ms: 17_400_000.0, timed_tokens: 384_000 },
        WackModelRow { model: "deepseek-v4-pro".into(), swipes: 3100, kept: 2294, timed_swipes: 3000, total_ms: 12_300_000.0, timed_tokens: 126_300 },
        WackModelRow { model: "kimi-k3.1-pro".into(), swipes: 2800, kept: 1932, timed_swipes: 2600, total_ms: 9_360_000.0, timed_tokens: 121_900 },
        WackModelRow { model: "gemini-4-argon".into(), swipes: 1700, kept: 1207, timed_swipes: 1600, total_ms: 3_840_000.0, timed_tokens: 115_200 },
        WackModelRow { model: "claude-opus-5.5".into(), swipes: 1000, kept: 880, timed_swipes: 950, total_ms: 4_940_000.0, timed_tokens: 37_050 },
        WackModelRow { model: "grok-4.7".into(), swipes: 700, kept: 406, timed_swipes: 650, total_ms: 2_015_000.0, timed_tokens: 41_600 },
    ];
    let swipes: i64 = models.iter().map(|m| m.swipes).sum();
    let when_hp = [5.0, 3.0, 1.5, 0.6, 0.2, 0.1, 0.1, 0.2, 0.4, 0.6, 0.8, 1.0, 1.2, 1.3, 1.4, 1.6, 2.0, 2.6, 3.4, 4.6, 6.0, 7.5, 8.6, 8.0];
    let hsum: f64 = when_hp.iter().sum();
    let dated = 28_000.0;
    let hours: [i64; 24] = std::array::from_fn(|h| (dated * when_hp[h] / hsum).round() as i64);
    let weekdays = [2400, 3900, 3100, 5200, 4300, 6100, 3000];
    let night: i64 = (0..6).chain(22..24).map(|h| hours[h]).sum();
    let when = WackWhen {
        hours,
        weekdays,
        peak_hour: Some(22),
        best_weekday: Some(3),
        night_share: night as f64 / dated,
        current_streak: 12,
        longest_streak: 47,
        active_days: 320,
        range_days: 420,
        busiest_day: Some((fixture_date(9), 812)),
        dated_messages: dated as i64,
    };
    let page = WackChatterRange {
        range: Range::All,
        library_id: "fixture-library".into(),
        has_messages: true,
        has_usage: true,
        tokens,
        estimated_tokens: estimated,
        generations,
        cost_usd: cost,
        messages: 24_940,
        user_messages: 12_480,
        replies: 12_460,
        swipes,
        chats: 52,
        groups: 3,
        cast,
        buckets,
        features,
        days,
        outcomes: WackOutcomes { completed: (generations as f64 * 0.971) as i64, cancelled: (generations as f64 * 0.021) as i64, failed: (generations as f64 * 0.008) as i64 },
        models,
        when,
    };
    (lib, page)
}

/// A card for the fixture library's `i`th character: the page's figures, cut
/// down to one of them.
pub fn character_card_for(i: usize, range: Range) -> CharacterCard {
    let (lib, page) = wackchatter();
    let mut rng = Lcg(77 + i as u64);
    let who = &page.cast[i];
    let len = match range {
        Range::All => 160,
        r => r.days() as usize,
    };
    let days: Vec<CardDay> = (0..len)
        .map(|d| {
            let idle = (60..75).contains(&d) || rng.next() < 0.25;
            let calls = if idle { 0 } else { (4.0 + rng.next() * rng.next() * 70.0) as i64 };
            let tokens = calls * 31_000;
            CardDay { date: fixture_date(len - 1 - d), tokens, calls, cost_usd: (calls > 0).then_some(tokens as f64 / 1e6 * 0.94) }
        })
        .collect();
    let replies: i64 = days.iter().map(|d| d.calls).sum();
    let part = |n: i64| n * replies / page.replies;
    let features: Vec<WackFeature> = page
        .features
        .iter()
        .take(4)
        .map(|f| WackFeature { name: f.name.clone(), tokens: part(f.tokens), estimated: 0, calls: part(f.calls) })
        .collect();
    let tokens = features.iter().map(|f| f.tokens).sum();
    CharacterCard {
        character: who.character_id.clone(),
        range,
        rank: Some(i + 1),
        cast: page.cast.len(),
        share: 0.083,
        replies,
        user_messages: replies - 14,
        chats: who.chats,
        groups: 2,
        longest_chat: 412,
        tokens,
        estimated_tokens: 0,
        cost_usd: Some(tokens as f64 / 1e6 * 0.94),
        peak: days.iter().enumerate().max_by_key(|(_, d)| d.calls).map(|(i, _)| i),
        days,
        last_ts: Some(1_797_430_000_000),
        when: page.when,
        habits: WackHabits { user_messages: replies - 14, replies, rerolled_replies: replies / 5, rerolls: replies / 3, swipes: replies * 4 / 3, reasoning_swipes: replies / 2, ..lib.habits },
        models: page.models,
        personas: [("Wren Calloway", 0.7), ("Wren Calloway · winter coat", 0.22), ("No persona", 0.08)]
            .map(|(name, part)| CardPersona { name: name.into(), messages: (replies as f64 * part) as i64 })
            .into(),
        features,
    }
}

/// The current library's card for a character, for `live-character`.
pub fn live_character(character: &str, range: Range) -> Option<CharacterCard> {
    character_card(&live_store()?, &dirs::home_dir()?, character, range).ok()
}

// ── settings ────────────────────────────────────────────────────────────

/// The Settings mockup's data: shown as | million tokens | first and last
/// used, days ago | raw name, harnesses, share of tokens ; …
const SETTINGS_MODELS: &str = "\
claude-opus-5-5|12400|25|0|claude-opus-5-5 cc,wc 92;claude-opus-5.5 wc 4;devin/claude-opus-5-5 dv 2;claude-opus-5-5-high dv 1.4;claude-opus-5-5-medium dv .6\n\
claude-opus-5|9100|148|22|claude-opus-5 cc,wc 95;claude-opus-5-high dv 3;claude-opus-5-medium dv 2\n\
deepseek-v4.1-flash-1017|3600|64|2|deepseek-v4.1-flash:1017 wc 48;deepseek-v4.1-flash:1017-cloud wc 30;DeepSeek-V4.1-Flash-1017 wk 12;deepseek-v4-1-flash-1017 dv 6;deepseek-ai/DeepSeek-V4.1-Flash-1017 wc 4\n\
GLM-5.3|5200|110|1|glm-5.3 zc,cc 71;glm-5.3:cloud wc,oc 26;zai-glm-5-3 dv 3\n\
gpt-5.6-sol|4800|120|31|gpt-5.6-sol cx,wc 100\n\
gpt-6.1-sol|3900|58|8|gpt-6.1-sol cx,wc 100\n\
swe-2|3100|90|14|swe-2 dv 40;swe-2-max dv 34;swe-2-high dv 20;devin/swe-2 wc 6\n\
gemini-4-neon|2700|12|0|gemini-4-neon-xhigh ag 62;gemini-4-neon wc 34;devin/gemini-4-neon dv 4\n\
deepseek-v4.1-flash-1214|700|5|0|deepseek-v4.1-flash:1214 wc 100\n\
gemini-4-hydrogen|2100|34|1|gemini-4-hydrogen-xhigh ag 55;gemini-4-hydrogen wc 30;gemini-4-hydrogen-tiered-high ag 15\n\
deepseek-v4.1-flash|1200|101|40|deepseek-v4.1-flash:cloud wc,oc 52;deepseek-v4.1-flash dh,wc 33;deepseek/deepseek-v4.1-flash wk 7;deepseek-v4-1-flash-max dv 5;deepseek-ai/DeepSeek-V4.1-Flash wc 3\n\
gemini-3.8-flash|1700|70|21|gemini-3.8-flash-tiered ag 70;gemini-3.8-flash wc 18;gemini-3.8-flash-high ag 12\n\
gpt-6.3-astra|1500|16|0|gpt-6.3-astra cx,wc 100\n\
claude-sonnet-5-5|1300|40|3|claude-sonnet-5-5 cc,wc 94;claude-sonnet-5-5-high dv 6\n\
swe-2-1|1200|24|5|swe-2-1-max dv 58;swe-2-1 dv 22;devin/swe-2-1 wc 12;swe-2-1-medium dv 8\n\
deepseek-v4-flash:0731|1100|136|60|deepseek-v4-flash:0731-cloud wc,zc 44;deepseek-v4-flash:0731 wc 26;deepseek-v4-flash dh 15;deepseek-v4-flash-free oc 9;deepseek-ai/DeepSeek-V4-Flash wk 6\n\
gemini-4-argon|1000|48|9|gemini-4-argon-high ag 64;gemini-4-argon wc 30;devin/gemini-4-argon dv 6\n\
gemini-3.7-flash|900|118|52|gemini-3.7-flash-tiered ag 81;gemini-3.7-flash wc 19\n\
gpt-6-astra|800|74|26|gpt-6-astra cx,wc 100\n\
claude-fable-5-2|760|20|0|claude-fable-5-2 cc,wc 100\n\
kimi-k3|700|96|18|kimi-k3:cloud wc 77;kimi-k3 wc,oc 23\n\
GLM-5.3-Flash|640|88|7|glm-5.3-flash:cloud wc 60;glm-5.3-flash zc 32;zai-org/GLM-5.3-Flash wk 8\n\
gpt-6-sol|600|80|44|gpt-6-sol cx 100\n\
gpt-5.6-luna|520|119|35|gpt-5.6-luna cx,wc 100\n\
kimi-k3.1-pro|480|38|4|kimi-k3.1-pro:cloud wc 88;kimi-k3.1-pro wk 12\n\
mimo-v2.6-pro|420|72|12|mimo-v2.6-pro:cloud wc 70;xiaomi/mimo-v2.6-pro wk 18;mimo-v2.6-pro wc 12\n\
GLM-5.4|390|9|0|glm-5.4:cloud wc 83;glm-5.4 wc 17\n\
gemini-4-carbon|350|30|11|gemini-4-carbon-high ag 80;devin/gemini-4-carbon dv 12;gemini-4-carbon wc 8\n\
step-5|300|50|19|step-5-preview-free oc 64;step-5 wc 36\n\
minimax-m3.1-flash|260|46|15|minimax-m3.1-flash:cloud wc 91;minimax-m3.1-flash wc 9\n\
claude-opus-4-8|240|150|88|claude-opus-4-8 cc 100\n\
claude-haiku-5-5|220|33|1|claude-haiku-5-5 cc,wc 100\n\
gpt-5.5|200|239|130|gpt-5.5 cx 100\n\
hy4|170|14|3|hy4:cloud wc 90;hy4 wc 10\n\
mistral-large-4|150|45|20|mistral-large-4-0 vb 74;mistral-large-4 wc 26\n\
mistral-5-flash|120|8|2|mistralai/mistral-5-flash wk 60;mistral-5-flash wc 40\n\
ergo-1.0|100|7|2|ergo:cloud wc 96;ergo-1.0 wc 4\n\
qwen3.8-max|90|66|41|qwen3.8-max wc 100\n\
gpt-6.1-terra|80|57|30|gpt-6.1-terra cx 100\n\
kimi-k2.7-code|72|132|97|kimi-k2.7-code:cloud wc 81;kimi-k2.7-code oc 19\n\
claude-fable-5-1|64|71|27|claude-fable-5-1-high dv 41;claude-fable-5-1-medium dv 24;devin/claude-fable-5-1 wc 18;claude-fable-5-1-low dv 10;claude-fable-5-1 cc 7\n\
GLM-5.2|58|140|101|glm-5.2:cloud wc 66;glm-5.2 zc 34\n\
claude-fable-5|52|124|80|claude-fable-5 cc 100\n\
gpt-6-luna|47|79|48|gpt-6-luna cx 100\n\
muse-spark-1.3|41|54|36|muse-spark-1.3 wc 100\n\
claude-opus-4-6|36|147|120|claude-opus-4-6-thinking ag 72;claude-opus-4.6 wk 18;claude-opus-4-6 cc 10\n\
deepseek-v4-pro:0813|31|127|90|deepseek-v4-pro:0813-cloud wc 50;deepseek-v4-pro:cloud wc 28;deepseek-v4-pro-0813 dv 13;deepseek-v4-pro:0813 wc 9\n\
longcat-2.5-preview|27|62|55|longcat-2.5-preview-free oc 70;longcat-2.5-preview wc 30\n\
gpt-6.2-sol|24|22|17|gpt-6.2-sol cx 100\n\
claude-sonnet-5|21|131|99|claude-sonnet-5 cc 100\n\
swe-2-flash|19|42|38|swe-2-flash-max dv 88;devin/swe-2-flash wc 12\n\
hy4-preview|17|29|16|hy4-preview wc 100\n\
gemini-3.1-pro|12|128|113|gemini-3.1-pro-preview wk 55;gemini-3.1-pro wc 45\n\
mimo-v2.6-flash|9|60|49|mimo-v2.6-flash-free oc 100\n\
grok-4.7|7|26|24|grok-4.7 wc 100\n\
kimi-k2.6|5|144|139|kimi-k2.6 wc 100\n\
gpt-5.6-terra|3|117|112|gpt-5.6-terra cx 100";
const SETTINGS_HIDDEN: &str = "\
codex-auto-review|310|118|0|codex-auto-review cx 100\n\
gpt-oss:120b|44|139|96|gpt-oss:120b oc 100\n\
compactor|3|70|6|compactor wc 100\n\
gpt-4o|2|121|77|gpt-4o wk 100\n\
gemma4:31b|1.4|84|61|gemma4:31b wk 100\n\
wackcode-fixture-model|.1|82|1|wackcode-fixture-model wc 100\n\
design-model|.3|51|33|design-model wc 100\n\
mock-model|.1|81|10|mock-model wc 100\n\
qa-chat|.1|77|76|qa-chat wc 100";
/// name | path | million tokens | last used, days ago | gone? | remote
const SETTINGS_PROJECTS: &str = "\
wackcode|~/Documents/Projects/WackCode|9800|0||github.com/you/wackcode\n\
tokentrail|~/Documents/GitHub/TokenTrail|7400|0||github.com/you/tokentrail\n\
wackchatter|~/Documents/GitHub/WackChatter|6900|1||github.com/you/wackchatter\n\
tech-demo|~/Documents/Projects/tech-demo|3100|1||\n\
city-builder|~/Documents/Projects/city-builder|2200|3||github.com/you/city-builder\n\
rune-playground|~/dev/rune-playground|1500|9||\n\
media-logger|~/Documents/GitHub/media-logger|1300|5||github.com/you/media-logger\n\
zed-extensions|~/dev/zed-extensions|980|10||\n\
homelab|~/dev/homelab|760|15||github.com/you/homelab\n\
api-gateway|~/work/api-gateway|690|39|1|\n\
site|~/Documents/GitHub/site|610|7||github.com/you/site\n\
raytracer|~/dev/raytracer|440|24|1|\n\
ml-notebooks|~/dev/ml-notebooks|390|19||\n\
wasm-game|~/dev/wasm-game|330|9||\n\
notes|~/notes|310|0||\n\
budget-app|~/dev/budget-app|260|49|1|\n\
dotfiles|~/.dotfiles|240|2||github.com/you/dotfiles\n\
chess-engine|~/dev/chess-engine|180|29|1|\n\
cargo-cleaner|~/Documents/GitHub/cargo-cleaner|150|33||github.com/you/cargo-cleaner\n\
sqlite-viz|~/dev/sqlite-viz|140|4||\n\
discord-bot|~/dev/discord-bot|120|59|1|\n\
portfolio|~/Documents/GitHub/portfolio|96|55||github.com/you/portfolio\n\
markdown-parser|~/dev/markdown-parser|80|44|1|\n\
shader-toy|~/dev/shader-toy|74|7||\n\
rss-reader|~/dev/rss-reader|51|61|1|\n\
typing-game|~/dev/typing-game|44|34||\n\
k8s-lab|~/work/k8s-lab|37|74|1|\n\
invoice-tool|~/work/invoice-tool|22|56|1|\n\
emoji-picker|~/dev/emoji-picker|9|14||";
/// project | how, folder (gone ones end in ~), share, last used ; …
const SETTINGS_FOLDERS: &str = "\
wackcode|in src 22 0;in src/components 9 0;in src-tauri 12 2;in src-tauri/src 8 2;in native/crates/app 11 0;in native/crates/core 6 1;in docs 1 12;in src/routes~ 3 41;in src/lib~ 4 38;in e2e~ 1 30;in src-tauri/tests~ 1 45;in scripts~ .4 52;in packages/ui~ 2 60;in packages/agent~ 2 58;wt ~/.wackcode/worktrees/wackcode/agent-panel~ 3 8;wt ~/.wackcode/worktrees/wackcode/usage-ledger~ 2 20;wt ~/.claude/worktrees/wackcode-native 4 1;old ~/Documents/GitHub/wackcode~ 34 1\n\
tokentrail|in crates/app 14 0;in crates/app/src 6 0;in crates/core 9 0;in crates/core/src 5 1;in design/void 3 0;in src-tauri~ 11 4;in src-tauri/src~ 7 4;in src/routes~ 2 16;in src/lib~ 2 16;wt ~/.claude/worktrees/tokentrail-ledger~ 2 33\n\
tech-demo|in demos 8 1;in demos/ground-zero 14 1;in demos/ground-zero/assets 5 1;in demos/ground-zero/materials 3 1;in demos/ground-zero/scripts 6 2;in demos/lighting 7 6;in demos/water 4 9;in tools 1 14;in demos/crowd~ 2 25\n\
wackchatter|in frontend 16 1;in backend 9 1;in backend/routers~ 3 22;in frontend/src~ 4 19;in tools~ 1 40;wt ~/.claude/worktrees/wackchatter-stats~ 2 27\n\
city-builder|in game 19 3;in game/scripts 8 3;in art 4 11;old ~/Documents/GitHub/city-builder~ 21 25\n\
media-logger|in src 12 5;in src-tauri 8 5;by ~/Desktop/log-prototype~ 6 70";

/// Settings' three pages as its mockup has them, dated back from now.
pub fn settings() -> (NamesPage, FoldersPage, SourcesPage) {
    let now = jiff::Timestamp::now().as_millisecond();
    (settings_names(now), settings_folders(now), settings_sources(now))
}

fn harness(short: &str) -> &'static str {
    match short {
        "cc" => "claude_code",
        "cx" => "codex",
        "wc" => "wackcode",
        "ag" => "antigravity",
        "dv" => "devin",
        "dh" => "deepseek_harness",
        "oc" => "opencode",
        "zc" => "zcode",
        "vb" => "vibe",
        _ => "wackchatter",
    }
}

fn settings_names(now: i64) -> NamesPage {
    let today = local_day(now);
    let (mut usage, mut rows, mut hidden) = (NameUsage::default(), Vec::new(), Vec::new());
    let mut add = |raw: &str, sources: &str, tokens: f64, first: i32, last: i32, seed: u64| {
        usage.raws.push(raw.to_string());
        let mut r = Lcg(seed);
        let span = (first - last + 1).max(1);
        let used: Vec<(i32, f64)> = (0..span).map(|i| (today - first + i, r.next())).filter(|(d, v)| *v > 0.14 || *d == today - last).collect();
        let weight: f64 = used.iter().map(|u| u.1).sum();
        let mut names = sources.split(',').map(harness).cycle();
        for (day, v) in used {
            let source = names.next().unwrap_or("wackcode");
            let source = usage.sources.iter().position(|s| s == source).unwrap_or_else(|| {
                usage.sources.push(source.to_string());
                usage.sources.len() - 1
            });
            let share = (tokens * v / weight) as i64;
            let at = day_start(day) + 9 * 3_600_000;
            usage.uses.push(Use { raw: usage.raws.len() as u32 - 1, source: source as u32, day, tokens: share, calls: (share / 90_000).max(1), first: at, last: at.min(now) });
        }
    };
    for (i, (line, hide)) in SETTINGS_MODELS.lines().map(|l| (l, false)).chain(SETTINGS_HIDDEN.lines().map(|l| (l, true))).enumerate() {
        let f: Vec<&str> = line.split('|').collect();
        let (tokens, first, last) = (f[1].parse::<f64>().unwrap() * 1e6, f[2].parse().unwrap(), f[3].parse().unwrap());
        if hide {
            hidden.push(f[0].to_string());
        }
        for (k, raw) in f[4].split(';').enumerate() {
            let p: Vec<&str> = raw.split(' ').collect();
            add(p[0], p[1], tokens * p[2].parse::<f64>().unwrap() / 100.0, first, last, (i * 31 + k) as u64 + 7);
            if p[0] != f[0] {
                rows.push((p[0].to_string(), f[0].to_string(), 0, i64::MAX));
            }
        }
    }
    // One floating name that meant three models, and four nobody has placed.
    add("deepseek-flash", "wc", 5.2e9, 100, 0, 99);
    let cut = |back: i32| day_start(today - back);
    rows.push(("deepseek-flash".into(), "deepseek-v4.1-flash".into(), 0, cut(64)));
    rows.push(("deepseek-flash".into(), "deepseek-v4.1-flash-1017".into(), cut(64), cut(5)));
    rows.push(("deepseek-flash".into(), "deepseek-v4.1-flash-1214".into(), cut(5), i64::MAX));
    add("devin/claude-fable-5-2", "dv", 42e6, 0, 0, 5);
    add("gemini-4-neon-high", "ag", 18e6, 1, 1, 6);
    add("zai-org/GLM-5.4", "wk", 3.1e6, 1, 1, 8);
    add("codex-auto-title", "cx", 2e5, 2, 2, 9);
    let mut names = ModelNames::new(rows);
    names.hidden = hidden.into_iter().collect();
    NamesPage::build(Arc::new(usage), names, Arc::new(tt_core::pricing::Pricing::bundled()))
}

fn settings_folders(now: i64) -> FoldersPage {
    let ago = |days: i64| now - days * 86_400_000;
    let home = tt_core::project_id::home_dir().to_string_lossy().to_string();
    let full = |p: &str| p.replacen('~', &home, 1);
    let mut page = FoldersPage::default();
    for line in SETTINGS_PROJECTS.lines() {
        let f: Vec<&str> = line.split('|').collect();
        let (path, tokens) = (full(f[1]), f[2].parse::<f64>().unwrap() * 1e6);
        let folder = |path: String, share: f64, last: i64, exists: bool| Folder {
            project: full(f[1]),
            worktree: path.contains("/worktrees/"),
            moved: None,
            exists,
            tokens: (tokens * share) as i64,
            calls: 10,
            last: ago(last),
            path,
        };
        let within = SETTINGS_FOLDERS.lines().find_map(|l| l.strip_prefix(&format!("{}|", f[0])));
        page.folders.push(folder(path.clone(), if within.is_some() { 0.4 } else { 1.0 }, f[3].parse().unwrap(), f[4].is_empty()));
        for item in within.into_iter().flat_map(|w| w.split(';')) {
            let p: Vec<&str> = item.split(' ').collect();
            let bare = p[1].trim_end_matches('~');
            let at = if p[0] == "in" { format!("{path}/{bare}") } else { full(bare) };
            let mut sub = folder(at, p[2].parse::<f64>().unwrap() / 100.0, p[3].parse().unwrap(), !p[1].ends_with('~'));
            if p[0] == "old" {
                sub.moved = Some((path.clone(), ago(1)));
            }
            page.folders.push(sub);
        }
        if !f[4].is_empty() {
            page.gone.insert(path.clone());
        }
        if !f[5].is_empty() {
            page.remotes.insert(path.clone(), f[5].to_string());
        }
        let pin = [("wackcode", "#00c2c2"), ("tokentrail", "#ff4d00"), ("wackchatter", "#c8e600"), ("tech-demo", "#ff1f6f"), ("city-builder", "#7c5cff")];
        if let Some((_, color)) = pin.iter().find(|(name, _)| *name == f[0]) {
            page.pins.insert(path.clone(), color.to_string());
        }
        if f[0] == "cargo-cleaner" {
            page.apart.insert(path);
        }
    }
    let old = full("~/Desktop/Coding/media-logger");
    page.gone.insert(old.clone());
    page.folders.push(Folder { path: old.clone(), project: old.clone(), worktree: false, moved: None, exists: false, tokens: 12_000_000, calls: 4, last: ago(47) });
    page.offers = vec![
        Offer { from: old, to: full("~/Documents/GitHub/media-logger"), why: Why::SameName, at: ago(47) },
        Offer { from: full("~/Documents/GitHub/wackcode"), to: full("~/Documents/Projects/WackCode"), why: Why::Moved, at: ago(1) },
    ];
    page.rules = ["/private/tmp/", "/private/var/folders/", "~", "~/Library/Application Support/", "~/Documents/Codex/"].map(String::from).to_vec();
    for (path, tokens, last) in [("/private/tmp/claude-501", 44, 0), ("/private/tmp/wc-e2e", 12, 6), ("/private/tmp/probe", 3, 20), ("~", 61, 3), ("~/Documents/Codex/2026-12-07/new-chat", 22, 12)] {
        page.folders.push(Folder { path: full(path), project: "unknown".into(), worktree: false, moved: None, exists: true, tokens: tokens * 1_000_000, calls: 3, last: ago(last) });
    }
    page.arrange()
}

fn settings_sources(now: i64) -> SourcesPage {
    let ago = |days: i64| now - days * 86_400_000;
    let home = tt_core::project_id::home_dir().to_string_lossy().to_string();
    let kept = |calls: i64, first: i64, last: i64, estimated: f64| {
        let mut r = Lcg(calls as u64);
        let mut trend = [0; SOURCE_DAYS];
        for (d, v) in trend.iter_mut().enumerate() {
            let back = (SOURCE_DAYS - 1 - d) as i64;
            if back <= first && back >= last && r.next() > 0.22 {
                *v = (r.next() * 1e6) as i64 + 1;
            }
        }
        Some(Kept { calls, first: ago(first), last: ago(last), trend, estimated })
    };
    let row = |source: &str, places: &[(&str, &str, bool)], kept: Option<Kept>| Harness {
        source: source.into(),
        places: places.iter().map(|(name, path, found)| Place { source: source.into(), name: name.to_string(), path: path.replacen('~', &home, 1), found: *found }).collect(),
        kept,
    };
    let harnesses = vec![
        row("claude_code", &[("claude code", "~/.claude/projects", true)], kept(91_620, 150, 0, 0.0)),
        row(
            "wackcode",
            &[
                ("wackcode", "~/Library/Application Support/com.wackcode.desktop/usage/v1", true),
                ("wackcode 3.0", "~/Library/Application Support/com.wackcode.desktop.dev/usage/v1", true),
            ],
            kept(67_433, 82, 0, 0.0),
        ),
        row("codex", &[("codex", "~/.codex/sessions", true)], kept(42_116, 240, 1, 0.0)),
        row("zcode", &[("zcode", "~/.zcode/cli/db/db.sqlite", false)], kept(27_732, 126, 57, 0.0)),
        row(
            "antigravity",
            &[("antigravity", "~/.gemini/antigravity/conversations", true), ("antigravity cli", "~/.gemini/antigravity-cli/conversations", true)],
            kept(16_035, 127, 1, 0.0),
        ),
        row("devin", &[("devin cli", "~/.local/share/devin/cli/sessions.db", true)], kept(5_878, 94, 12, 0.0)),
        row("wackchatter", &[("wackchatter", "~/.wackchatter", true)], kept(5_238, 140, 1, 0.43)),
        row("deepseek_harness", &[("deepseek harness", "~/.dsh/sessions", true)], kept(2_442, 47, 12, 0.0)),
        row("opencode", &[("opencode", "~/.local/share/opencode", true)], kept(239, 118, 85, 0.0)),
        row("vibe", &[("vibe", "~/.vibe/logs/session", true)], kept(86, 46, 45, 0.0)),
        row("workbuddy", &[("workbuddy", "~/.workbuddy-ai/projects", true)], kept(4, 0, 0, 0.0)),
        row(
            "grok_build",
            &[("grok build", "~/.grok/agent-host-daemon", true), ("cursor", "~/.cursor-agents", false)],
            kept(4, 0, 0, 0.0),
        ),
        row("gemini", &[("gemini cli", "~/.gemini/tmp", false)], None),
    ];
    SourcesPage {
        calls: harnesses.iter().filter_map(|h| h.kept.as_ref()).map(|k| k.calls).sum(),
        since: Some(ago(240)),
        harnesses,
        database: format!("{home}/Library/Application Support/TokenTrail/tokentrail2.db").into(),
        bytes: 76_600_000,
        copy: Some((format!("{home}/Library/Application Support/TokenTrail/tokentrail2-backup.db").into(), ago(1))),
        prices: ago(0),
        tt1: Some(ago(2)),
    }
}

/// The dev database's Settings.
pub fn live_settings() -> Option<(NamesPage, FoldersPage, SourcesPage)> {
    let store = live_store()?;
    let home = tt_core::project_id::home_dir();
    let tt1 = tt1_import::find_tt1().is_some();
    Some((names_page(&store).ok()?, folders_page(&store).ok()?, sources_page(&store, &home, tt1).ok()?))
}
