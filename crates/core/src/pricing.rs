//! What a call costs at API list prices: an "API-equivalent estimate", never a
//! measure of what a subscription charges.
//!
//! Prices come from two places. models.dev's list arrives through WackCore
//! (`wackcore_catalog::prices`): one is built in, and the app fetches newer
//! ones (`crate::prices`). `pricing/pricing.json` is TokenTrail's own word, for
//! what models.dev lacks or where TokenTrail means something else by the price
//! (DeepSeek's peak rates). For a name a harness recorded:
//!
//! 1. the file, when it names that model;
//! 2. models.dev, when it names that model;
//! 3. the closest broader name in either, the file's on a tie: `claude` covers
//!    a Claude nobody has heard of yet.
//!
//! Naming a model ignores the endings that don't change which model it is (an
//! effort, `-free`, `:cloud`, a date or build), as `wackcore_catalog::prices::forms`
//! lists them. So `claude-opus-4` in the file names `claude-opus-4-20250514`,
//! but is only the broader name of `claude-opus-4-8`, which models.dev names.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

pub use wackcore_catalog::prices::{Price, Prices, Rates};
use wackcore_catalog::prices::{self, forms, spell, Listed, Was};

#[cfg(test)]
use crate::models::Source;
use crate::models::UsageEvent;

const PRICING_JSON: &str = include_str!("../pricing/pricing.json");

/// Moves when the rules in this file change what a name costs, so the history
/// is priced again (see `Pricing::fingerprint`).
const RULES: u64 = 1;

// ── the file ────────────────────────────────────────────────────────────────

/// USD per million tokens. Every rate is written out: what it says is what is
/// billed, a cache write at 0 included.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
struct FileRates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    /// Cache creation at the 1-hour TTL, where the provider prices it separately
    /// (Anthropic: 2x input where the 5-minute write is 1.25x). Missing means
    /// the family makes no distinction, and 1-hour writes price as 5-minute ones.
    #[serde(default)]
    cache_write_1h: Option<f64>,
}

impl From<FileRates> for Price {
    fn from(r: FileRates) -> Self {
        let rates = Rates {
            input: r.input,
            output: r.output,
            cache_read: Some(r.cache_read),
            cache_write: Some(r.cache_write),
            cache_write_1h: r.cache_write_1h,
        };
        Price { rates, long: Vec::new() }
    }
}

#[derive(Debug, serde::Deserialize)]
struct Table {
    /// Single names: they say nothing about any other.
    models: HashMap<String, FileRates>,
    /// Names that also stand for whatever starts with them, when nothing
    /// closer does.
    families: Vec<Family>,
}

#[derive(Debug, serde::Deserialize)]
struct Family {
    prefix: String,
    /// Current list price, open-ended. Left out, it is models.dev's, and the
    /// family only remembers what came before.
    #[serde(default)]
    rates: Option<FileRates>,
    /// Earlier prices. models.dev only knows today's, so one it has already
    /// forgotten goes here, with `until` set to the day it ended.
    #[serde(default)]
    history: Vec<Dated>,
}

#[derive(Debug, serde::Deserialize)]
struct Dated {
    /// Exclusive end, UTC: `YYYY-MM-DD` (midnight) or RFC 3339.
    until: String,
    rates: FileRates,
}

/// `pricing.json`, by name as `spell` writes them.
#[derive(Debug, Default)]
struct File {
    names: HashMap<String, Listed>,
    /// The names that also stand for what starts with them, longest first.
    families: Vec<String>,
    /// Earlier prices of names whose price today is models.dev's.
    past: HashMap<String, Vec<Was>>,
}

impl File {
    fn read(json: &str) -> Result<File, String> {
        let table: Table = serde_json::from_str(json).map_err(|e| format!("pricing.json: {e}"))?;
        let mut file = File::default();
        for (name, rates) in table.models {
            file.names.insert(spell(&name), Listed { now: rates.into(), ..Listed::default() });
        }
        for family in table.families {
            let name = spell(&family.prefix);
            let mut was = Vec::new();
            for d in family.history {
                let until = parse_until(&d.until).ok_or_else(|| format!("pricing.json: bad until {:?} for {name}", d.until))?;
                was.push(Was { until: until.max(0) as u64, price: d.rates.into() });
            }
            was.sort_by_key(|w| w.until);
            match family.rates {
                Some(rates) => {
                    file.names.insert(name.clone(), Listed { now: rates.into(), was, ..Listed::default() });
                    file.families.push(name);
                }
                None => {
                    file.past.insert(name, was);
                }
            }
        }
        file.families.sort_by_key(|name| std::cmp::Reverse(name.len()));
        Ok(file)
    }
}

