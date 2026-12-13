//! Target model profiles.
//!
//! Proompt never invents model capabilities: every capability starts as
//! `unknown` and only becomes `configured` when a built-in profile, an
//! external profile, or the user's `[target]` overrides provide a value. A
//! value reported by the provider is marked `verified`.
//!
//! Profiles live at `models/<family>/<variant>/profile.toml`. The built-in
//! profiles are compiled in, so the binary works without a models directory.
//! Set `PROOMPT_MODELS_DIR` to add or override profiles without rebuilding.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const QWEN4_ID: &str = "qwen4-35b-a3b";
pub const QWEN4_DISPLAY_NAME: &str = "Qwen4-35B-A3B";
pub const INKLING2_MINI_ID: &str = "inkling-2-mini";

/// Profile selected when the user does not set `[target] profile`.
pub const DEFAULT_TARGET_PROFILE: &str = "qwen4-35b-a3b/base";
/// Only schema version 1 exists. New optional fields may be added later.
pub const PROFILE_SCHEMA_VERSION: u64 = 1;
const MAX_PROFILE_DEPTH: usize = 8;
const PROFILE_FILE: &str = "profile.toml";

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

    /// `Configured` when a user or profile value is present, otherwise `Unknown`.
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
    /// Profile id, `<family>/<variant>`; default: [`DEFAULT_TARGET_PROFILE`].
    pub profile: Option<String>,
    /// Prompt-style tier (`local-small`, `local-medium`, `local-high`,
    /// `frontier`). When unset, a legacy `profile` is mapped to a tier with a
    /// deprecation warning; otherwise [`crate::tier::Tier::DEFAULT`] applies.
    pub tier: Option<crate::tier::Tier>,
    pub provider_model: Option<String>,
    pub native_reasoning_control: Option<bool>,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub structured_output: Option<bool>,
    pub quantization: Option<String>,
    /// Adapter/LoRA metadata. It is descriptive only; Proompt never loads adapters.
    pub adapter: Option<String>,
}

/// The target model profile that instructions are optimised for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelProfile {
    /// `<family>/<variant>`, for example `qwen4-35b-a3b/gguf-q4-k-m`.
    pub id: String,
    pub family: String,
    pub variant: String,
    pub display_name: String,
    /// Model name used by the provider for this target.
    pub provider_model: String,
    /// Descriptive adapter metadata, never applied by Proompt.
    pub adapter: Option<String>,
    pub native_reasoning_control: Capability<bool>,
    pub context_window: Capability<u32>,
    pub max_output_tokens: Capability<u32>,
    pub structured_output: Capability<bool>,
    /// Optional metadata only; never inferred and never changes templates.
    pub quantization: Capability<String>,
    /// Model-specific instruction guidance appended to the generator prompt.
    pub guidance: Vec<String>,
    /// Human-readable notes and limitations for this profile.
    pub notes: Option<String>,
    /// Public sources for the profile's documented capabilities.
    pub sources: Vec<String>,
}

/// One parsed `profile.toml`. Variant files normally set only `schema_version`,
/// `id`, `extends`, and the values that differ from the parent.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileFile {
    schema_version: u64,
    id: String,
    extends: Option<String>,
    family: Option<String>,
    variant: Option<String>,
    display_name: Option<String>,
    provider_model: Option<String>,
    native_reasoning_control: Option<bool>,
    context_window: Option<u32>,
    max_output_tokens: Option<u32>,
    structured_output: Option<bool>,
    quantization: Option<String>,
    adapter: Option<String>,
    guidance: Option<Vec<String>>,
    notes: Option<String>,
    sources: Option<Vec<String>>,
}

impl ModelProfile {
    /// The legacy Qwen4 profile with every capability unknown. Configuration
    /// resolution now loads [`DEFAULT_TARGET_PROFILE`] instead; this remains
    /// useful for callers that want explicit overrides without a profile.
    pub fn qwen4() -> Self {
        Self {
            id: QWEN4_ID.to_string(),
            family: QWEN4_ID.to_string(),
            variant: "base".to_string(),
            display_name: QWEN4_DISPLAY_NAME.to_string(),
            provider_model: QWEN4_ID.to_string(),
            adapter: None,
            native_reasoning_control: Capability::unknown(),
            context_window: Capability::unknown(),
            max_output_tokens: Capability::unknown(),
            structured_output: Capability::unknown(),
            quantization: Capability::unknown(),
            guidance: QWEN4_GUIDANCE.iter().map(|g| (*g).to_string()).collect(),
            notes: None,
            sources: Vec::new(),
        }
    }

