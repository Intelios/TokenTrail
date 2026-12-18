//! A deterministic overview for headless snapshots (`--scene`), so visual
//! checks never depend on the machine's real history.

use tt_core::aggregate::Achievement;
use tt_core::families::family_for;
use tt_core::pages::model_card::{model_card, CardDay, CardHarness, CardProject, ModelCard};
use tt_core::pages::models::{models_page, FeedEvent, FeedItem, FeedKind, ModelRow, ModelsPage, TREND_DAYS};
use tt_core::pages::overview::{overview_page, Busiest, DayPoint, ModelShare, OverviewPage, Range, SourceShare};
use tt_core::store::Store;
use tt_core::tt1_import;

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
    let tokens = rows.iter().map(|r| r.tokens).sum();
    let calls = rows.iter().map(|r| r.calls).sum();
    let cost_usd = Some(rows.iter().filter_map(|r| r.cost_usd).sum());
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
    ModelsPage { range, rows, tokens, cost_usd, calls, active_days: (140.0 * scale.max(0.06)) as i64, feed }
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
                color: (i == 1).then(|| "#ff1f6f".to_string()),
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