fn file() -> &'static File {
    static FILE: OnceLock<File> = OnceLock::new();
    FILE.get_or_init(|| File::read(PRICING_JSON).expect("embedded pricing.json is valid"))
}

/// Epoch ms of a pricing `until` date; `None` when it is neither form.
fn parse_until(s: &str) -> Option<i64> {
    use time::format_description::well_known::Rfc3339;
    if let Ok(t) = time::OffsetDateTime::parse(s, &Rfc3339) {
        return Some((t.unix_timestamp_nanos() / 1_000_000) as i64);
    }
    let day = time::macros::format_description!("[year]-[month]-[day]");
    let d = time::Date::parse(s, &day).ok()?;
    Some(d.midnight().assume_utc().unix_timestamp() * 1000)
}

/// Strip harness decorations and provider prefixes: "claude-opus-5[ffe]" and
/// "anthropic/claude-sonnet-4.5" both reduce to their family-matchable base
/// (the last path segment, minus any "[suffix]" decoration).
pub fn normalize_model(model: &str) -> String {
    let base = model.rsplit('/').next().unwrap_or(model);
    let base = base.split('[').next().unwrap_or(base);
    base.trim().to_ascii_lowercase()
}

// ── the rules ───────────────────────────────────────────────────────────────

/// Whose price a quote is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// `pricing.json`.
    File,
    ModelsDev,
}

/// What one recorded name costs, now and before.
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub by: By,
    /// Whether the price is for this model, rather than for a broader name.
    pub exact: bool,
    listed: Listed,
}

impl Quote {
    pub fn now(&self) -> &Price {
        &self.listed.now
    }

    /// The price when a call at `ts_ms` (epoch ms) was made.
    pub fn at(&self, ts_ms: i64) -> &Price {
        self.listed.at(ts_ms.max(0) as u64)
    }

    /// API-equivalent cost in USD of one request billed under this quote.
    #[allow(clippy::too_many_arguments)]
    pub fn cost_for(
        &self,
        ts_ms: i64,
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
        cache_write_1h_tokens: Option<i64>,
    ) -> f64 {
        // Some models charge the whole request more once its prompt is long, and
        // a prompt is everything sent, however much of it was cached.
        let prompt = input_tokens + cache_read_tokens + cache_write_tokens;
        let r = self.at(ts_ms).for_prompt(prompt.max(0) as u64);
        // Where no cache price is listed, cached tokens bill as the input they are.
        let read = r.cache_read.unwrap_or(r.input);
        let write = r.cache_write.unwrap_or(r.input);
        // output_tokens includes output-billable reasoning at every source (the
        // stored invariant), so no source adds its reasoning column on top.
        // cache_write_tokens is the whole cache write; cache_write_1h_tokens is the
        // 1-hour-TTL subset inside it, surcharged to the 1-hour rate where the
        // model carries one (Anthropic: 2x input vs 1.25x). Rows with no
        // recorded split (NULL) price everything at the 5-minute rate — the
        // pre-split approximation, exact for providers without a 1-hour TTL.
        let cw_1h = cache_write_1h_tokens.unwrap_or(0).min(cache_write_tokens);
        (input_tokens as f64 * r.input
            + cache_write_tokens as f64 * write
            + cw_1h as f64 * (r.cache_write_1h.unwrap_or(write) - write)
            + cache_read_tokens as f64 * read
            + output_tokens as f64 * r.output)
            / 1_000_000.0
    }

    pub fn cost_usd(&self, e: &UsageEvent) -> f64 {
        self.cost_for(
            e.ts,
            e.input_tokens,
            e.output_tokens,
            e.cache_read_tokens,
            e.cache_write_tokens,
            e.cache_write_1h_tokens,
        )
    }
}

/// The file and one models.dev list, and what they make of each name.
pub struct Pricing {
    list: Prices,
    /// Every name asked about so far. A history holds a few hundred, and each
    /// is asked about once per call.
    quotes: RwLock<HashMap<String, Option<Arc<Quote>>>>,
}

/// Two with the same list say the same of every name.
impl PartialEq for Pricing {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || self.list == other.list
    }
}

impl std::fmt::Debug for Pricing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pricing({} names)", self.list.names.len())
    }
}

impl Pricing {
    pub fn new(list: Prices) -> Self {
        Pricing { list, quotes: RwLock::default() }
    }

    /// With the list this build came with.
    pub fn bundled() -> Self {
        Pricing::new((*prices::bundled()).clone())
    }

    pub fn list(&self) -> &Prices {
        &self.list
    }

    /// What `model` costs, by the rules above; `None` when nothing covers it.
    pub fn quote(&self, model: &str) -> Option<Arc<Quote>> {
        if let Some(known) = self.quotes.read().unwrap_or_else(|p| p.into_inner()).get(model) {
            return known.clone();
        }
        let found = self.find(model).map(Arc::new);
        self.quotes.write().unwrap_or_else(|p| p.into_inner()).insert(model.to_string(), found.clone());
        found
    }