    /// Load `o.profile` (or the default profile) from the built-in set or
    /// `models_dir`, then apply explicit `[target]` overrides.
    pub fn resolve(o: ProfileOverrides, models_dir: Option<&Path>) -> Result<Self> {
        let id = o.profile.clone().unwrap_or_else(|| DEFAULT_TARGET_PROFILE.to_string());
        let mut p = load_profile(&id, models_dir, 0, &mut Vec::new())?;
        p.apply_overrides(o);
        Ok(p)
    }

    /// Start from the legacy Qwen4 profile and apply explicit overrides only.
    pub fn with_overrides(o: ProfileOverrides) -> Self {
        let mut p = Self::qwen4();
        p.apply_overrides(o);
        p
    }

    fn apply_overrides(&mut self, o: ProfileOverrides) {
        if let Some(m) = o.provider_model {
            self.provider_model = m;
        }
        if let Some(a) = o.adapter {
            self.adapter = Some(a);
        }
        if o.native_reasoning_control.is_some() {
            self.native_reasoning_control = Capability::from_config(o.native_reasoning_control);
        }
        if o.context_window.is_some() {
            self.context_window = Capability::from_config(o.context_window);
        }
        if o.max_output_tokens.is_some() {
            self.max_output_tokens = Capability::from_config(o.max_output_tokens);
        }
        if o.structured_output.is_some() {
            self.structured_output = Capability::from_config(o.structured_output);
        }
        if o.quantization.is_some() {
            self.quantization = Capability::from_config(o.quantization);
        }
    }

    fn blank(id: &str) -> Result<Self> {
        let (family, variant) = split_id(id)?;
        Ok(Self {
            id: id.to_string(),
            family: family.to_string(),
            variant: variant.to_string(),
            display_name: family.to_string(),
            provider_model: family.to_string(),
            adapter: None,
            native_reasoning_control: Capability::unknown(),
            context_window: Capability::unknown(),
            max_output_tokens: Capability::unknown(),
            structured_output: Capability::unknown(),
            quantization: Capability::unknown(),
            guidance: Vec::new(),
            notes: None,
            sources: Vec::new(),
        })
    }

    fn apply_file(&mut self, file: ProfileFile) -> Result<()> {
        let (family, variant) = split_id(&self.id)?;
        if let Some(f) = file.family {
            if f != family {
                return Err(Error::Config(format!("profile {}: family '{}' does not match its id", self.id, f)));
            }
        }
        if let Some(v) = file.variant {
            if v != variant {
                return Err(Error::Config(format!("profile {}: variant '{}' does not match its id", self.id, v)));
            }
        }
        if let Some(d) = file.display_name {
            self.display_name = d;
        }
        if let Some(m) = file.provider_model {
            self.provider_model = m;
        }
        if let Some(a) = file.adapter {
            self.adapter = Some(a);
        }
        if file.native_reasoning_control.is_some() {
            self.native_reasoning_control = Capability::from_config(file.native_reasoning_control);
        }
        if file.context_window.is_some() {
            self.context_window = Capability::from_config(file.context_window);
        }
        if file.max_output_tokens.is_some() {
            self.max_output_tokens = Capability::from_config(file.max_output_tokens);
        }
        if file.structured_output.is_some() {
            self.structured_output = Capability::from_config(file.structured_output);
        }
        if file.quantization.is_some() {
            self.quantization = Capability::from_config(file.quantization);
        }
        if let Some(guidance) = file.guidance {
            if guidance.iter().any(|g| g.trim().is_empty()) {
                return Err(Error::Config(format!("profile {}: guidance entries must not be empty", self.id)));
            }
            self.guidance = guidance;
        }
        if let Some(notes) = file.notes {
            self.notes = Some(notes);
        }
        if let Some(sources) = file.sources {
            for source in sources {
                if !self.sources.contains(&source) {
                    self.sources.push(source);
                }
            }
        }
        Ok(())
    }

    /// All known built-in profile ids in stable order.
    pub fn builtin_ids() -> Vec<String> {
        BUILTIN_PROFILES.iter().map(|(id, _)| (*id).to_string()).collect()
    }

