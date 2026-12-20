//! Settings' model names: every shown model with the raw names under it, the
//! hidden ones, and what TokenTrail suggests merging or hiding.
//!
//! The snapshot carries the usage by raw name, day and harness (`NameUsage`),
//! and everything on the page is worked out from that and the naming
//! decisions (`ModelNames`). So the page can make a change itself
//! (`NamesPage::with`) and show in the click's own frame exactly what the
//! next snapshot will hold.
//!
//! Days here are local, unlike the other pages': a date split is a moment the
//! user picks by their own calendar.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use crate::aggregate::DbResult;
use crate::names::{self, ModelNames, NameChange, Suggestion};
use crate::pricing::{By, Price, Pricing};
use crate::rollup::RollupCache;
use crate::store::{Store, ALIAS_OPEN_END};

const EPOCH: Date = Date::constant(1970, 1, 1);

/// The local day `ms` falls on, counted from 1970.
pub fn local_day(ms: i64) -> i32 {
    let date = Timestamp::from_millisecond(ms).map(|t| t.to_zoned(TimeZone::system()).date()).unwrap_or(EPOCH);
    EPOCH.until(date).map_or(0, |s| s.get_days())
}

/// When a local day began, epoch ms.
pub fn day_start(day: i32) -> i64 {
    EPOCH
        .checked_add(day.days())
        .and_then(|d| d.to_zoned(TimeZone::system()))
        .map_or(day as i64 * 86_400_000, |z| z.timestamp().as_millisecond())
}

/// `YYYY-MM-DD` of a day counted from 1970.
pub fn day_date(day: i32) -> String {
    EPOCH.checked_add(day.days()).unwrap_or(EPOCH).to_string()
}

/// One raw name's calls through one harness on one day (and, where a date
/// splits that day, on one side of it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Use {
    pub raw: u32,
    pub source: u32,
    pub day: i32,
    pub tokens: i64,
    pub calls: i64,
    pub first: i64,
    pub last: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NameUsage {
    pub raws: Vec<String>,
    pub sources: Vec<String>,
    pub uses: Vec<Use>,
}

impl NameUsage {
    /// Tokens per day for one raw name, from its first day to its last.
    pub fn days(&self, raw: &str) -> Option<(i32, Vec<i64>)> {
        let id = self.raws.iter().position(|r| r == raw)? as u32;
        let uses: Vec<&Use> = self.uses.iter().filter(|u| u.raw == id).collect();
        let first = uses.iter().map(|u| u.day).min()?;
        let last = uses.iter().map(|u| u.day).max()?;
        let mut days = vec![0; (last - first + 1) as usize];
        for u in uses {
            days[(u.day - first) as usize] += u.tokens;
        }
        Some((first, days))
    }
}

/// A raw name under a model, over the time it is shown as that model.
#[derive(Debug, Clone, PartialEq)]
pub struct RawName {
    pub raw: String,
    /// The dates its time here starts and ends at, where a split set them.
    pub from: Option<i64>,
    pub until: Option<i64>,
    /// The harnesses it came through, most tokens first.
    pub sources: Vec<String>,
    pub tokens: i64,
    pub calls: i64,
    pub first: i64,
    pub last: i64,
}

impl RawName {
    /// Whether a date split gives the name another model at some other time.
    pub fn dated(&self) -> bool {
        self.from.is_some() || self.until.is_some()
    }
}

/// A model as every page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownModel {
    pub name: String,
    pub hidden: bool,
    /// Most tokens first.
    pub raws: Vec<RawName>,
    pub tokens: i64,
    pub calls: i64,
    pub first: i64,
    pub last: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamesPage {
    pub usage: Arc<NameUsage>,
    pub names: ModelNames,
    /// Every model with usage, hidden ones too, most tokens first.
    pub models: Vec<ShownModel>,
    /// Most recently used first.
    pub suggestions: Vec<Suggestion>,
    pub pricing: Arc<Pricing>,
}

/// What a model's calls are priced at, and who says so.
#[derive(Debug, Clone, PartialEq)]
pub struct ListPrice {
    pub price: Price,
    pub by: By,
    /// Whether it is this model's own price, not the closest one known.
    pub exact: bool,
}

impl NamesPage {
    pub fn build(usage: Arc<NameUsage>, names: ModelNames, pricing: Arc<Pricing>) -> Self {
        let models = shown_models(&usage, &names);
        let suggestions = suggestions(&models, &names);
        NamesPage { usage, names, models, suggestions, pricing }
    }

