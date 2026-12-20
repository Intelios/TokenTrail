//! The Trends page: the all-time big 6 seats, share over time as a ridgeline
//! of models or harnesses, and tokens by month (by week for short ranges).
//!
//! Everything is built from all-time daily history (`History`), so a share
//! window can reach back before the range and the seats are always the
//! all-time standings; the range only decides what is drawn.

use std::collections::BTreeMap;

use crate::aggregate::{self, Big6SeatRun, DbResult};
use crate::pages::overview::Range;
use crate::pages::utc_date;
use crate::rollup::{format_day, parse_day, RollupCache};
use crate::store::Store;

/// Rows a ridgeline names before the rest fold into "N more".
pub const RIDGE_ROWS: usize = 11;
/// A span longer than this samples every third day over a fortnight;
/// shorter ones every day over a week (the mockup's step and window).
const LONG_SPAN: usize = 120;
/// A span this short or shorter is laid out by week rather than by month.
const WEEKLY_SPAN: usize = 90;

/// The daily history Trends is drawn from, all time.
#[derive(Debug, Clone, Default)]
pub struct History {
    /// Visible models' display names, sorted: a model's id is its index
    /// here, which is also the standings' tie-break.
    pub names: Vec<String>,
    /// Date → that day's (model id, tokens), by id.
    pub models: BTreeMap<String, Vec<(usize, i64)>>,
    /// Date → that day's (harness, tokens, est. cost).
    pub harnesses: BTreeMap<String, Vec<(String, i64, f64)>>,
}