    /// Built-in plus external profile ids found under `models_dir`.
    pub fn available(models_dir: Option<&Path>) -> Vec<String> {
        let mut ids: BTreeSet<String> = BUILTIN_PROFILES.iter().map(|(id, _)| (*id).to_string()).collect();
        if let Some(dir) = models_dir {
            for family in fs::read_dir(dir).into_iter().flatten().flatten() {
                let family_name = family.file_name().to_string_lossy().into_owned();
                if !family.path().is_dir() || split_id(&format!("{family_name}/x")).is_err() {
                    continue;
                }
                for variant in fs::read_dir(family.path()).into_iter().flatten().flatten() {
                    let variant_name = variant.file_name().to_string_lossy().into_owned();
                    let id = format!("{family_name}/{variant_name}");
                    if split_id(&id).is_ok() && variant.path().join(PROFILE_FILE).is_file() {
                        ids.insert(id);
                    }
                }
            }
        }
        ids.into_iter().collect()
    }
}

fn split_id(id: &str) -> Result<(&str, &str)> {
    let mut parts = id.split('/');
    let (Some(family), Some(variant), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::Config(format!(
            "invalid model profile id '{id}'; expected <family>/<variant>, for example {DEFAULT_TARGET_PROFILE}"
        )));
    };
    for part in [family, variant] {
        if part.is_empty()
            || part == "."
            || part == ".."
            || !part.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            || !part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(Error::Config(format!(
                "invalid model profile id '{id}'; segments may contain only ASCII letters, digits, '-', '_' and '.'"
            )));
        }
    }
    Ok((family, variant))
}

fn profile_path(models_dir: &Path, id: &str) -> PathBuf {
    let (family, variant) = id.split_once('/').unwrap_or((id, ""));
    models_dir.join(family).join(variant).join(PROFILE_FILE)
}

fn read_profile(id: &str, models_dir: Option<&Path>) -> Result<(ProfileFile, String)> {
    if let Some(dir) = models_dir {
        let path = profile_path(dir, id);
        match fs::read_to_string(&path) {
            Ok(text) => return parse_profile(&text, &path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::Config(format!("cannot read profile {}: {e}", path.display()))),
        }
    }
    if let Some(text) = builtin_profile(id) {
        return parse_profile(text, &format!("built-in profile {id}"));
    }
    let builtins = ModelProfile::builtin_ids().join(", ");
    Err(Error::Config(format!(
        "unknown model profile '{id}'; built-in profiles: {builtins}. Set PROOMPT_MODELS_DIR to a directory \
         containing {PROFILE_FILE} files for custom models"
    )))
}

fn parse_profile(text: &str, source: &str) -> Result<(ProfileFile, String)> {
    let file: ProfileFile = toml::from_str(text).map_err(|e| Error::Config(format!("{source}: {}", e.message())))?;
    Ok((file, source.to_string()))
}

fn load_profile(id: &str, models_dir: Option<&Path>, depth: usize, stack: &mut Vec<String>) -> Result<ModelProfile> {
    if depth > MAX_PROFILE_DEPTH {
        return Err(Error::Config(format!("model profile inheritance exceeds {MAX_PROFILE_DEPTH} levels at '{id}'")));
    }
    if stack.iter().any(|s| s == id) {
        return Err(Error::Config(format!("model profile inheritance cycle at '{id}'")));
    }
    let (file, source) = read_profile(id, models_dir)?;
    if file.schema_version != PROFILE_SCHEMA_VERSION {
        return Err(Error::Config(format!(
            "{source}: unsupported profile schema_version {}; expected {PROFILE_SCHEMA_VERSION}",
            file.schema_version
        )));
    }
    if file.id != id {
        return Err(Error::Config(format!("{source}: profile id '{}' does not match requested id '{id}'", file.id)));
    }
    stack.push(id.to_string());
    let mut profile = match &file.extends {
        Some(parent) => load_profile(parent, models_dir, depth + 1, stack)?,
        None => ModelProfile::blank(id)?,
    };
    stack.pop();
    // The child id determines family/variant even when it extends another profile.
    let (family, variant) = split_id(id)?;
    profile.id = id.to_string();
    profile.family = family.to_string();
    profile.variant = variant.to_string();
    profile.apply_file(file)?;
    Ok(profile)
}

const QWEN4_GUIDANCE: &[&str] = &[
    "Put the core task in the first sentence.",
    "Use short, direct, imperative sentences.",
    "Group requirements and constraints as compact bullet points or labelled sections.",
    "State the expected output format and an explicit length limit; Qwen4 tends to elaborate.",
    "Avoid filler, politeness phrases, and repeated instructions.",
    "Avoid contradictory or ambiguous instructions.",
];

const QWEN4_BASE: &str = include_str!("../models/qwen4-35b-a3b/base/profile.toml");