    fn find(&self, model: &str) -> Option<Quote> {
        // "provider/model" is what most harnesses write; a few write
        // "model/variant", which the whole string still starts with.
        self.look_up(model).or_else(|| if model.contains('/') { self.look_up(&model.replace('/', "-")) } else { None })
    }

    fn look_up(&self, model: &str) -> Option<Quote> {
        let (file, forms) = (file(), forms(model));
        if let Some(listed) = forms.iter().find_map(|name| file.names.get(name)) {
            return Some(Quote { by: By::File, exact: true, listed: listed.clone() });
        }
        if let Some(quote) = forms.iter().find_map(|name| self.listed(name, true)) {
            return Some(quote);
        }
        let whole = forms.first()?.as_str();
        let family = file.families.iter().find(|family| whole.starts_with(family.as_str()));
        // models.dev's has to say which version it is: "mistral-large" there is
        // whichever one is current, and no guide to the next.
        let mut broader = whole;
        let listed = loop {
            broader = match broader.rsplit_once('-') {
                Some((before, _)) if before.contains(|c: char| c.is_ascii_digit()) => before,
                _ => break None,
            };
            if self.list.get(broader).is_some() {
                break Some(broader);
            }
        };
        match (family, listed) {
            (Some(family), Some(listed)) if listed.len() > family.len() => self.listed(listed, false),
            (Some(family), _) => Some(Quote { by: By::File, exact: false, listed: file.names[family].clone() }),
            (None, Some(listed)) => self.listed(listed, false),
            (None, None) => None,
        }
    }

    /// models.dev's price for exactly `name`, after any the file remembers.
    fn listed(&self, name: &str, exact: bool) -> Option<Quote> {
        let mut listed = self.list.get(name)?.clone();
        if let Some(past) = file().past.get(name) {
            let known = past.last().map_or(0, |was| was.until);
            listed.was.retain(|was| was.until > known);
            listed.was.splice(0..0, past.iter().cloned());
        }
        // Free storage is an offer, not a list price: a write is billed as the
        // input it is, as where none is listed.
        for price in std::iter::once(&mut listed.now).chain(listed.was.iter_mut().map(|was| &mut was.price)) {
            for rates in std::iter::once(&mut price.rates).chain(price.long.iter_mut().map(|long| &mut long.rates)) {
                rates.cache_write = rates.cache_write.filter(|write| *write > 0.0);
            }
        }
        Some(Quote { by: By::ModelsDev, exact, listed })
    }

    /// Whether `model` has a price at all.
    pub fn is_priced(&self, model: &str) -> bool {
        self.quote(model).is_some()
    }

    /// API-equivalent cost in USD of one model request at `ts_ms` (epoch ms).
    /// Returns `None` when the model is unknown or missing.
    #[allow(clippy::too_many_arguments)]
    pub fn cost_for(
        &self,
        model: Option<&str>,
        ts_ms: i64,
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
        cache_write_1h_tokens: Option<i64>,
    ) -> Option<f64> {
        let quote = self.quote(model?)?;
        Some(quote.cost_for(
            ts_ms,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cache_write_1h_tokens,
        ))
    }

    pub fn cost_usd(&self, model: Option<&str>, e: &UsageEvent) -> Option<f64> {
        self.cost_for(
            model,
            e.ts,
            e.input_tokens,
            e.output_tokens,
            e.cache_read_tokens,
            e.cache_write_tokens,
            e.cache_write_1h_tokens,
        )
    }

