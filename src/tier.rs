//! Parameter-size tiers: the only thing prompt style depends on.
//!
//! Proompt v1 styled prompts per model profile; v2 styles them per **tier** so
//! the behaviour generalises to any model. All tier differences live in the
//! single [`TIER_TABLE`] below — no `if tier == …` branches anywhere else.
//!
//! The rule of thumb baked into the table (from the v2 goal) is a hypothesis,
//! not a proven law: small models get shorter, more explicit, more rigidly
//! structured instructions; frontier models get richer context and looser
//! structure. The numbers are tunable — measure real outputs before trusting
//! them (see docs/build-perf.md).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Prompt-style tier. Names are fixed by the v2 goal; sizes are mapped by
/// [`tier_from_params`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    /// Small local models (up to about 10B parameters).
    LocalSmall,
    /// Mid-size local models (about 10B to 40B parameters).
    LocalMedium,
    /// Large local models (above about 40B parameters).
    LocalHigh,
    /// Hosted frontier models; not size-based.
    Frontier,
}

impl Tier {
    pub const VALUES: &'static [&'static str] = &["local-small", "local-medium", "local-high", "frontier"];

    /// Tier used when neither `--tier`/`--params`, `[target] tier`, nor a
    /// mappable legacy `[target] profile` is given. Chosen to match the
    /// default target profile `qwen4-35b-a3b/base` (35B -> local-medium).
    pub const DEFAULT: Tier = Tier::LocalMedium;

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalSmall => "local-small",
            Self::LocalMedium => "local-medium",
            Self::LocalHigh => "local-high",
            Self::Frontier => "frontier",
        }
    }

    /// The tier's full contract: budgets and style. See [`TIER_TABLE`].
    pub fn spec(self) -> &'static TierSpec {
        TIER_TABLE.iter().find(|s| s.tier == self).expect("every tier has a table entry")
    }
}

impl FromStr for Tier {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        match s {
            "local-small" => Ok(Self::LocalSmall),
            "local-medium" => Ok(Self::LocalMedium),
            "local-high" => Ok(Self::LocalHigh),
            "frontier" => Ok(Self::Frontier),
            _ => Err(format!("invalid tier '{s}'; expected one of: {}", Self::VALUES.join(", "))),
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One tier's complete prompt contract. Every cross-tier difference in the
/// codebase is a field of this struct, set once per tier in [`TIER_TABLE`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TierSpec {
    pub tier: Tier,
    /// Inclusive upper bound of the parameter range, in billions.
    /// `None` for tiers that are not size-based (frontier).
    pub max_params_b: Option<u32>,
    /// Inclusive lower bound of the parameter range, in billions.
    pub min_params_b: Option<u32>,
    /// One-line size description used in prompts and `proompt models`.
    pub size_description: &'static str,
    /// Hard limit for the generated prompt, in Unicode scalar values.
    /// Tunable: measured output sizes in docs/build-perf.md.
    pub max_prompt_chars: usize,
    /// Default generator output budget per request. Tunable.
    pub max_output_tokens: u32,
    /// Guidance size for one context snippet (characters). Tunable.
    pub max_context_chars: usize,
    /// How many context snippets the target is told to work with. Tunable.
    pub max_context_snippets: usize,
    /// Structure strictness guidance.
    pub structure: &'static str,
    /// Instruction explicitness guidance.
    pub explicitness: &'static str,
    /// Verbosity tilt for this tier (the user's `--verbosity` still wins).
    pub verbosity: &'static str,
    /// Per-tier instruction guidance, appended to the generator prompt.
    pub guidance: &'static [&'static str],
}

