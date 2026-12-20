//! Whether a model's weights are open, so anyone can download them, or kept by
//! their maker. models.dev says so for nearly every model, in the list its
//! prices come from (`Prices::open_weights`); a family can't, since one maker
//! does both (GLM-5.3 is open, GLM-5.4 is not).

use std::collections::HashMap;

use crate::families::family_for;
use crate::models::ModelAlias;
use crate::pricing::Prices;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weights {
    Open,
    Closed,
}

/// Answers for models by the name they are shown as.
pub struct Answers<'a> {
    list: &'a Prices,
    /// The raw names shown as each model.
    raw: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Answers<'a> {
    pub fn new(list: &'a Prices, aliases: &'a [ModelAlias]) -> Self {
        let mut raw: HashMap<&str, Vec<&str>> = HashMap::new();
        for a in aliases {
            raw.entry(&a.canonical).or_default().push(&a.alias);
        }
        Answers { list, raw }
    }

    /// What the list says of the model as it is shown; else of the raw names
    /// shown as it, when those it knows agree; else its family, for makers who
    /// keep their weights. `None` when nobody knows: a stealth model, say.
    pub fn of(&self, shown: &str) -> Option<Weights> {
        let open = self.list.open_weights(shown).or_else(|| {
            let mut said = self.raw.get(shown)?.iter().filter_map(|raw| self.list.open_weights(raw));
            let first = said.next()?;
            said.all(|other| other == first).then_some(first)
        });
        match open {
            Some(true) => Some(Weights::Open),
            Some(false) => Some(Weights::Closed),
            None => keeps_its_weights(shown).then_some(Weights::Closed),
        }
    }
}

/// Makers whose models are closed unless the list says otherwise. OpenAI's open
/// ones say so in their names.
fn keeps_its_weights(shown: &str) -> bool {
    match family_for(shown) {
        "Claude" | "Gemini" | "Grok" | "SWE" => true,
        "GPT" => !shown.to_ascii_lowercase().contains("oss"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::Pricing;
    use Weights::{Closed, Open};

    fn alias(alias: &str, canonical: &str) -> ModelAlias {
        ModelAlias { alias: alias.into(), canonical: canonical.into(), from_ts: 0, until_ts: i64::MAX }
    }

    /// Where a family would have got it wrong, by the names the app shows.
    #[test]
    fn the_list_tells_one_makers_models_apart() {
        let pricing = Pricing::bundled();
        let answers = Answers::new(pricing.list(), &[]);
        for (model, weights) in [
            ("GLM-5.3", Some(Open)),
            ("GLM-5.4", Some(Closed)),
            ("qwen3.8-max", Some(Closed)),
            ("longcat-2.5-preview", Some(Closed)),
            ("muse-spark-open", Some(Open)),
            ("muse-spark-1.3", Some(Closed)),
            ("gpt-oss:120b", Some(Open)),
            ("gemma4:31b", Some(Open)),
            ("deepseek-v4.1-flash:1214", Some(Open)),
            ("claude-opus-5-5", Some(Closed)),
            ("stealth/union-alpha", None),
            ("unknown", None),
        ] {
            assert_eq!(answers.of(model), weights, "{model}");
        }
    }

    #[test]
    fn a_name_the_list_lacks_goes_by_its_raw_names_then_its_family() {
        let pricing = Pricing::bundled();
        let aliases = [
            alias("beam:cloud", "beam-1"),
            alias("glm-5.3", "my mix"),
            alias("glm-5.4", "my mix"),
            alias("glm-5.3", "claude-at-home"),
            alias("stealth/ox-alpha", "nobody knows"),
            alias("step-5-preview", "step-5"),
        ];
        let answers = Answers::new(pricing.list(), &aliases);
        assert_eq!(answers.of("beam-1"), Some(Open));
        assert_eq!(answers.of("my mix"), None, "both kinds are shown as it");
        assert_eq!(answers.of("claude-at-home"), Some(Open), "what ran, before whose name it has");
        assert_eq!(answers.of("nobody knows"), None);
        assert_eq!(answers.of("step-5"), Some(Closed), "the name it is shown as comes first");
        for model in ["swe-2", "swe-2-1", "claude-next-77", "gemini-77-flash", "codex-auto-review"] {
            assert_eq!(answers.of(model), Some(Closed), "{model}");
        }
        assert_eq!(answers.of("gpt-oss-77-giant"), None, "not closed for being a GPT");
    }
}