    /// The price of the raw name that brought `model` most of its tokens, or
    /// the model's own where that has none, as the store prices a call. A name
    /// that has since moved on to another model gives its price back then.
    pub fn price(&self, model: &ShownModel) -> Option<ListPrice> {
        let raw = model.raws.first()?;
        let quote = self.pricing.quote(&raw.raw).or_else(|| self.pricing.quote(&model.name))?;
        let price = if raw.until.is_some() { quote.at(raw.last) } else { quote.now() };
        Some(ListPrice { price: price.clone(), by: quote.by, exact: quote.exact })
    }

    /// The page after `change`, by the same rules the store writes it with.
    pub fn with(&self, change: &NameChange) -> Result<Self, String> {
        let mut names = self.names.clone();
        names.apply(change)?;
        Ok(NamesPage::build(Arc::clone(&self.usage), names, Arc::clone(&self.pricing)))
    }

    pub fn model(&self, name: &str) -> Option<&ShownModel> {
        self.models.iter().find(|m| m.name == name)
    }
}

fn shown_models(usage: &NameUsage, names: &ModelNames) -> Vec<ShownModel> {
    /// What one raw name adds to one model over one stretch.
    #[derive(Default)]
    struct Part {
        sources: HashMap<u32, i64>,
        tokens: i64,
        calls: i64,
        first: i64,
        last: i64,
    }
    let stretches: Vec<_> = usage.raws.iter().map(|raw| names.stretches(raw)).collect();
    let mut parts: BTreeMap<(u32, usize), Part> = BTreeMap::new();
    for u in &usage.uses {
        let at = stretches[u.raw as usize].iter().rposition(|s| s.from <= u.first).unwrap_or(0);
        let p = parts.entry((u.raw, at)).or_insert_with(|| Part { first: u.first, last: u.last, ..Part::default() });
        *p.sources.entry(u.source).or_default() += u.tokens;
        p.tokens += u.tokens;
        p.calls += u.calls;
        p.first = p.first.min(u.first);
        p.last = p.last.max(u.last);
    }
    let mut models: HashMap<String, ShownModel> = HashMap::new();
    for ((raw, at), part) in parts {
        let s = &stretches[raw as usize][at];
        let raw = &usage.raws[raw as usize];
        // As every page reads it: hidden by the name it shows, or by its own.
        let by_raw = names.hidden.contains(raw) && !names.hidden.contains(&s.name);
        let name = if by_raw { raw } else { &s.name };
        let m = models.entry(name.clone()).or_insert_with(|| ShownModel {
            name: name.clone(),
            hidden: names.hidden.contains(name),
            raws: Vec::new(),
            tokens: 0,
            calls: 0,
            first: part.first,
            last: part.last,
        });
        m.tokens += part.tokens;
        m.calls += part.calls;
        m.first = m.first.min(part.first);
        m.last = m.last.max(part.last);
        let mut sources: Vec<(u32, i64)> = part.sources.into_iter().collect();
        sources.sort_by_key(|&(s, tokens)| (std::cmp::Reverse(tokens), s));
        m.raws.push(RawName {
            raw: raw.clone(),
            from: (s.from > 0).then_some(s.from),
            until: (s.until < ALIAS_OPEN_END).then_some(s.until),
            sources: sources.into_iter().map(|(s, _)| usage.sources[s as usize].clone()).collect(),
            tokens: part.tokens,
            calls: part.calls,
            first: part.first,
            last: part.last,
        });
    }
    let mut models: Vec<ShownModel> = models.into_values().collect();
    for m in &mut models {
        m.raws.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.raw.cmp(&b.raw)).then(a.first.cmp(&b.first)));
    }
    models.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
    models
}