/// The one config table. Reordering or retuning a tier means editing one row.
pub const TIER_TABLE: &[TierSpec] = &[
    TierSpec {
        tier: Tier::LocalSmall,
        max_params_b: Some(10),
        min_params_b: None,
        size_description: "up to about 10B parameters",
        max_prompt_chars: 349,
        max_output_tokens: 1024,
        max_context_chars: 600,
        max_context_snippets: 2,
        structure: "Use a rigid structure: one task sentence, then short labelled sections, then the output format.",
        explicitness: "Be explicit: state every constraint, an output format, an explicit length limit, and a stop condition.",
        verbosity: "Favour minimal output.",
        guidance: &[
            "Keep the instruction short and focused; split complex work into sequential steps.",
            "Limit simultaneous constraints and restate the few that matter most.",
            "State an explicit stop condition and output limit to avoid repetitive reasoning.",
            "Ask the model to verify factual claims against provided context and to say when unsure.",
            "Use English unless another language is explicitly required.",
            "Prefer concrete, checkable requirements over broad quality adjectives.",
        ],
    },
    TierSpec {
        tier: Tier::LocalMedium,
        max_params_b: Some(40),
        min_params_b: Some(10),
        size_description: "about 10B to 40B parameters",
        max_prompt_chars: 499,
        max_output_tokens: 2048,
        max_context_chars: 1200,
        max_context_snippets: 4,
        structure: "Use a clear structure: core task first, then compact bullet points or labelled sections for requirements and constraints.",
        explicitness: "Be explicit about the important constraints and the expected output format.",
        verbosity: "Favour concise output.",
        guidance: &[
            "Put the core task in the first sentence.",
            "Use short, direct, imperative sentences.",
            "Group requirements and constraints as compact bullet points or labelled sections.",
            "State the expected output format and an explicit length limit; mid-size models tend to elaborate.",
            "Avoid filler, politeness phrases, and repeated instructions.",
            "Avoid contradictory or ambiguous instructions.",
        ],
    },
    TierSpec {
        tier: Tier::LocalHigh,
        max_params_b: None,
        min_params_b: Some(40),
        size_description: "above about 40B parameters",
        max_prompt_chars: 799,
        max_output_tokens: 4096,
        max_context_chars: 2400,
        max_context_snippets: 6,
        structure: "Use a clear structure, but the model may organise details; avoid over-formatting.",
        explicitness: "State requirements and constraints; leave wording and ordering to the model.",
        verbosity: "Be concise but complete.",
        guidance: &[
            "Put the core task in the first sentence.",
            "State the expected output format; add length limits only where they matter.",
            "Use the supplied context liberally and ask the model to ground claims in it.",
            "Avoid filler, politeness phrases, and repeated instructions.",
            "Avoid contradictory or ambiguous instructions.",
        ],
    },
    TierSpec {
        tier: Tier::Frontier,
        max_params_b: None,
        min_params_b: None,
        size_description: "hosted frontier model, not size-based",
        max_prompt_chars: 1199,
        max_output_tokens: 8192,
        max_context_chars: 4800,
        max_context_snippets: 10,
        structure: "Loose structure: give the objective and the constraints, not the method.",
        explicitness: "Minimal scaffolding: state what success looks like and trust the model's judgement.",
        verbosity: "As long as the task needs; do not trim for its own sake.",
        guidance: &[
            "State the objective, key constraints, and success criteria; leave the method open.",
            "Richer context is welcome; organise it clearly but do not over-structure the instruction.",
            "Avoid over-constraining: fine wording demands cost more than they save on a frontier model.",
            "Ask for assumptions to be surfaced rather than guessed silently.",
        ],
    },
];

/// Map a parameter size like `7b`, `35b`, or `700m` to a tier.
///
/// Boundaries (proposed in the v2 goal, tunable): up to about 10B is
/// `local-small`, about 10B to 40B is `local-medium`, above about 40B is
/// `local-high`. Suffix `b`/`B` = billions, `m`/`M` = millions; a bare number
/// is read as billions.
pub fn tier_from_params(params: &str) -> Result<Tier> {
    let params = params.trim();
    let (digits, unit) =
        params.split_at(params.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(params.len()));
    let value: f64 = digits
        .parse()
        .map_err(|_| Error::Config(format!("invalid --params '{params}'; expected a size like 7b or 700m")))?;
    let billions = match unit {
        "" | "b" | "B" => value,
        "m" | "M" => value / 1000.0,
        _ => {
            return Err(Error::Config(format!(
                "invalid --params '{params}'; expected a size like 7b or 700m (suffix b = billions, m = millions)"
            )))
        }
    };
    if billions <= 0.0 {
        return Err(Error::Config(format!("invalid --params '{params}'; size must be positive")));
    }
    Ok(tier_for_billions(billions))
}

/// Tier for a parameter count in billions. Boundaries as in [`tier_from_params`].
pub fn tier_for_billions(billions: f64) -> Tier {
    if billions <= 10.0 {
        Tier::LocalSmall
    } else if billions <= 40.0 {
        Tier::LocalMedium
    } else {
        Tier::LocalHigh
    }
}

