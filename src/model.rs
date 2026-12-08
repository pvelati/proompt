//! The single built-in target model profile (Qwen4-35B-A3B).
//!
//! Proompt never invents model capabilities: every capability starts as
//! `unknown` and only becomes `configured` when the user sets it, or
//! `verified` when reliably reported by the provider.

use serde::{Deserialize, Serialize};

pub const QWEN4_ID: &str = "qwen4-35b-a3b";
pub const QWEN4_DISPLAY_NAME: &str = "Qwen4-35B-A3B";

/// Provenance of a capability value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySource {
    Verified,
    Configured,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Capability<T> {
    pub value: Option<T>,
    pub source: CapabilitySource,
}

impl<T> Capability<T> {
    pub fn unknown() -> Self {
        Self { value: None, source: CapabilitySource::Unknown }
    }

    /// `Configured` when a user value is present, otherwise `Unknown`.
    pub fn from_config(value: Option<T>) -> Self {
        match value {
            Some(v) => Self { value: Some(v), source: CapabilitySource::Configured },
            None => Self::unknown(),
        }
    }
}

/// User overrides for the target profile, read from the `[target]` TOML table.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileOverrides {
    pub provider_model: Option<String>,
    pub native_reasoning_control: Option<bool>,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub structured_output: Option<bool>,
    pub quantization: Option<String>,
}

/// The target model profile that instructions are optimised for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelProfile {
    pub id: String,
    pub display_name: String,
    /// Model name used by the provider for this target.
    pub provider_model: String,
    pub native_reasoning_control: Capability<bool>,
    pub context_window: Capability<u32>,
    pub max_output_tokens: Capability<u32>,
    pub structured_output: Capability<bool>,
    /// Optional metadata only; never inferred and never changes templates.
    pub quantization: Capability<String>,
}

impl ModelProfile {
    /// The built-in Qwen4-35B-A3B profile with every capability unknown.
    pub fn qwen4() -> Self {
        Self {
            id: QWEN4_ID.to_string(),
            display_name: QWEN4_DISPLAY_NAME.to_string(),
            provider_model: QWEN4_ID.to_string(),
            native_reasoning_control: Capability::unknown(),
            context_window: Capability::unknown(),
            max_output_tokens: Capability::unknown(),
            structured_output: Capability::unknown(),
            quantization: Capability::unknown(),
        }
    }

    pub fn with_overrides(o: ProfileOverrides) -> Self {
        let mut p = Self::qwen4();
        if let Some(m) = o.provider_model {
            p.provider_model = m;
        }
        p.native_reasoning_control = Capability::from_config(o.native_reasoning_control);
        p.context_window = Capability::from_config(o.context_window);
        p.max_output_tokens = Capability::from_config(o.max_output_tokens);
        p.structured_output = Capability::from_config(o.structured_output);
        p.quantization = Capability::from_config(o.quantization);
        p
    }

    /// Prompt-level guidance for this target. These are general guidelines
    /// for instruction-tuned Qwen-family models; they have not been
    /// benchmarked against Qwen4-35B-A3B.
    pub fn guidance(&self) -> &'static [&'static str] {
        &[
            "Put the core task in the first sentence.",
            "Use short, direct, imperative sentences.",
            "Group requirements and constraints as compact bullet points or labelled sections.",
            "State the expected output format explicitly.",
            "Avoid filler, politeness phrases, and repeated instructions.",
            "Avoid contradictory or ambiguous instructions.",
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_profile_has_only_unknown_capabilities() {
        let p = ModelProfile::qwen4();
        assert_eq!(p.id, QWEN4_ID);
        assert_eq!(p.native_reasoning_control.source, CapabilitySource::Unknown);
        assert_eq!(p.context_window.source, CapabilitySource::Unknown);
        assert_eq!(p.max_output_tokens.source, CapabilitySource::Unknown);
        assert_eq!(p.structured_output.source, CapabilitySource::Unknown);
        assert_eq!(p.quantization.source, CapabilitySource::Unknown);
    }

    #[test]
    fn overrides_mark_values_configured() {
        let p = ModelProfile::with_overrides(ProfileOverrides {
            provider_model: Some("qwen4:35b-a3b-q4".into()),
            context_window: Some(32768),
            quantization: Some("Q4".into()),
            ..Default::default()
        });
        assert_eq!(p.provider_model, "qwen4:35b-a3b-q4");
        assert_eq!(p.context_window.value, Some(32768));
        assert_eq!(p.context_window.source, CapabilitySource::Configured);
        assert_eq!(p.quantization.source, CapabilitySource::Configured);
        assert_eq!(p.structured_output.source, CapabilitySource::Unknown);
    }

    #[test]
    fn quantization_is_not_inferred_from_model_name() {
        let p = ModelProfile::with_overrides(ProfileOverrides {
            provider_model: Some("qwen4-35b-a3b-q8_0".into()),
            ..Default::default()
        });
        assert_eq!(p.quantization, Capability::unknown());
    }
}