    /// A hash (FNV-1a) of everything a price depends on: the file, the list's
    /// prices and the rules. Startup compares it with a stored watermark to
    /// know when history has to be priced again.
    pub fn fingerprint(&self) -> u64 {
        let list = serde_json::to_string(&self.list.names).unwrap_or_default();
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in RULES.to_le_bytes().iter().copied().chain(PRICING_JSON.bytes()).chain(list.bytes()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a name's tokens are billed at now, however the price says it.
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Billed {
        input: f64,
        output: f64,
        cache_read: f64,
        cache_write: f64,
        cache_write_1h: Option<f64>,
    }

    fn rates_for(model: &str) -> Option<Billed> {
        let pricing = Pricing::bundled();
        let quote = pricing.quote(model)?;
        let r = quote.now().rates;
        Some(Billed {
            input: r.input,
            output: r.output,
            cache_read: r.cache_read.unwrap_or(r.input),
            cache_write: r.cache_write.unwrap_or(r.input),
            cache_write_1h: r.cache_write_1h,
        })
    }

    fn cost_usd(model: Option<&str>, e: &UsageEvent) -> Option<f64> {
        Pricing::bundled().cost_usd(model, e)
    }

    fn event(model: Option<&str>, input: i64, cw: i64, cr: i64, out: i64) -> UsageEvent {
        UsageEvent {
            source: Source::Zcode,
            source_event_id: "x".into(),
            ts: 0,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: model.map(String::from),
            input_tokens: input,
            output_tokens: out,
            reasoning_tokens: None,
            cache_read_tokens: cr,
            cache_write_tokens: cw,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: None, outcome: None, workspace: None, subagent_id: None, mode: None,
        }
    }

    const DAY: i64 = 86_400_000;

    fn list(entries: &[(&str, f64)]) -> Prices {
        let names = entries
            .iter()
            .map(|(name, input)| {
                let rates = Rates { input: *input, output: 1.0, ..Rates::default() };
                (name.to_string(), Listed { now: Price { rates, long: vec![] }, ..Listed::default() })
            })
            .collect();
        Prices { version: prices::VERSION, captured: 0, names, weights: Default::default() }
    }

    #[test]
    fn matches_families() {
        assert!(rates_for("claude-opus-5").is_some());
        assert!(rates_for("Claude-Sonnet-4.5[ffe]").is_some());
        assert!(rates_for("deepseek-v4-flash:0731-cloud").is_some());
        assert!(rates_for("gpt-5.6-luna").is_some());
        assert!(rates_for("totally-unknown-model").is_none());
        assert!(rates_for("").is_none());
    }

    #[test]
    fn the_file_wins_for_what_it_names_and_models_dev_for_the_rest() {
        let pricing = Pricing::new(list(&[
            ("deepseek-flash", 7.0),
            ("deepseek-flash-1214", 7.0),
            ("claude-opus-4-8", 7.0),
            ("claude-opus-9", 7.0),
            ("newcomer-1", 7.0),
            ("newcomer", 7.0),
        ]));
        let who = |model: &str| pricing.quote(model).map(|q| (q.by, q.exact));
        // Peak rates on purpose, for every build and effort of it.
        for model in ["deepseek-flash", "deepseek/deepseek-flash", "deepseek-flash:1214-cloud", "deepseek-flash-high"] {
            assert_eq!(who(model), Some((By::File, true)), "{model}");
        }
        // The file has Opus 4 and a catch-all; neither is Opus 4.8 or 9.
        assert_eq!(who("claude-opus-4-20250514"), Some((By::File, true)));
        assert_eq!(who("claude-opus-4-8"), Some((By::ModelsDev, true)));
        assert_eq!(who("anthropic/claude-opus-9-thinking"), Some((By::ModelsDev, true)));
        // Nobody names these: the closest name covers them.
        assert_eq!(who("claude-opus-9-ultra"), Some((By::ModelsDev, false)));
        assert_eq!(who("claude-novella-1"), Some((By::File, false)));
        assert_eq!(who("newcomer-1-mini"), Some((By::ModelsDev, false)));
        assert_eq!(who("newcomer-2"), None, "a name with no version is no guide to the next");
        assert_eq!(who("who-knows"), None);
        assert_eq!(who(""), None);
    }

    /// What harnesses really write down, each read as the model it is. Which
    /// price that is, is models.dev's business: these only have to be found.
    #[test]
    fn harness_spellings_name_their_model() {
        let pricing = Pricing::bundled();
        for model in [
            "claude-opus-5-5",
            "claude-opus-5.5[ffe]",
            "claude-opus-5-5-20260922",
            "devin/claude-opus-5-5",
            "claude-opus-4-6-thinking",
            "claude-fable-5-1-medium",
            "anthropic/claude-haiku-5.5-20261007",
            "gpt-6.1-sol",
            "openai/gpt-6-luna-2026-09-22",
            "google/gemini-3.8-flash",
            "gemini-3.8-flash-tiered",
            "gemini-4-argon-contributor",
            "gemini-4-hydrogen-tiered-high",
            "gemini-4-helium",
            "GLM-5.3",
            "zai-org/GLM-5.3-Flash",
            "mistral/zai-glm-5-3-flash",
            "glm-5.4:cloud",
            "kimi-k3.1-pro:cloud",
            "moonshotai/kimi-k3.1-pro-highspeed",
            "minimax/MiniMax-M3.1-Flash",
            "minimax-m3-1-flash",
            "meta/muse-ember-1.1:free",
            "muse-spark-1.3-contributor-free",
            "xiaomi/mimo-v2.6-pro",
            "tencent/hy4-preview",
            "longcat-2.5-preview-free",
            "mistralai/mistral-5-flash",
            "subq-savant-1.4",
            "grok-4.7",
            "ergo:cloud",
            "Amazon-FMR/Ergo",
            "bedrock/us.amazon.ergo-1.0",
        ] {
            let quote = pricing.quote(model).unwrap_or_else(|| panic!("no price for {model}"));
            assert_eq!((quote.by, quote.exact), (By::ModelsDev, true), "{model}");
        }
        // A variant nobody lists is its model's.
        for (model, its) in [("gemini-4-neon-d", "gemini-4-neon"), ("gemini-3.8-flash-exp-a", "gemini-3.8-flash"), ("gpt-5.6-sol/long-context", "gpt-5.6-sol")] {
            let quote = pricing.quote(model).unwrap_or_else(|| panic!("no price for {model}"));
            assert_eq!((quote.now(), quote.exact), (pricing.quote(its).unwrap().now(), false), "{model}");
        }
        // Test models, and versions nobody has priced.
        for model in ["mock-model", "design-model", "qa-chat", "compactor", "stealth/ox-alpha", "ergo-2.0", "ergo-unknown", "mistral-large-unknown", "auto"] {
            assert!(pricing.quote(model).is_none(), "{model}");
        }
    }

    #[test]
    fn the_file_only_holds_what_models_dev_would_get_wrong() {
        let list = prices::bundled();
        for (name, kept) in &file().names {
            let Some(listed) = list.get(name) else { continue };
            let (a, b) = (kept.now.rates, listed.now.rates);
            let same = a.input == b.input
                && a.output == b.output
                && a.cache_read == b.cache_read.or(Some(b.input))
                && a.cache_write == b.cache_write.filter(|w| *w > 0.0).or(Some(b.input))
                && a.cache_write_1h == b.cache_write_1h;
            assert!(!same, "{name} repeats models.dev, and would miss its next price: take it out of pricing.json");
        }
        for name in file().past.keys() {
            assert!(list.get(name).is_some(), "{name} has earlier prices and none today");
        }
    }

    #[test]
    fn opus_4_and_its_point_releases_differ() {
        // Opus 4 and 4.1 were $15/$75; 4.5 to 4.8 are $5/$25.
        for (model, input) in [("claude-opus-4-20250514", 15.0), ("claude-opus-4-1", 15.0), ("claude-opus-4-5", 5.0), ("claude-opus-4.8", 5.0)] {
            assert_eq!(rates_for(model).map(|r| r.input), Some(input), "{model}");
        }
    }

    #[test]
    fn argon_keeps_its_launch_price_until_december() {
        // $2/$10 with $0.10 cached input through 30 November 2026, double from
        // then on. models.dev only has the second.
        let cut = parse_until("2026-12-01").unwrap();
        let pricing = Pricing::bundled();
        for model in ["gemini-4-argon", "google/gemini-4-argon-high", "gemini-4-argon-s"] {
            let cost = |ts| pricing.cost_for(Some(model), ts, 1_000_000, 1_000_000, 1_000_000, 0, None).unwrap();
            assert!((cost(cut - 1) - 12.1).abs() < 1e-9 && (cost(cut) - 24.2).abs() < 1e-9, "{model}");
        }
    }

    #[test]
    fn computes_cost() {
        // 1M input + 1M output on a $3/$15 model = $18
        let e = event(Some("claude-sonnet-4.5"), 1_000_000, 0, 0, 1_000_000);
        let cost = cost_usd(e.model.as_deref(), &e).unwrap();
        assert!((cost - 18.0).abs() < 1e-9);
        assert!(cost_usd(None, &e).is_none());
    }

    #[test]
    fn reasoning_is_never_billed_on_top_of_output() {
        // At every source output_tokens already includes output-billable
        // reasoning, so the informational reasoning column must never price
        // again — Antigravity included, since the accounting migration folded
        // its thinking back into output.
        for source in [Source::Antigravity, Source::Gemini, Source::Zcode] {
            let mut e = event(Some("swe-2"), 0, 0, 0, 200);
            e.source = source;
            e.reasoning_tokens = Some(100);
            // 200 output tokens at $15/M = $0.003, regardless of reasoning.
            let cost = cost_usd(e.model.as_deref(), &e).unwrap();
            assert!((cost - 0.003).abs() < 1e-12);
        }
    }

    #[test]
    fn prices_1h_cache_writes_at_the_1h_rate() {
        // claude-opus-5.5: input $4, cache_write (5m) $5, cache_write_1h $8.
        let mut e = event(Some("claude-opus-5.5"), 1_000_000, 1_000_000, 0, 0);
        e.cache_write_1h_tokens = Some(1_000_000);
        // 1M input*4 + the write surcharged to the 1h rate: 1M*(8-5) extra + 1M*5 base = $12
        let cost = cost_usd(e.model.as_deref(), &e).unwrap();
        assert!((cost - 12.0).abs() < 1e-9);
        // No recorded split: everything prices at the 5-minute rate.
        e.cache_write_1h_tokens = None;
        let cost = cost_usd(e.model.as_deref(), &e).unwrap();
        assert!((cost - 9.0).abs() < 1e-9);
    }

    #[test]
    fn a_long_prompt_costs_more_for_the_whole_call() {
        // Haiku 5.5: 5x over 100K tokens, cached ones included.
        let cost = |input, cr, cw, out| cost_usd(Some("claude-haiku-5-5"), &event(None, input, cw, cr, out)).unwrap();
        assert!((cost(100_000, 0, 0, 1_000) - (0.01 + 0.0005)).abs() < 1e-12);
        assert!((cost(100_001, 0, 0, 1_000) - (100_001.0 * 0.5 + 1_000.0 * 2.5) / 1e6).abs() < 1e-12);
        assert!((cost(1, 60_000, 40_000, 0) - (0.5 + 60_000.0 * 0.05 + 40_000.0 * 0.625) / 1e6).abs() < 1e-12);
        let mut hour = event(None, 1, 200_000, 0, 0);
        hour.cache_write_1h_tokens = Some(200_000);
        assert!((cost_usd(Some("claude-haiku-5-5"), &hour).unwrap() - (0.5 + 200_000.0) / 1e6).abs() < 1e-12);
    }

    #[test]
    fn cached_tokens_with_no_price_of_their_own_bill_as_input() {
        let mut prices = list(&[("newcomer-1", 3.0)]);
        let cost = |prices: &Prices| Pricing::new(prices.clone()).cost_for(Some("newcomer-1"), 0, 0, 0, 1_000_000, 1_000_000, Some(1_000_000));
        assert_eq!(cost(&prices), Some(6.0));
        let rates = &mut prices.names.get_mut("newcomer-1").unwrap().now.rates;
        (rates.cache_read, rates.cache_write) = (Some(0.5), Some(0.0));
        assert_eq!(cost(&prices), Some(3.5), "free storage for now is not a list price");
    }

    #[test]
    fn a_price_change_on_models_dev_leaves_earlier_calls_alone() {
        let mut old = list(&[("newcomer-1", 1.0)]);
        old.captured = 100 * DAY as u64;
        let mut new = list(&[("newcomer-1", 2.0)]);
        new.captured = 200 * DAY as u64;
        new.carry(&old);
        let pricing = Pricing::new(new);
        let cost = |day: i64| pricing.cost_for(Some("newcomer-1"), day * DAY, 1_000_000, 0, 0, 0, None);
        assert_eq!((cost(0), cost(199), cost(200)), (Some(1.0), Some(1.0), Some(2.0)));
    }

    #[test]
    fn the_file_remembers_prices_models_dev_forgot() {
        let file = File::read(
            r#"{ "models": {}, "families": [
                { "prefix": "kept-1", "rates": { "input": 5, "output": 1, "cache_read": 1, "cache_write": 0 },
                  "history": [{ "until": "2026-10-17", "rates": { "input": 3, "output": 1, "cache_read": 1, "cache_write": 0 } }] },
                { "prefix": "past.only", "history": [{ "until": "2026-12-01", "rates": { "input": 2, "output": 1, "cache_read": 1, "cache_write": 2 } }] }
            ] }"#,
        )
        .unwrap();
        let cut = parse_until("2026-10-17").unwrap();
        let kept = Quote { by: By::File, exact: true, listed: file.names["kept-1"].clone() };
        assert_eq!((kept.at(cut - 1).rates.input, kept.at(cut).rates.input, kept.now().rates.input), (3.0, 5.0, 5.0));
        assert_eq!(kept.at(i64::MIN).rates.input, 3.0);
        assert!(!file.names.contains_key("past-only") && file.families == ["kept-1"], "its price now is models.dev's");
        assert_eq!(file.past["past-only"][0].until, parse_until("2026-12-01").unwrap() as u64);
        assert!(File::read(r#"{ "models": {}, "families": [{ "prefix": "x", "history": [{ "until": "soon", "rates": { "input": 1, "output": 1, "cache_read": 1, "cache_write": 1 } }] }] }"#).is_err());
    }

    #[test]
    fn workbuddy_models_price() {
        // WorkBuddy writes the name on the call. Its free tier of Hy4 flash is
        // the same model, so it carries the list price like any other source.
        let kimi = rates_for("kimi-k3.2-flash").unwrap();
        assert_eq!((kimi.input, kimi.output, kimi.cache_read), (0.3, 1.2, 0.006));
        // The rest of its catalogue is on models.dev, its free tier of Hy4
        // flash included, as the model it is.
        let flash = rates_for("hy4-flash").unwrap();
        assert_eq!((flash.input, flash.output, flash.cache_read), (0.07, 0.281, 0.003));
        assert_eq!(rates_for("hy4-flash-free"), Some(flash));
        let m4 = rates_for("minimax-m4").unwrap();
        assert_eq!((m4.input, m4.output, m4.cache_read), (0.8, 3.1, 0.05));
        // A model WorkBuddy lends from another maker keeps that maker's list price.
        assert_eq!(rates_for("deepseek-v4.1-flash").map(|r| r.input), Some(0.3));
        // The ids of its Fast and Max picks name no model of their own.
        assert!(rates_for("max-model").is_none());
    }

    #[test]
    fn deepseek_v41_flash_prices() {
        // V4.1 Flash lists at $0.15/$0.60 off-peak and 2x at peak; the table
        // carries peak rates like the other deepseek entries. "deepseek-flash"
        // is the official model ID, "deepseek-v4.1-flash" the version-style
        // spelling, and the retired deepseek-v4-flash / -vision-exp names now
        // route to V4.1 Flash at the same price.
        assert_eq!(rates_for("deepseek-flash").map(|r| r.input), Some(0.3));
        assert_eq!(rates_for("deepseek-flash").map(|r| r.output), Some(1.2));
        assert_eq!(rates_for("deepseek-flash").map(|r| r.cache_read), Some(0.006));
        assert_eq!(rates_for("deepseek-flash").map(|r| r.cache_write), Some(0.3));
        assert_eq!(rates_for("deepseek-v4.1-flash:0908-cloud").map(|r| r.input), Some(0.3));
        // DeepSeek Harness writes the build suffix the same way.
        assert_eq!(rates_for("deepseek-v4.1-flash:1017").map(|r| r.input), Some(0.3));
        assert_eq!(rates_for("deepseek/deepseek-flash").map(|r| r.output), Some(1.2));
        assert_eq!(rates_for("deepseek-v4-flash:0731-cloud").map(|r| r.input), Some(0.3));
        assert_eq!(rates_for("deepseek-v4-flash-vision-exp").map(|r| r.output), Some(1.2));
        // The $0 free variant keeps its exact-model override over the family.
        assert_eq!(rates_for("deepseek-v4-flash-free").map(|r| r.input), Some(0.0));
        // A DeepSeek nobody lists keeps the catch-all rate.
        assert_eq!(rates_for("deepseek-unheard-of").map(|r| r.input), Some(0.44));
    }

    #[test]
    fn swe_2_prices() {
        // Cognition's SWE-2 (all reasoning-effort variants: swe-2-high/max/
        // medium) lists at $3/$15 with $0.30 cached input; Devin reports no
        // cache-creation tokens, and Cognition lists no cache-write rate.
        assert_eq!(rates_for("swe-2-high").map(|r| r.input), Some(3.0));
        assert_eq!(rates_for("swe-2-max").map(|r| r.output), Some(15.0));
        assert_eq!(rates_for("swe-2-medium").map(|r| r.cache_read), Some(0.3));
        assert_eq!(rates_for("swe-2-medium").map(|r| r.cache_write), Some(0.0));
        // Reasoning-effort suffixes and provider-prefixed spellings resolve.
        assert_eq!(rates_for("swe-2-high-2026-09-16").map(|r| r.input), Some(3.0));
        assert_eq!(rates_for("windsurf/swe-2-max").map(|r| r.output), Some(15.0));
        // Older SWE-1.x generations don't adopt the SWE-2 rates.
        assert_eq!(rates_for("swe-1-6-slow").map(|r| r.input), Some(0.5));
        assert_eq!(rates_for("swe-1-7").map(|r| r.input), Some(0.5));
    }

    #[test]
    fn swe_1_x_prices() {
        // SWE-1.6 (base / fast / slow effort variants) lists at $0.50/$2.50
        // with $0.20 cached input and no cache-write rate.
        assert_eq!(rates_for("swe-1-6").map(|r| r.input), Some(0.5));
        assert_eq!(rates_for("swe-1-6-fast").map(|r| r.output), Some(2.5));
        assert_eq!(rates_for("swe-1-6-slow").map(|r| r.cache_read), Some(0.2));
        assert_eq!(rates_for("swe-1-6-slow").map(|r| r.cache_write), Some(0.0));
        assert_eq!(rates_for("windsurf/swe-1-6-fast").map(|r| r.input), Some(0.5));
        // SWE-1.7 base carries the same rates as 1.6.
        assert_eq!(rates_for("swe-1-7").map(|r| r.input), Some(0.5));
        assert_eq!(rates_for("swe-1-7-medium").map(|r| r.output), Some(2.5));
        // SWE-1.7 Lightning (Cerebras-served) is far pricier: $2.50/$12.50
        // with $1.00 cached input; its prefix must outrank plain swe-1-7.
        assert_eq!(rates_for("swe-1-7-lightning").map(|r| r.input), Some(2.5));
        assert_eq!(rates_for("swe-1-7-lightning").map(|r| r.output), Some(12.5));
        assert_eq!(rates_for("swe-1-7-lightning-medium").map(|r| r.cache_read), Some(1.0));
        assert_eq!(rates_for("swe-1-7-lightning-2026-08-01").map(|r| r.output), Some(12.5));
        assert_eq!(rates_for("windsurf/swe-1-7-lightning").map(|r| r.input), Some(2.5));
    }

    #[test]
    fn muse_spark_prices() {
        // Muse Spark 1.2 (and the identically-priced 1.1) via the family prefix.
        assert_eq!(rates_for("muse-spark-1.2").map(|r| r.input), Some(1.25));
        assert_eq!(rates_for("muse-spark-1.2").map(|r| r.output), Some(4.25));
        assert_eq!(rates_for("meta/muse-spark-1.2").map(|r| r.cache_read), Some(0.15));
        assert_eq!(rates_for("muse-spark-1.1").map(|r| r.input), Some(1.25));
    }

    #[test]
    fn longcat_2_0_prices() {
        // LongCat-2.0 (Meituan) lists at $0.75/$2.95 with $0.015 cached input;
        // models.dev has its offer.
        let r = rates_for("meituan/longcat-2.0").unwrap();
        assert_eq!((r.input, r.output, r.cache_read, r.cache_write), (0.75, 2.95, 0.015, 0.75));
    }

    #[test]
    fn step_5_preview_prices() {
        // StepFun Step 5 Preview lists at $1/$2.70 with $0.05 cached input;
        // cache writes are undocumented and bill at the uncached input rate.
        assert_eq!(rates_for("step-5-preview").map(|r| r.input), Some(1.0));
        assert_eq!(rates_for("step-5-preview").map(|r| r.output), Some(2.7));
        assert_eq!(rates_for("step-5-preview").map(|r| r.cache_read), Some(0.05));
        assert_eq!(rates_for("step-5-preview").map(|r| r.cache_write), Some(1.0));
        // The provider-prefixed OpenRouter spelling resolves via the family.
        assert_eq!(rates_for("stepfun/step-5-preview").map(|r| r.output), Some(2.7));
        // A speculative step-5 catch-all (preview rates until StepFun
        // publishes launch pricing) covers the out-of-preview spelling and
        // variants; it sits after step-5-preview so the preview keeps its
        // own entry if the rates later diverge.
        assert_eq!(rates_for("step-5").map(|r| r.input), Some(1.0));
        assert_eq!(rates_for("step-5").map(|r| r.output), Some(2.7));
        assert_eq!(rates_for("step-5-max").map(|r| r.cache_read), Some(0.05));
        assert_eq!(rates_for("stepfun/step-5").map(|r| r.output), Some(2.7));
    }

    #[test]
    fn beam_1_prices() {
        // Reflection Beam 1.0 (501B total / 23B active MoE) lists at
        // $1/$3 with $0.10 cached input (the full-precision reference
        // rate; quantized/discounted host endpoints go lower). No
        // cache-write rate is published, so writes bill at the uncached
        // input rate, as for the other entries with undocumented writes.
        assert_eq!(rates_for("beam-1.0-501b-a23b").map(|r| r.input), Some(1.0));
        assert_eq!(rates_for("beam-1.0-501b-a23b").map(|r| r.output), Some(3.0));
        assert_eq!(rates_for("beam-1.0-501b-a23b").map(|r| r.cache_read), Some(0.1));
        assert_eq!(rates_for("beam-1.0-501b-a23b").map(|r| r.cache_write), Some(1.0));
        // Provider-prefixed spellings resolve via the family.
        assert_eq!(rates_for("reflection/beam-1.0-501b-a23b").map(|r| r.output), Some(3.0));
        assert_eq!(rates_for("together_ai/reflection/beam-1.0-501b-a23b").map(|r| r.input), Some(1.0));
    }

    #[test]
    fn pricing_until_dates_parse() {
        assert_eq!(parse_until("1970-01-02"), Some(86_400_000));
        assert_eq!(parse_until("1970-01-01T00:00:01Z"), Some(1000));
        assert_eq!(parse_until("Oct 17"), None);
    }

    #[test]
    fn fingerprint_follows_the_prices() {
        let of = |entries: &[(&str, f64)]| Pricing::new(list(entries)).fingerprint();
        assert_eq!(of(&[("a-1", 1.0)]), of(&[("a-1", 1.0)]));
        assert_ne!(of(&[("a-1", 1.0)]), of(&[("a-1", 2.0)]));
        let mut later = list(&[("a-1", 1.0)]);
        later.captured = 9;
        assert_eq!(Pricing::new(later).fingerprint(), of(&[("a-1", 1.0)]), "a list that only got newer changes nothing");
    }
}