/// Legacy mapping from a model-profile family id to a tier, for the
/// deprecation path (old `[target] profile = "<family>/<variant>"` configs).
///
/// A `<n>b` segment in the family id wins (`qwen4-35b-a3b` -> 35B ->
/// local-medium). Failing that, a family named `…-mini` is treated as
/// `local-small` (assumption; `inkling-2-mini` has no size in its id).
/// `None` means "could not map" — the caller falls back to the default tier
/// with a warning rather than dropping the option silently.
pub fn tier_for_family(family: &str) -> Option<Tier> {
    for token in family.split(['-', '/', '.']) {
        let lower = token.to_ascii_lowercase();
        let (digits, unit) =
            lower.split_at(lower.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(lower.len()));
        if unit == "b" || unit == "m" {
            if let Ok(value) = digits.parse::<f64>() {
                let billions = if unit == "b" { value } else { value / 1000.0 };
                if billions > 0.0 {
                    return Some(tier_for_billions(billions));
                }
            }
        }
    }
    if family.to_ascii_lowercase().contains("mini") {
        return Some(Tier::LocalSmall);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_map_to_tiers_at_the_boundaries() {
        assert_eq!(tier_from_params("1b").unwrap(), Tier::LocalSmall);
        assert_eq!(tier_from_params("7b").unwrap(), Tier::LocalSmall);
        assert_eq!(tier_from_params("10b").unwrap(), Tier::LocalSmall);
        assert_eq!(tier_from_params("700m").unwrap(), Tier::LocalSmall);
        assert_eq!(tier_from_params("10.5b").unwrap(), Tier::LocalMedium);
        assert_eq!(tier_from_params("35b").unwrap(), Tier::LocalMedium);
        assert_eq!(tier_from_params("35B").unwrap(), Tier::LocalMedium);
        assert_eq!(tier_from_params("40b").unwrap(), Tier::LocalMedium);
        assert_eq!(tier_from_params("41b").unwrap(), Tier::LocalHigh);
        assert_eq!(tier_from_params("70b").unwrap(), Tier::LocalHigh);
        assert_eq!(tier_from_params("405b").unwrap(), Tier::LocalHigh);
        assert_eq!(tier_from_params("35").unwrap(), Tier::LocalMedium); // bare number = billions
    }

    #[test]
    fn bad_params_are_errors() {
        assert!(tier_from_params("abc").is_err());
        assert!(tier_from_params("7x").is_err());
        assert!(tier_from_params("").is_err());
        assert!(tier_from_params("0b").is_err());
        assert!(tier_from_params("-3b").is_err());
    }

    #[test]
    fn legacy_families_map_to_tiers() {
        assert_eq!(tier_for_family("qwen4-35b-a3b"), Some(Tier::LocalMedium));
        assert_eq!(tier_for_family("inkling-2-mini"), Some(Tier::LocalSmall));
        assert_eq!(tier_for_family("llama-3.1-70b"), Some(Tier::LocalHigh));
        assert_eq!(tier_for_family("mystery-model"), None);
    }

    #[test]
    fn table_covers_every_tier_once_with_sane_bounds() {
        assert_eq!(TIER_TABLE.len(), Tier::VALUES.len());
        for tier in Tier::VALUES.iter().map(|v| v.parse::<Tier>().unwrap()) {
            assert_eq!(TIER_TABLE.iter().filter(|s| s.tier == tier).count(), 1, "{tier} appears once");
            let spec = tier.spec();
            assert_eq!(spec.tier, tier);
            assert!(!spec.guidance.is_empty());
            assert!(spec.max_prompt_chars > 0 && spec.max_output_tokens > 0);
        }
        // Boundaries: small < medium < high, frontier not size-based.
        assert!(Tier::LocalSmall.spec().max_params_b.unwrap() < Tier::LocalMedium.spec().max_params_b.unwrap());
        assert_eq!(Tier::LocalMedium.spec().max_params_b, Some(40));
        assert_eq!(Tier::LocalHigh.spec().max_params_b, None);
        assert_eq!(Tier::Frontier.spec().max_params_b, None);
        assert_eq!(Tier::Frontier.spec().min_params_b, None);
    }

    #[test]
    fn default_tier_is_the_default_profile_size() {
        // DEFAULT_TARGET_PROFILE is qwen4-35b-a3b/base (35B) -> local-medium.
        assert_eq!(Tier::DEFAULT, Tier::LocalMedium);
        assert_eq!(tier_for_family("qwen4-35b-a3b"), Some(Tier::DEFAULT));
    }
}