const INKLING2_BASE: &str = include_str!("../models/inkling-2-mini/base/profile.toml");

const QWEN4_BF16: &str = include_str!("../models/qwen4-35b-a3b/bf16/profile.toml");

const QWEN4_FP8: &str = include_str!("../models/qwen4-35b-a3b/fp8/profile.toml");

const QWEN4_GGUF_Q4_K_M: &str = include_str!("../models/qwen4-35b-a3b/gguf-q4-k-m/profile.toml");

const QWEN4_GGUF_Q6_K: &str = include_str!("../models/qwen4-35b-a3b/gguf-q6-k/profile.toml");

const QWEN4_GGUF_Q8_0: &str = include_str!("../models/qwen4-35b-a3b/gguf-q8-0/profile.toml");

const QWEN4_NVFP4: &str = include_str!("../models/qwen4-35b-a3b/nvfp4/profile.toml");

const QWEN4_UD_Q4_K_XL: &str = include_str!("../models/qwen4-35b-a3b/ud-q4-k-xl/profile.toml");

const QWEN4_UD_IQ4_XS: &str = include_str!("../models/qwen4-35b-a3b/ud-iq4-xs/profile.toml");

const INKLING2_NATIVE_MIXED: &str = include_str!("../models/inkling-2-mini/native-mixed/profile.toml");

const INKLING2_BF16: &str = include_str!("../models/inkling-2-mini/bf16/profile.toml");

const INKLING2_GGUF_Q4_K_M: &str = include_str!("../models/inkling-2-mini/gguf-q4-k-m/profile.toml");

const INKLING2_GGUF_Q6_K: &str = include_str!("../models/inkling-2-mini/gguf-q6-k/profile.toml");

const INKLING2_GGUF_Q8_0: &str = include_str!("../models/inkling-2-mini/gguf-q8-0/profile.toml");

const INKLING2_UD_Q4_K_XL: &str = include_str!("../models/inkling-2-mini/ud-q4-k-xl/profile.toml");

const INKLING2_UD_IQ4_XS: &str = include_str!("../models/inkling-2-mini/ud-iq4-xs/profile.toml");

const INKLING2_NVFP4: &str = include_str!("../models/inkling-2-mini/nvfp4/profile.toml");

const BUILTIN_PROFILES: &[(&str, &str)] = &[
    ("qwen4-35b-a3b/base", QWEN4_BASE),
    ("qwen4-35b-a3b/bf16", QWEN4_BF16),
    ("qwen4-35b-a3b/fp8", QWEN4_FP8),
    ("qwen4-35b-a3b/gguf-q4-k-m", QWEN4_GGUF_Q4_K_M),
    ("qwen4-35b-a3b/gguf-q6-k", QWEN4_GGUF_Q6_K),
    ("qwen4-35b-a3b/gguf-q8-0", QWEN4_GGUF_Q8_0),
    ("qwen4-35b-a3b/nvfp4", QWEN4_NVFP4),
    ("qwen4-35b-a3b/ud-q4-k-xl", QWEN4_UD_Q4_K_XL),
    ("qwen4-35b-a3b/ud-iq4-xs", QWEN4_UD_IQ4_XS),
    ("inkling-2-mini/base", INKLING2_BASE),
    ("inkling-2-mini/native-mixed", INKLING2_NATIVE_MIXED),
    ("inkling-2-mini/bf16", INKLING2_BF16),
    ("inkling-2-mini/gguf-q4-k-m", INKLING2_GGUF_Q4_K_M),
    ("inkling-2-mini/gguf-q6-k", INKLING2_GGUF_Q6_K),
    ("inkling-2-mini/gguf-q8-0", INKLING2_GGUF_Q8_0),
    ("inkling-2-mini/ud-q4-k-xl", INKLING2_UD_Q4_K_XL),
    ("inkling-2-mini/ud-iq4-xs", INKLING2_UD_IQ4_XS),
    ("inkling-2-mini/nvfp4", INKLING2_NVFP4),
];