/// What to offer: a visible model nobody has touched (one raw name, shown as
/// itself) whose name is another's but for its provider or variant, or one
/// that reads like a harness's own label. Anything turned down stays down.
fn suggestions(models: &[ShownModel], names: &ModelNames) -> Vec<Suggestion> {
    let visible: Vec<&ShownModel> = models.iter().filter(|m| !m.hidden).collect();
    let untouched = |m: &ShownModel| m.raws.len() == 1 && m.raws[0].raw == m.name && !m.raws[0].dated();
    let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, m) in visible.iter().enumerate() {
        let keys: HashSet<String> =
            m.raws.iter().filter(|r| !r.dated()).map(|r| r.raw.as_str()).chain([m.name.as_str()]).map(names::twin_key).collect();
        for key in keys {
            by_key.entry(key).or_default().push(i);
        }
    }
    let mut out = Vec::new();
    for (i, m) in visible.iter().enumerate().filter(|(_, m)| untouched(m)) {
        let key = names::twin_key(&m.name);
        // Into the twin that is already a merge, else the plain spelling,
        // else the bigger.
        let plain = |m: &ShownModel| crate::pricing::normalize_model(&m.name).replace(['.', '_', ':'], "-") == key;
        let rank = |&j: &usize| (!untouched(visible[j]), plain(visible[j]), visible[j].tokens, std::cmp::Reverse(j));
        let twin = by_key[&key].iter().copied().max_by_key(rank).filter(|&j| j != i).map(|j| visible[j].name.clone());
        let offer = match twin {
            Some(into) => Suggestion { name: m.name.clone(), into: Some(into) },
            None if names::looks_made_up(&m.name) => Suggestion { name: m.name.clone(), into: None },
            None => continue,
        };
        if !names.refused.contains(&(offer.name.clone(), offer.into.clone().unwrap_or_default())) {
            out.push((m.last, offer));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    out.into_iter().map(|(_, s)| s).collect()
}

pub fn names_page(store: &Store) -> DbResult<NamesPage> {
    Ok(NamesPage::build(Arc::new(name_usage(store)?), store.model_names()?, store.pricing()))
}

fn name_usage(store: &Store) -> DbResult<NameUsage> {
    let cache = RollupCache::get(store)?;
    let win = cache.window(store, None)?;
    let tz = TimeZone::system();
    let local_day_with = |ms: i64| -> i32 {
        let date = Timestamp::from_millisecond(ms)
            .map(|t| t.to_zoned(tz.clone()).date())
            .unwrap_or(EPOCH);
        EPOCH.until(date).map_or(0, |s| s.get_days())
    };

    let mut usage = NameUsage::default();
    let mut raw_map = vec![u32::MAX; cache.raw_models.len()];
    let mut src_map = vec![u32::MAX; cache.sources.len()];
    let mut days: HashMap<i64, i32> = HashMap::new();
    let mut uses: BTreeMap<(u32, u32, i32, i64), Use> = BTreeMap::new();

    win.for_each_all(|r| {
        if r.raw_model == 0 || cache.raw_models[r.raw_model as usize].is_empty() {
            return;
        }
        let raw = {
            let slot = &mut raw_map[r.raw_model as usize];
            if *slot == u32::MAX {
                *slot = usage.raws.len() as u32;
                usage.raws.push(cache.raw_models[r.raw_model as usize].clone());
            }
            *slot
        };
        let source = {
            let slot = &mut src_map[r.source as usize];
            if *slot == u32::MAX {
                *slot = usage.sources.len() as u32;
                usage.sources.push(cache.sources[r.source as usize].clone());
            }
            *slot
        };
        let side = cache.alias_side(r.raw_model, r.min_ts);
        let day = *days
            .entry(r.min_ts.div_euclid(3_600_000))
            .or_insert_with(|| local_day_with(r.min_ts));
        let u = uses.entry((raw, source, day, side)).or_insert(Use {
            raw,
            source,
            day,
            tokens: 0,
            calls: 0,
            first: r.min_ts,
            last: r.max_ts,
        });
        u.tokens += r.tokens();
        u.calls += r.n as i64;
        u.first = u.first.min(r.min_ts);
        u.last = u.last.max(r.max_ts);
    });
    usage.uses = uses.into_values().collect();
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Source, UsageEvent};

    const DAY: i64 = 86_400_000;
    const T0: i64 = 1_790_000_000_000;

    fn event(id: &str, source: Source, model: &str, ts: i64, input: i64) -> UsageEvent {
        UsageEvent {
            source,
            source_event_id: id.into(),
            ts,
            session_id: None,
            project: None,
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
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        }
    }

    #[test]
    fn a_models_price_says_whose_it_is() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store
            .insert_events(&[
                event("1", Source::WackCode, "claude-opus-5-5-high", T0, 900),
                event("2", Source::WackCode, "house-private", T0, 500),
                event("3", Source::WackCode, "claude-fable-77", T0, 400),
                event("4", Source::WackCode, "deepseek-v4.1-flash", T0, 300),
                event("5", Source::WackCode, "house-model", T0, 200),
            ])
            .unwrap();
        store.change_names(&NameChange::Merge { names: vec!["house-private".into()], into: "claude-sonnet-5-5".into() }).unwrap();
        let page = names_page(&store).unwrap();
        let price = |name: &str| page.price(page.model(name).unwrap()).map(|p| (p.by, p.exact));
        assert_eq!(price("claude-opus-5-5-high"), Some((By::ModelsDev, true)));
        assert_eq!(price("claude-sonnet-5-5"), Some((By::ModelsDev, true)), "priced as what it is shown as");
        assert_eq!(price("claude-fable-77").map(|p| p.1), Some(false), "the closest one known");
        assert_eq!(price("deepseek-v4.1-flash"), Some((By::File, true)), "TokenTrail's own");
        assert_eq!(price("house-model"), None);
        assert_eq!(page, names_page(&store).unwrap(), "nothing new to draw");
    }

    fn store() -> Store {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store
            .insert_events(&[
                event("1", Source::ClaudeCode, "claude-opus-5-5", T0, 900),
                event("2", Source::WackCode, "claude-opus-5-5", T0 + DAY, 100),
                event("3", Source::Devin, "devin/claude-opus-5.5-high", T0 + 2 * DAY, 40),
                event("4", Source::WackCode, "flash", T0, 10),
                event("5", Source::WackCode, "flash", T0 + 3 * DAY, 20),
                event("6", Source::WackCode, "flash", T0 + 6 * DAY, 30),
                event("7", Source::Codex, "codex-auto-title", T0 + 4 * DAY, 1),
            ])
            .unwrap();
        store
    }

    fn list(page: &NamesPage) -> Vec<(&str, i64, usize)> {
        page.models.iter().map(|m| (m.name.as_str(), m.tokens, m.raws.len())).collect()
    }

    /// The page's own answer to a change is what the store then says.
    fn check(store: &Store, page: &NamesPage, change: NameChange) -> NamesPage {
        let shown = page.with(&change).unwrap();
        store.change_names(&change).unwrap();
        let stored = names_page(store).unwrap();
        assert_eq!(shown.names, stored.names, "{change:?}");
        assert_eq!(shown.models, stored.models, "{change:?}");
        assert_eq!(shown.suggestions, stored.suggestions, "{change:?}");
        stored
    }

    #[test]
    fn every_change_shows_at_once_what_the_store_will_say() {
        let store = store();
        let page = names_page(&store).unwrap();
        assert_eq!(
            list(&page),
            [("claude-opus-5-5", 1000, 1), ("flash", 60, 1), ("devin/claude-opus-5.5-high", 40, 1), ("codex-auto-title", 1, 1)]
        );
        let twin = Suggestion { name: "devin/claude-opus-5.5-high".into(), into: Some("claude-opus-5-5".into()) };
        let label = Suggestion { name: "codex-auto-title".into(), into: None };
        assert_eq!(page.suggestions, [label.clone(), twin.clone()]);

        let page = check(&store, &page, NameChange::Answer { items: vec![label, twin], yes: true });
        assert!(page.suggestions.is_empty());
        assert!(page.model("codex-auto-title").unwrap().hidden);
        let opus = page.model("claude-opus-5-5").unwrap();
        assert_eq!((opus.tokens, opus.calls, opus.raws.len()), (1040, 3, 2));
        assert_eq!(opus.raws[0].sources, ["claude_code", "wackcode"]);

        // Taken back out, it is not offered again.
        let page = check(&store, &page, NameChange::Separate { raw: "devin/claude-opus-5.5-high".into() });
        assert!(page.suggestions.is_empty() && page.models.len() == 4);

        // A floating name split at a local midnight, then moved, then rejoined.
        let (at, to) = (day_start(local_day(T0 + 2 * DAY)), day_start(local_day(T0 + 5 * DAY)));
        let page = check(&store, &page, NameChange::Split { raw: "flash".into(), at, name: "flash-2".into() });
        assert_eq!((page.model("flash").unwrap().tokens, page.model("flash-2").unwrap().tokens), (10, 50));
        assert_eq!(page.model("flash").unwrap().raws[0].until, Some(at));
        let page = check(&store, &page, NameChange::MoveSplit { raw: "flash".into(), at, to });
        assert_eq!((page.model("flash").unwrap().tokens, page.model("flash-2").unwrap().tokens), (30, 30));
        let page = check(&store, &page, NameChange::Merge { names: vec!["flash-2".into()], into: "Flash Two".into() });
        assert_eq!(page.model("Flash Two").unwrap().raws[0].from, Some(to));
        let page = check(&store, &page, NameChange::Unsplit { raw: "flash".into(), at: to });
        assert_eq!(page.model("flash").unwrap().tokens, 60);
        check(&store, &page, NameChange::Hide { name: "flash".into() });
    }

    #[test]
    fn days_run_from_the_first_call_to_the_last() {
        let page = names_page(&store()).unwrap();
        let (first, days) = page.usage.days("flash").unwrap();
        assert_eq!((first, days), (local_day(T0), vec![10, 0, 0, 20, 0, 0, 30]));
        assert!(page.usage.days("nobody").is_none());
        assert_eq!(local_day(day_start(first)), first);
        assert_eq!(local_day(day_start(first) - 1), first - 1);
        assert_eq!(day_date(0), "1970-01-01");
    }
}