/// One run at a seat: who held it from `entered` until `exited` (open while
/// they still do). `start`/`end` place it on the window's days: day 0 is the
/// window's first, `end` is exclusive and an open run ends at `span`.
#[derive(Debug, Clone, PartialEq)]
pub struct SeatRun {
    pub model: String,
    pub entered: String,
    pub exited: Option<String>,
    pub days: i64,
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Seat {
    /// Oldest first; once the seat is first filled they tile without gaps.
    pub runs: Vec<SeatRun>,
}

/// One line of the ridgeline: a model's or harness's share of the tokens in
/// the window ending at each sample.
#[derive(Debug, Clone, PartialEq)]
pub struct RidgeRow {
    /// The model or harness; empty for the "N more" row.
    pub name: String,
    /// Its all-time first day.
    pub debut: String,
    /// Its tokens in the range.
    pub tokens: i64,
    /// Its share at each sample, 0..=1.
    pub shares: Vec<f32>,
    /// How many rows the "N more" row sums; 0 for a named one.
    pub more: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ridge {
    /// The day (from the window's first) each sample ends on, oldest first.
    /// A day whose window holds no usage has no sample.
    pub samples: Vec<u32>,
    /// How many days each sample sums, and how far apart samples are:
    /// two further apart have a quiet stretch between them.
    pub window: u32,
    pub step: u32,
    /// The rows that held the most share, most tokens first, then
    /// "N more" when there are more.
    pub models: Vec<RidgeRow>,
    pub harnesses: Vec<RidgeRow>,
}

/// A month (or a week) of usage.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// Its first and last day in the window.
    pub first: String,
    pub last: String,
    pub tokens: i64,
    pub cost_usd: f64,
    /// Its three biggest models.
    pub top: Vec<(String, i64)>,
    /// Cut short by the window's edge (a month the range starts or ends in).
    pub partial: bool,
    /// It holds today.
    pub current: bool,
    /// For the month under way: where it ends at the pace so far.
    pub pace: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrendsPage {
    pub range: Range,
    pub today: String,
    /// The window's first day; `None` with nothing recorded.
    pub first: Option<String>,
    /// Days in the window, today included.
    pub span: usize,
    /// Models with tokens in the window.
    pub models_used: usize,
    /// Every model by all-time tokens, so colours by rank agree everywhere.
    pub model_order: Vec<String>,
    pub seats: Vec<Seat>,
    /// Runs at #1, all time.
    pub holders: usize,
    /// Runs held three days or more, or held now (TT1's rule: the churny
    /// lower seats swap for a day at a time).
    pub takeovers: usize,
    pub ridge: Ridge,
    pub buckets: Vec<Bucket>,
    /// Buckets are weeks, not months.
    pub weeks: bool,
    /// The biggest full bucket (the biggest of all when none is full).
    pub best: Option<usize>,
}

pub fn trends_page(store: &Store, range: Range) -> DbResult<TrendsPage> {
    let (names, models) = aggregate::model_history(store)?;
    let cache = RollupCache::get(store)?;
    let mut agg: BTreeMap<(i32, u16), (i64, f64)> = BTreeMap::new();
    cache.window(store, Some(0))?.for_each_visible(|r| {
        let e = agg.entry((r.day, r.source)).or_insert((0, 0.0));
        e.0 += r.tokens();
        if r.is_priced() {
            e.1 += r.cost;
        }
    });
    let mut harnesses: BTreeMap<String, Vec<(String, i64, f64)>> = BTreeMap::new();
    let mut last_day: Option<(i32, String)> = None;
    for ((day, src), (tokens, cost)) in agg {
        let date = match &last_day {
            Some((d, s)) if *d == day => s.clone(),
            _ => {
                let s = format_day(day);
                last_day = Some((day, s.clone()));
                s
            }
        };
        harnesses.entry(date).or_default().push((cache.sources[src as usize].clone(), tokens, cost));
    }
    let today = utc_date(aggregate::now_ms());
    Ok(TrendsPage::build(&History { names, models, harnesses }, &today, range))
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn day_no(date: &str) -> i64 {
    parse_day(date).unwrap_or(0) as i64
}

fn date_of(day: i64) -> String {
    format_day(day as i32)
}

/// Dense daily series over `[from, to]` for a set of rows.
struct Series {
    from: i64,
    /// Per row, its tokens per day from `from`.
    daily: Vec<Vec<i64>>,
}

impl Series {
    fn sum(&self, row: usize, a: i64, b: i64) -> i64 {
        let len = self.daily[row].len() as i64;
        let (a, b) = ((a - self.from).max(0), (b - self.from).min(len - 1));
        if a > b { 0 } else { self.daily[row][a as usize..=b as usize].iter().sum() }
    }
}

impl TrendsPage {
    /// The date `day` days into the window (day 0 is its first).
    pub fn date_at(&self, day: i64) -> String {
        self.first.as_deref().map(|f| date_of(day_no(f) + day)).unwrap_or_default()
    }

    pub fn build(history: &History, today: &str, range: Range) -> TrendsPage {
        let mut page = TrendsPage { range, today: today.to_string(), ..TrendsPage::default() };
        let Some(recorded) = history.models.keys().next().or(history.harnesses.keys().next()) else {
            return page;
        };
        let end = day_no(today);
        let first_all = day_no(recorded).min(end);
        let start = match range.days() {
            0 => first_all,
            n => (end - n + 1).max(first_all),
        };
        let span = (end - start + 1) as usize;
        page.first = Some(date_of(start));
        page.span = span;

        // Seats: the all-time standings, placed on the window's days.
        let timeline = aggregate::big6_seats(&history.names, &history.models, today);
        let place = |r: Big6SeatRun| SeatRun {
            start: day_no(&r.entered) - start,
            end: r.exited.as_deref().map_or(span as i64, |d| day_no(d) - start),
            model: r.model,
            entered: r.entered,
            exited: r.exited,
            days: r.days,
        };
        page.seats = timeline.seats.into_iter().map(|s| Seat { runs: s.runs.into_iter().map(place).collect() }).collect();
        page.holders = page.seats.first().map_or(0, |s| s.runs.len());
        page.takeovers = page.seats.iter().flat_map(|s| &s.runs).filter(|r| r.exited.is_none() || r.days >= 3).count();

        // Every model's tokens per day, from the earliest day a share
        // window reaches back to.
        let (step, window) = if span > LONG_SPAN { (3, 14) } else { (1, 7) };
        let from = start - window + 1;
        let n = (end - from + 1) as usize;
        let mut models = Series { from, daily: vec![vec![0; n]; history.names.len()] };
        let mut debut: Vec<Option<&str>> = vec![None; history.names.len()];
        let mut alltime = vec![0i64; history.names.len()];
        for (date, rows) in &history.models {
            let d = day_no(date);
            for &(id, tokens) in rows {
                alltime[id] += tokens;
                debut[id].get_or_insert(date.as_str());
                if (from..=end).contains(&d) {
                    models.daily[id][(d - from) as usize] += tokens;
                }
            }
        }
        let mut order: Vec<usize> = (0..history.names.len()).collect();
        order.sort_by_key(|&i| (std::cmp::Reverse(alltime[i]), i));
        page.model_order = order.iter().map(|&i| history.names[i].clone()).collect();
        page.models_used = (0..history.names.len()).filter(|&i| models.sum(i, start, end) > 0).count();

        let mut sources: Vec<String> = Vec::new();
        let mut source_debut: Vec<&str> = Vec::new();
        let mut cost = vec![0f64; n];
        for (date, rows) in &history.harnesses {
            for (source, _, _) in rows {
                if !sources.contains(source) {
                    sources.push(source.clone());
                    source_debut.push(date);
                }
            }
        }
        let mut harnesses = Series { from, daily: vec![vec![0; n]; sources.len()] };
        for (date, rows) in &history.harnesses {
            let d = day_no(date);
            if !(from..=end).contains(&d) {
                continue;
            }
            for (source, tokens, usd) in rows {
                let i = sources.iter().position(|s| s == source).unwrap_or(0);
                harnesses.daily[i][(d - from) as usize] += tokens;
                cost[(d - from) as usize] += usd;
            }
        }

        // Samples: back from today by `step`, keeping those whose window
        // holds anything.
        let total = |d: i64| (0..history.names.len()).map(|i| models.sum(i, d - window + 1, d)).sum::<i64>();
        let mut samples: Vec<i64> = (0..)
            .map(|k| end - k * step)
            .take_while(|&d| d >= start)
            .filter(|&d| total(d) > 0)
            .collect();
        samples.reverse();
        page.ridge.samples = samples.iter().map(|&d| (d - start) as u32).collect();
        page.ridge.window = window as u32;
        page.ridge.step = step as u32;
        let model_debut: Vec<String> = debut.iter().map(|d| d.unwrap_or(today).to_string()).collect();
        page.ridge.models = ridge_rows(&models, &history.names, &model_debut, &samples, window, start, end);
        let source_debut: Vec<String> = source_debut.iter().map(|d| d.to_string()).collect();
        page.ridge.harnesses = ridge_rows(&harnesses, &sources, &source_debut, &samples, window, start, end);

        // Months, or weeks for a short span.
        page.weeks = span <= WEEKLY_SPAN;
        let mut spans: Vec<(i64, i64, i64)> = Vec::new(); // (first, last, full length)
        if page.weeks {
            let mut e = end;
            while e >= start {
                spans.push(((e - 6).max(start), e, 7));
                e -= 7;
            }
            spans.reverse();
        } else {
            let mut d = start;
            while d <= end {
                let date: jiff::civil::Date = date_of(d).parse().unwrap_or_default();
                let len = date.days_in_month() as i64;
                let month_end = d - date.day() as i64 + len;
                spans.push((d, month_end.min(end), len));
                d = month_end + 1;
            }
        }
        for (a, b, len) in spans {
            let mut per: Vec<(i64, usize)> = (0..history.names.len()).map(|i| (models.sum(i, a, b), i)).filter(|x| x.0 > 0).collect();
            per.sort_by_key(|&(t, i)| (std::cmp::Reverse(t), i));
            let tokens: i64 = per.iter().map(|x| x.0).sum();
            let covered = b - a + 1;
            let partial = covered < len;
            let current = b == end;
            page.buckets.push(Bucket {
                first: date_of(a),
                last: date_of(b),
                tokens,
                cost_usd: (a..=b).map(|d| cost[(d - from) as usize]).sum(),
                top: per.iter().take(3).map(|&(t, i)| (history.names[i].clone(), t)).collect(),
                partial,
                current,
                pace: (current && partial && !page.weeks && tokens > 0).then(|| (tokens as f64 / covered as f64 * len as f64).round() as i64),
            });
        }
        let biggest = |full: bool| {
            page.buckets
                .iter()
                .enumerate()
                .filter(|(_, b)| b.tokens > 0 && (!full || !b.partial))
                .max_by_key(|(i, b)| (b.tokens, std::cmp::Reverse(*i)))
                .map(|(i, _)| i)
        };
        page.best = biggest(true).or_else(|| biggest(false));
        page
    }
}

/// The ridgeline's rows: the [`RIDGE_ROWS`] that held the most share over
/// the samples (the area under their line, so a model that was everything
/// for a quiet month is named even if its tokens were few), most tokens
/// first; then "N more" summing everyone else with any share, so every
/// sample's shares add up to one.
fn ridge_rows(series: &Series, names: &[String], debut: &[String], samples: &[i64], window: i64, start: i64, end: i64) -> Vec<RidgeRow> {
    let totals: Vec<i64> = samples
        .iter()
        .map(|&d| (0..names.len()).map(|i| series.sum(i, d - window + 1, d)).sum::<i64>().max(1))
        .collect();
    let shares = |i: usize| -> Vec<f32> {
        samples.iter().zip(&totals).map(|(&d, &t)| series.sum(i, d - window + 1, d) as f32 / t as f32).collect()
    };
    let reach = start - window + 1;
    // (tokens in the range, its shares, id) for everyone with any share.
    let mut ranked: Vec<(i64, Vec<f32>, usize)> =
        (0..names.len()).filter(|&i| series.sum(i, reach, end) > 0).map(|i| (series.sum(i, start, end), shares(i), i)).collect();
    let area = |r: &(i64, Vec<f32>, usize)| r.1.iter().sum::<f32>();
    ranked.sort_by(|a, b| (b.0 > 0).cmp(&(a.0 > 0)).then(area(b).total_cmp(&area(a))).then(b.0.cmp(&a.0)).then(a.2.cmp(&b.2)));
    let cut = ranked.iter().take(RIDGE_ROWS).take_while(|r| r.0 > 0).count();
    let rest = ranked.split_off(cut);
    ranked.sort_by_key(|r| (std::cmp::Reverse(r.0), r.2));
    let mut rows: Vec<RidgeRow> = ranked
        .into_iter()
        .map(|(tokens, shares, i)| RidgeRow { name: names[i].clone(), debut: debut[i].clone(), tokens, shares, more: 0 })
        .collect();
    if !rest.is_empty() {
        let mut sum = vec![0f32; samples.len()];
        for (_, shares, _) in &rest {
            for (s, x) in sum.iter_mut().zip(shares) {
                *s += x;
            }
        }
        rows.push(RidgeRow {
            name: String::new(),
            debut: String::new(),
            tokens: rest.iter().map(|r| r.0).sum(),
            shares: sum,
            more: rest.len(),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `days` of history ending `today`: each model's tokens on day k come
    /// from `f(model, k)`; harnesses split each day's tokens by model id.
    fn history(today: &str, days: i64, names: &[&str], f: impl Fn(usize, i64) -> i64) -> History {
        let mut sorted: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        sorted.sort();
        let end = day_no(today);
        let mut h = History { names: sorted.clone(), ..History::default() };
        for k in 0..days {
            let date = date_of(end - days + 1 + k);
            let mut rows = Vec::new();
            let mut by_source: Vec<(String, i64, f64)> = Vec::new();
            for (m, name) in names.iter().enumerate() {
                let t = f(m, k);
                if t > 0 {
                    let id = sorted.iter().position(|s| s == name).unwrap();
                    rows.push((id, t));
                    let source = if m % 2 == 0 { "claude_code" } else { "codex" };
                    match by_source.iter_mut().find(|x| x.0 == source) {
                        Some(x) => {
                            x.1 += t;
                            x.2 += t as f64 / 1e6;
                        }
                        None => by_source.push((source.into(), t, t as f64 / 1e6)),
                    }
                }
            }
            rows.sort();
            if !rows.is_empty() {
                h.models.insert(date.clone(), rows);
                h.harnesses.insert(date, by_source);
            }
        }
        h
    }

    fn sums_to_one(rows: &[RidgeRow], samples: usize) {
        for j in 0..samples {
            let sum: f32 = rows.iter().map(|r| r.shares[j]).sum();
            assert!((sum - 1.0).abs() < 1e-4, "sample {j} sums to {sum}");
        }
    }

    #[test]
    fn seats_are_the_all_time_standings_placed_on_the_window() {
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        // `h` arrives on day 50 and outruns everyone.
        let h = history("2026-12-18", 120, &names, |m, k| match m {
            7 if k >= 50 => 900,
            7 => 0,
            m => 100 + m as i64 * 10,
        });
        let page = TrendsPage::build(&h, "2026-12-18", Range::D30);
        let timeline = aggregate::big6_seats(&h.names, &h.models, "2026-12-18");
        for (seat, want) in page.seats.iter().zip(&timeline.seats) {
            let got: Vec<_> = seat.runs.iter().map(|r| (&r.model, &r.entered, &r.exited, r.days)).collect();
            let want: Vec<_> = want.runs.iter().map(|r| (&r.model, &r.entered, &r.exited, r.days)).collect();
            assert_eq!(got, want);
        }
        assert_eq!(page.span, 30);
        let top = page.seats[0].runs.last().unwrap();
        assert_eq!(top.model, "h");
        assert_eq!(top.end, 30, "an open run runs to the window's end");
        assert!(page.seats[0].runs[0].start < 0, "the first holder took the seat before the window");
        assert_eq!(page.holders, page.seats[0].runs.len());
        let takeovers = page.seats.iter().flat_map(|s| &s.runs).filter(|r| r.exited.is_none() || r.days >= 3).count();
        assert_eq!(page.takeovers, takeovers);
    }

    #[test]
    fn shares_add_up_and_reach_back_before_the_range() {
        let names = ["m0", "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "m9", "m10", "m11", "m12", "old"];
        // `old` stops two days before the 30-day window opens.
        let h = history("2026-12-18", 200, &names, |m, k| match m {
            13 if k < 168 => 5_000,
            13 => 0,
            m => 1_000 + (m as i64 * 37 + k * 11) % 400,
        });
        let page = TrendsPage::build(&h, "2026-12-18", Range::D30);
        let ridge = &page.ridge;
        assert_eq!((ridge.window, ridge.samples.len()), (7, 30), "a short span samples daily over a week");
        assert_eq!(ridge.models.len(), RIDGE_ROWS + 1);
        let more = ridge.models.last().unwrap();
        assert_eq!(more.more, 3, "two models past the top 11, and one only in the first windows");
        assert!(more.shares[0] > more.shares[29], "the first window still holds the old model");
        sums_to_one(&ridge.models, 30);
        sums_to_one(&ridge.harnesses, 30);
        assert_eq!(ridge.harnesses.len(), 2);

        let all = TrendsPage::build(&h, "2026-12-18", Range::All);
        assert_eq!(all.ridge.window, 14);
        assert_eq!(all.ridge.samples.last(), Some(&199), "samples end today");
        assert!(all.ridge.samples.windows(2).all(|w| w[1] - w[0] == 3));
        sums_to_one(&all.ridge.models, all.ridge.samples.len());
        let old = all.ridge.models.iter().find(|r| r.name == "old").unwrap();
        assert_eq!(old.debut, all.first.clone().unwrap(), "debut is the first day used");
    }

    #[test]
    fn a_model_that_was_everything_for_a_while_is_named() {
        let mut names: Vec<String> = (0..13).map(|m| format!("m{m}")).collect();
        names.push("early".into());
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        // `early` is all there is for the first month, on a few tokens;
        // thirteen busy models share everything after.
        let h = history("2026-12-18", 200, &refs, |m, k| match (m, k < 30) {
            (13, true) => 10,
            (13, false) => 0,
            (_, true) => 0,
            (m, false) => 1_000 + m as i64,
        });
        let page = TrendsPage::build(&h, "2026-12-18", Range::All);
        let rows = &page.ridge.models;
        assert!(rows.iter().any(|r| r.name == "early"), "named, though its tokens are the fewest");
        assert_eq!(rows.len(), RIDGE_ROWS + 1);
        let named: Vec<i64> = rows.iter().filter(|r| r.more == 0).map(|r| r.tokens).collect();
        assert!(named.windows(2).all(|w| w[0] >= w[1]), "named rows run by tokens");
        assert_eq!(rows.last().unwrap().more, 3);
        sums_to_one(rows, page.ridge.samples.len());
    }

    #[test]
    fn a_window_with_no_usage_has_no_sample() {
        // Ten idle days in the middle of a 40-day span.
        let h = history("2026-12-18", 40, &["a", "b"], |m, k| if (15..25).contains(&k) { 0 } else { 100 + m as i64 });
        let page = TrendsPage::build(&h, "2026-12-18", Range::All);
        assert_eq!(page.ridge.window, 7);
        // Days 21–24 see only idle days in their week.
        let missing: Vec<u32> = (0..40).filter(|d| !page.ridge.samples.contains(d)).collect();
        assert_eq!(missing, vec![21, 22, 23, 24]);
        sums_to_one(&page.ridge.models, page.ridge.samples.len());
    }

    #[test]
    fn months_add_up_with_the_best_full_one_and_the_pace_of_this_one() {
        let h = history("2026-12-18", 240, &["a", "b", "c", "d"], |m, k| (m as i64 + 1) * 100 + k);
        let page = TrendsPage::build(&h, "2026-12-18", Range::All);
        assert!(!page.weeks);
        let months: Vec<&str> = page.buckets.iter().map(|b| &b.first[..7]).collect();
        assert_eq!(months, ["2026-04", "2026-05", "2026-06", "2026-07", "2026-08", "2026-09", "2026-10", "2026-11", "2026-12"]);
        let all: i64 = h.models.values().flatten().map(|x| x.1).sum();
        assert_eq!(page.buckets.iter().map(|b| b.tokens).sum::<i64>(), all);
        let cost: f64 = h.harnesses.values().flatten().map(|x| x.2).sum();
        assert!((page.buckets.iter().map(|b| b.cost_usd).sum::<f64>() - cost).abs() < 1e-6);
        let (april, dec) = (&page.buckets[0], page.buckets.last().unwrap());
        assert!(april.partial && !april.current && april.pace.is_none());
        assert!(dec.partial && dec.current);
        assert_eq!(dec.pace, Some((dec.tokens as f64 / 18.0 * 31.0).round() as i64));
        assert!(page.buckets[1..8].iter().all(|b| !b.partial && b.pace.is_none()));
        // Usage grows every day, so the best full month is the last full one.
        assert_eq!(page.best, Some(7));
        assert_eq!(page.buckets[7].top.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["d", "c", "b"]);
    }

    #[test]
    fn short_ranges_go_by_week() {
        let h = history("2026-12-18", 240, &["a", "b"], |m, k| (m as i64 + 1) * 100 + k);
        let page = TrendsPage::build(&h, "2026-12-18", Range::D30);
        assert!(page.weeks);
        let spans: Vec<(&str, &str)> = page.buckets.iter().map(|b| (b.first.as_str(), b.last.as_str())).collect();
        assert_eq!(spans.first(), Some(&("2026-11-19", "2026-11-20")), "the first week is cut by the window");
        assert_eq!(spans.last(), Some(&("2026-12-12", "2026-12-18")));
        assert_eq!(page.buckets.len(), 5);
        assert!(page.buckets[0].partial && page.buckets.iter().skip(1).all(|b| !b.partial));
        assert!(page.buckets.iter().all(|b| b.pace.is_none()));
        assert_eq!(page.best, Some(4));
        let ninety = TrendsPage::build(&h, "2026-12-18", Range::D90);
        assert!(ninety.weeks && ninety.buckets.len() == 13);
        assert!(!TrendsPage::build(&h, "2026-12-18", Range::Y1).weeks, "a year is clamped to 240 days, by month");
    }

    #[test]
    fn nothing_recorded_is_an_empty_page() {
        let page = TrendsPage::build(&History::default(), "2026-12-18", Range::All);
        assert_eq!(page.first, None);
        assert!(page.seats.is_empty() && page.buckets.is_empty() && page.ridge.samples.is_empty());
    }

    #[test]
    fn the_page_reads_a_store() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let page = trends_page(&store, Range::All).unwrap();
        assert_eq!(page.first, None);
    }
}