fn builtin_profile(id: &str) -> Option<&'static str> {
    BUILTIN_PROFILES.iter().find(|(name, _)| *name == id).map(|(_, text)| *text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_profile_has_only_unknown_capabilities() {
        let p = ModelProfile::qwen4();
        assert_eq!(p.id, QWEN4_ID);
        assert_eq!(p.native_reasoning_control.source, CapabilitySource::Unknown);
        assert_eq!(p.context_window.source, CapabilitySource::Unknown);
        assert_eq!(p.max_output_tokens.source, CapabilitySource::Unknown);
        assert_eq!(p.structured_output.source, CapabilitySource::Unknown);
        assert_eq!(p.quantization.source, CapabilitySource::Unknown);
        assert_eq!(p.guidance.len(), QWEN4_GUIDANCE.len());
    }

    #[test]
    fn default_profile_has_documented_capabilities() {
        let p = ModelProfile::resolve(ProfileOverrides::default(), None).unwrap();
        assert_eq!(p.id, DEFAULT_TARGET_PROFILE);
        assert_eq!(p.family, QWEN4_ID);
        assert_eq!(p.variant, "base");
        assert_eq!(p.native_reasoning_control.value, Some(true));
        assert_eq!(p.native_reasoning_control.source, CapabilitySource::Configured);
        assert_eq!(p.context_window.value, Some(1_048_576));
        assert_eq!(p.max_output_tokens.value, Some(131_072));
        assert_eq!(p.structured_output.value, Some(true));
        assert_eq!(p.quantization.source, CapabilitySource::Unknown);
        assert!(!p.guidance.is_empty());
    }

    #[test]
    fn variants_inherit_family_guidance() {
        let p = ModelProfile::resolve(
            ProfileOverrides { profile: Some("qwen4-35b-a3b/gguf-q4-k-m".into()), ..Default::default() },
            None,
        )
        .unwrap();
        assert_eq!(p.id, "qwen4-35b-a3b/gguf-q4-k-m");
        assert_eq!(p.family, QWEN4_ID);
        assert_eq!(p.variant, "gguf-q4-k-m");
        assert_eq!(p.context_window.value, Some(1_048_576));
        assert_eq!(p.quantization.value.as_deref(), Some("GGUF Q4_K_M"));
        assert_eq!(p.guidance, ModelProfile::resolve(ProfileOverrides::default(), None).unwrap().guidance);
    }

    #[test]
    fn inkling_profiles_use_model_specific_guidance() {
        let qwen = ModelProfile::resolve(ProfileOverrides::default(), None).unwrap();
        let inkling = ModelProfile::resolve(
            ProfileOverrides { profile: Some("inkling-2-mini/native-mixed".into()), ..Default::default() },
            None,
        )
        .unwrap();
        assert_eq!(inkling.id, "inkling-2-mini/native-mixed");
        assert_eq!(inkling.provider_model, INKLING2_MINI_ID);
        assert_eq!(inkling.max_output_tokens.value, Some(65_536));
        assert_eq!(inkling.quantization.value.as_deref(), Some("NVFP4 (20 layers) + MXFP8 (last 4 layers)"));
        assert_ne!(inkling.guidance, qwen.guidance);
        assert!(inkling.guidance.iter().any(|g| g.contains("stop condition")));
    }

    #[test]
    fn overrides_win_over_profile_values() {
        let p = ModelProfile::resolve(
            ProfileOverrides {
                profile: Some("qwen4-35b-a3b/fp8".into()),
                provider_model: Some("qwen4:35b-a3b-q4".into()),
                context_window: Some(32_768),
                quantization: Some("Q4".into()),
                adapter: Some("synthetic-lora".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(p.provider_model, "qwen4:35b-a3b-q4");
        assert_eq!(p.context_window.value, Some(32_768));
        assert_eq!(p.quantization.value.as_deref(), Some("Q4"));
        assert_eq!(p.adapter.as_deref(), Some("synthetic-lora"));
        assert_eq!(p.guidance, ModelProfile::resolve(ProfileOverrides::default(), None).unwrap().guidance);
    }

    #[test]
    fn with_overrides_does_not_load_a_profile() {
        let p = ModelProfile::with_overrides(ProfileOverrides {
            profile: Some("inkling-2-mini/base".into()),
            context_window: Some(32768),
            ..Default::default()
        });
        assert_eq!(p.id, QWEN4_ID);
        assert_eq!(p.context_window.value, Some(32768));
        assert_eq!(p.quantization.source, CapabilitySource::Unknown);
    }

    #[test]
    fn quantization_is_not_inferred_from_model_name() {
        let p = ModelProfile::with_overrides(ProfileOverrides {
            provider_model: Some("qwen4-35b-a3b-q8_0".into()),
            ..Default::default()
        });
        assert_eq!(p.quantization, Capability::unknown());
    }

    #[test]
    fn external_profiles_load_and_extend_builtins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("qwen4-35b-a3b").join("house-lora");
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(PROFILE_FILE),
            "schema_version = 1\nid = \"qwen4-35b-a3b/house-lora\"\nextends = \"qwen4-35b-a3b/base\"\ndisplay_name = \"House Qwen LoRA\"\nprovider_model = \"house-qwen\"\nquantization = \"GGUF Q5_K_M\"\nadapter = \"house-style-v3\"\nguidance = [\"Follow the house style guide.\"]\n",
        )
        .unwrap();
        let p = ModelProfile::resolve(
            ProfileOverrides { profile: Some("qwen4-35b-a3b/house-lora".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap();
        assert_eq!(p.display_name, "House Qwen LoRA");
        assert_eq!(p.provider_model, "house-qwen");
        assert_eq!(p.quantization.value.as_deref(), Some("GGUF Q5_K_M"));
        assert_eq!(p.adapter.as_deref(), Some("house-style-v3"));
        assert_eq!(p.guidance, vec!["Follow the house style guide.".to_string()]);
        assert!(ModelProfile::available(Some(dir.path())).contains(&"qwen4-35b-a3b/house-lora".to_string()));
    }

    #[test]
    fn external_profile_can_override_a_builtin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("qwen4-35b-a3b").join("base");
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(PROFILE_FILE),
            "schema_version = 1\nid = \"qwen4-35b-a3b/base\"\nprovider_model = \"custom-qwen\"\n",
        )
        .unwrap();
        let p = ModelProfile::resolve(ProfileOverrides::default(), Some(dir.path())).unwrap();
        assert_eq!(p.provider_model, "custom-qwen");
        assert!(p.guidance.is_empty(), "an external profile fully replaces the built-in entry with the same id");
    }

    #[test]
    fn unknown_and_malformed_profiles_are_rejected() {
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("missing/base".into()), ..Default::default() },
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unknown model profile"));
        for id in ["qwen4-35b-a3b", "a/b/c", "../base", "a/..", "a/b c"] {
            assert!(
                ModelProfile::resolve(ProfileOverrides { profile: Some(id.into()), ..Default::default() }, None,)
                    .is_err(),
                "{id}"
            );
        }
    }

    #[test]
    fn inheritance_depth_limit_is_enforced() {
        let dir = tempfile::tempdir().unwrap();
        // Chain a/0 <- a/1 <- ... <- a/9; the limit is 8 levels of `extends`.
        for i in 0..=9 {
            let path = dir.path().join("a").join(format!("v{i}"));
            fs::create_dir_all(&path).unwrap();
            let parent = if i == 0 { "none".to_string() } else { format!("a/v{}", i - 1) };
            let extends = if i == 0 { String::new() } else { format!("extends = \"{parent}\"\n") };
            fs::write(path.join(PROFILE_FILE), format!("schema_version = 1\nid = \"a/v{i}\"\n{extends}")).unwrap();
        }
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/v9".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
    }

    #[test]
    fn profile_field_mismatches_and_empty_guidance_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let write = |variant: &str, text: &str| {
            let path = dir.path().join("a").join(variant);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join(PROFILE_FILE), text).unwrap();
        };
        write("mismatch", "schema_version = 1\nid = \"a/mismatch\"\nfamily = \"other\"\n");
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/mismatch".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("family"), "{err}");

        write("badvariant", "schema_version = 1\nid = \"a/badvariant\"\nvariant = \"nope\"\n");
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/badvariant".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("variant"), "{err}");

        write("emptyguidance", "schema_version = 1\nid = \"a/emptyguidance\"\nguidance = [\"  \"]\n");
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/emptyguidance".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("guidance"), "{err}");

        // A directory instead of profile.toml is an unreadable profile.
        let path = dir.path().join("a").join("dirprofile");
        fs::create_dir_all(path.join(PROFILE_FILE)).unwrap();
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/dirprofile".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("cannot read profile"), "{err}");
    }

    #[test]
    fn inheritance_cycles_and_bad_schema_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        for (id, parent) in [("a/one", "a/two"), ("a/two", "a/one")] {
            let path = dir.path().join("a").join(id.split('/').nth(1).unwrap());
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join(PROFILE_FILE), format!("schema_version = 1\nid = \"{id}\"\nextends = \"{parent}\"\n"))
                .unwrap();
        }
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/one".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("cycle"));

        let path = dir.path().join("a").join("bad");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join(PROFILE_FILE), "schema_version = 2\nid = \"a/bad\"\n").unwrap();
        let err = ModelProfile::resolve(
            ProfileOverrides { profile: Some("a/bad".into()), ..Default::default() },
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("schema_version"));
    }
}
