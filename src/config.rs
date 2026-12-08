//! Configuration loading with precedence:
//! CLI arguments > environment variables > configuration file > defaults.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{ModelProfile, ProfileOverrides};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:11434/v1";
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_TEMPERATURE: f32 = 0.2;
pub const DEFAULT_MAX_PROMPT_CHARS: usize = 499;
pub const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 2048;
pub const DEFAULT_MAX_ITERATIONS: u32 = 2;
pub const MAX_ITERATIONS_LIMIT: u32 = 5;
pub const MAX_TIMEOUT_SECS: u64 = 3600;

pub const ENV_CONFIG: &str = "PROOMPT_CONFIG";
pub const ENV_BASE_URL: &str = "PROOMPT_BASE_URL";
pub const ENV_GENERATOR_MODEL: &str = "PROOMPT_GENERATOR_MODEL";
pub const ENV_API_KEY: &str = "PROOMPT_API_KEY";
pub const ENV_TIMEOUT_SECS: &str = "PROOMPT_TIMEOUT_SECS";
pub const ENV_HISTORY_DIR: &str = "PROOMPT_HISTORY_DIR";

macro_rules! str_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const VALUES: &'static [&'static str] = &[$($s),+];
            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $s),+ }
            }
        }

        impl FromStr for $name {
            type Err = String;
            fn from_str(s: &str) -> std::result::Result<Self, String> {
                match s {
                    $($s => Ok($name::$variant),)+
                    _ => Err(format!("invalid value '{}'; expected one of: {}", s, Self::VALUES.join(", "))),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
        }
    };
}

str_enum!(
    /// Reasoning guidance for the target model.
    Reasoning { Off => "off", Low => "low", Medium => "medium", High => "high", Auto => "auto" }
);
str_enum!(
    /// Desired output verbosity of the target model.
    Verbosity { Minimal => "minimal", Concise => "concise", Normal => "normal", Detailed => "detailed" }
);
str_enum!(
    /// How much investigation the target model should perform.
    Depth { Shallow => "shallow", Standard => "standard", Deep => "deep" }
);
str_enum!(
    /// Optimization objective for the generated instruction.
    Objective { Quality => "quality", Balanced => "balanced", Tokens => "tokens" }
);
str_enum!(
    /// Generation strategy.
    Strategy { Single => "single", Refine => "refine" }
);

/// A secret value that never appears in Debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Controls {
    pub reasoning: Reasoning,
    pub verbosity: Verbosity,
    pub depth: Depth,
    pub objective: Objective,
    pub strategy: Strategy,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            reasoning: Reasoning::Auto,
            verbosity: Verbosity::Concise,
            depth: Depth::Standard,
            objective: Objective::Balanced,
            strategy: Strategy::Single,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Limits {
    pub max_prompt_chars: usize,
    pub max_input_tokens: Option<u64>,
    pub max_output_tokens: u32,
    pub total_token_budget: Option<u64>,
    pub max_iterations: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_prompt_chars: DEFAULT_MAX_PROMPT_CHARS,
            max_input_tokens: None,
            max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
            total_token_budget: None,
            max_iterations: DEFAULT_MAX_ITERATIONS,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub base_url: Url,
    pub generator_model: String,
    pub api_key: Option<Secret>,
    pub timeout_secs: u64,
    pub temperature: f32,
    pub allow_remote: bool,
}

/// Fully resolved and validated configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub provider: ProviderConfig,
    pub target: ModelProfile,
    pub controls: Controls,
    pub limits: Limits,
    /// Directory for the file-based run history; `None` disables history.
    pub history_dir: Option<PathBuf>,
    /// Configuration file that was loaded, if any.
    pub source: Option<PathBuf>,
}

// ---- File representation -------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default)]
    provider: FileProvider,
    #[serde(default)]
    target: ProfileOverrides,
    #[serde(default)]
    optimization: FileOptimization,
    #[serde(default)]
    limits: FileLimits,
    #[serde(default)]
    history: FileHistory,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileHistory {
    /// Relative paths are resolved against the configuration file's directory.
    dir: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileProvider {
    base_url: Option<String>,
    generator_model: Option<String>,
    timeout_secs: Option<u64>,
    temperature: Option<f32>,
    allow_remote: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileOptimization {
    reasoning: Option<Reasoning>,
    verbosity: Option<Verbosity>,
    depth: Option<Depth>,
    objective: Option<Objective>,
    strategy: Option<Strategy>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileLimits {
    max_prompt_chars: Option<usize>,
    max_input_tokens: Option<u64>,
    max_output_tokens: Option<u32>,
    total_token_budget: Option<u64>,
    max_iterations: Option<u32>,
}

/// Values supplied explicitly on the command line.
#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    pub generator_model: Option<String>,
    pub reasoning: Option<Reasoning>,
    pub verbosity: Option<Verbosity>,
    pub depth: Option<Depth>,
    pub objective: Option<Objective>,
    pub strategy: Option<Strategy>,
    pub max_prompt_chars: Option<usize>,
    pub max_output_tokens: Option<u32>,
    pub total_token_budget: Option<u64>,
    pub max_iterations: Option<u32>,
    pub history_dir: Option<PathBuf>,
}

/// Values read from environment variables.
#[derive(Debug, Clone, Default)]
pub struct EnvOverrides {
    pub config_path: Option<PathBuf>,
    pub base_url: Option<String>,
    pub generator_model: Option<String>,
    pub api_key: Option<Secret>,
    pub timeout_secs: Option<String>,
    pub history_dir: Option<PathBuf>,
}

impl EnvOverrides {
    /// Read overrides through an arbitrary lookup (the process environment in
    /// production, a map in tests). Empty values are treated as unset.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        Self {
            config_path: get(ENV_CONFIG).map(PathBuf::from),
            base_url: get(ENV_BASE_URL),
            generator_model: get(ENV_GENERATOR_MODEL),
            api_key: get(ENV_API_KEY).map(Secret::new),
            timeout_secs: get(ENV_TIMEOUT_SECS),
            history_dir: get(ENV_HISTORY_DIR).map(PathBuf::from),
        }
    }

    pub fn from_process() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }
}

/// XDG-compatible default configuration path:
/// `$XDG_CONFIG_HOME/proompt/config.toml`, else `$HOME/.config/proompt/config.toml`.
pub fn default_config_path(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    config_path_for_platform(get, cfg!(windows))
}

/// `$XDG_CONFIG_HOME/proompt/config.toml`, then (Windows only) `%APPDATA%\proompt\config.toml`,
/// then `$HOME/.config/proompt/config.toml`. Only absolute directories are accepted.
fn config_path_for_platform(get: impl Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    let absolute = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
    let in_dir = |dir: PathBuf| dir.join("proompt").join("config.toml");
    if let Some(xdg) = absolute("XDG_CONFIG_HOME") {
        return Some(in_dir(xdg));
    }
    if windows {
        if let Some(appdata) = absolute("APPDATA") {
            return Some(in_dir(appdata));
        }
    }
    absolute("HOME").map(|h| in_dir(h.join(".config")))
}

/// Determine which configuration file to load.
/// Returns the path and whether it was explicitly requested.
pub fn config_file_path(
    cli_path: Option<&Path>,
    env: &EnvOverrides,
    get: impl Fn(&str) -> Option<String>,
) -> Option<(PathBuf, bool)> {
    if let Some(p) = cli_path {
        return Some((p.to_path_buf(), true));
    }
    if let Some(p) = &env.config_path {
        return Some((p.clone(), true));
    }
    default_config_path(get).map(|p| (p, false))
}

fn parse_file(text: &str, path: &Path) -> Result<FileConfig> {
    let value: toml::Table =
        toml::from_str(text).map_err(|e| Error::Config(format!("{}: {}", path.display(), e.message())))?;
    let has_key = value.get("provider").and_then(|p| p.as_table()).is_some_and(|t| t.contains_key("api_key"));
    if has_key {
        return Err(Error::Config(format!(
            "{}: API keys must not be stored in configuration files; set {ENV_API_KEY} instead",
            path.display()
        )));
    }
    toml::from_str(text).map_err(|e| Error::Config(format!("{}: {}", path.display(), e.message())))
}

/// Load the configuration file (if any) and resolve all layers.
pub fn load(cli_path: Option<&Path>, env: &EnvOverrides, cli: &CliOverrides) -> Result<Config> {
    let located = config_file_path(cli_path, env, |k| std::env::var(k).ok());
    let (file, source) = match located {
        Some((path, explicit)) => match std::fs::read_to_string(&path) {
            Ok(text) => (parse_file(&text, &path)?, Some(path)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !explicit => (FileConfig::default(), None),
            Err(e) => {
                return Err(Error::Config(format!("cannot read {}: {e}", path.display())));
            }
        },
        None => (FileConfig::default(), None),
    };
    resolve(file, source, env, cli)
}

/// Resolve configuration from a TOML string (used by tests and tooling).
pub fn resolve_str(text: &str, env: &EnvOverrides, cli: &CliOverrides) -> Result<Config> {
    let path = PathBuf::from("<inline>");
    let file = parse_file(text, &path)?;
    resolve(file, Some(path), env, cli)
}

fn resolve(file: FileConfig, source: Option<PathBuf>, env: &EnvOverrides, cli: &CliOverrides) -> Result<Config> {
    let base_url_str = env.base_url.clone().or(file.provider.base_url).unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let base_url = parse_base_url(&base_url_str)?;

    let generator_model = cli
        .generator_model
        .clone()
        .or_else(|| env.generator_model.clone())
        .or(file.provider.generator_model)
        .unwrap_or_else(|| crate::model::QWEN4_ID.to_string());
    if generator_model.trim().is_empty() {
        return Err(Error::Config("generator model must not be empty".into()));
    }

    let timeout_secs = match &env.timeout_secs {
        Some(v) => v
            .trim()
            .parse::<u64>()
            .map_err(|_| Error::Config(format!("{ENV_TIMEOUT_SECS} must be a positive integer")))?,
        None => file.provider.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
    };
    if timeout_secs == 0 || timeout_secs > MAX_TIMEOUT_SECS {
        return Err(Error::Config(format!("timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}")));
    }

    let temperature = file.provider.temperature.unwrap_or(DEFAULT_TEMPERATURE);
    if !(0.0..=2.0).contains(&temperature) {
        return Err(Error::Config("temperature must be between 0.0 and 2.0".into()));
    }

    let target = ModelProfile::with_overrides(file.target);
    if target.provider_model.trim().is_empty() {
        return Err(Error::Config("target.provider_model must not be empty".into()));
    }

    let d = Controls::default();
    let fo = file.optimization;
    let controls = Controls {
        reasoning: cli.reasoning.or(fo.reasoning).unwrap_or(d.reasoning),
        verbosity: cli.verbosity.or(fo.verbosity).unwrap_or(d.verbosity),
        depth: cli.depth.or(fo.depth).unwrap_or(d.depth),
        objective: cli.objective.or(fo.objective).unwrap_or(d.objective),
        strategy: cli.strategy.or(fo.strategy).unwrap_or(d.strategy),
    };

    let dl = Limits::default();
    let fl = file.limits;
    let limits = Limits {
        max_prompt_chars: cli.max_prompt_chars.or(fl.max_prompt_chars).unwrap_or(dl.max_prompt_chars),
        max_input_tokens: fl.max_input_tokens,
        max_output_tokens: cli.max_output_tokens.or(fl.max_output_tokens).unwrap_or(dl.max_output_tokens),
        total_token_budget: cli.total_token_budget.or(fl.total_token_budget),
        max_iterations: cli.max_iterations.or(fl.max_iterations).unwrap_or(dl.max_iterations),
    };
    validate_limits(&limits)?;

    let file_history = file.history.dir.map(|d| match source.as_deref().and_then(Path::parent) {
        Some(base) if d.is_relative() => base.join(d),
        _ => d,
    });
    let history_dir = cli.history_dir.clone().or_else(|| env.history_dir.clone()).or(file_history);
    if history_dir.as_ref().is_some_and(|d| d.as_os_str().is_empty()) {
        return Err(Error::Config("history.dir must not be empty".into()));
    }

    Ok(Config {
        provider: ProviderConfig {
            base_url,
            generator_model,
            api_key: env.api_key.clone(),
            timeout_secs,
            temperature,
            allow_remote: file.provider.allow_remote.unwrap_or(false),
        },
        target,
        controls,
        limits,
        history_dir,
        source,
    })
}

fn validate_limits(l: &Limits) -> Result<()> {
    if l.max_prompt_chars == 0 {
        return Err(Error::Config("max_prompt_chars must be at least 1".into()));
    }
    if l.max_output_tokens == 0 {
        return Err(Error::Config("max_output_tokens must be at least 1".into()));
    }
    if l.max_input_tokens == Some(0) {
        return Err(Error::Config("max_input_tokens must be at least 1".into()));
    }
    if l.total_token_budget == Some(0) {
        return Err(Error::Config("total_token_budget must be at least 1".into()));
    }
    if l.max_iterations == 0 || l.max_iterations > MAX_ITERATIONS_LIMIT {
        return Err(Error::Config(format!("max_iterations must be between 1 and {MAX_ITERATIONS_LIMIT}")));
    }
    Ok(())
}

/// Parse and syntactically validate a provider base URL.
pub fn parse_base_url(s: &str) -> Result<Url> {
    let url = Url::parse(s.trim()).map_err(|e| Error::Config(format!("invalid base_url: {e}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(Error::Config("base_url must use http or https".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Config(format!("base_url must not contain credentials; use {ENV_API_KEY}")));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(Error::Config("base_url must not contain a query or fragment".into()));
    }
    if url.host().is_none() {
        return Err(Error::Config("base_url must contain a host".into()));
    }
    Ok(url)
}

/// True when the URL points at the local machine.
pub fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Safe example configuration. Contains no credentials.
pub const EXAMPLE_CONFIG: &str = include_str!("../config.example.toml");

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> EnvOverrides {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        EnvOverrides::from_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn history_dir_precedence_and_relative_paths() {
        let file = FileConfig { history: FileHistory { dir: Some("hist".into()) }, ..Default::default() };
        let src = Some(PathBuf::from("/cfg/proompt/config.toml"));
        let cfg = resolve(file, src.clone(), &env(&[]), &CliOverrides::default()).unwrap();
        assert_eq!(cfg.history_dir, Some(PathBuf::from("/cfg/proompt/hist")));

        let file = FileConfig { history: FileHistory { dir: Some("hist".into()) }, ..Default::default() };
        let cli = CliOverrides { history_dir: Some("cli".into()), ..Default::default() };
        let cfg = resolve(file, src, &env(&[(ENV_HISTORY_DIR, "envdir")]), &cli).unwrap();
        assert_eq!(cfg.history_dir, Some(PathBuf::from("cli")));

        let cfg = resolve_str("", &env(&[(ENV_HISTORY_DIR, "envdir")]), &CliOverrides::default()).unwrap();
        assert_eq!(cfg.history_dir, Some(PathBuf::from("envdir")));
        assert!(resolve_str("", &env(&[]), &CliOverrides::default()).unwrap().history_dir.is_none());
    }

    #[test]
    fn defaults_apply_without_file() {
        let c = resolve_str("", &env(&[]), &CliOverrides::default()).unwrap();
        assert_eq!(c.provider.base_url.as_str(), "http://127.0.0.1:11434/v1");
        assert_eq!(c.limits.max_prompt_chars, 499);
        assert_eq!(c.limits.max_iterations, 2);
        assert_eq!(c.controls, Controls::default());
        assert_eq!(c.controls.reasoning, Reasoning::Auto);
        assert_eq!(c.controls.verbosity, Verbosity::Concise);
        assert!(!c.provider.allow_remote);
    }

    #[test]
    fn precedence_cli_over_env_over_file_over_default() {
        let file = r#"
            [provider]
            base_url = "http://localhost:8080/v1"
            generator_model = "file-model"
            timeout_secs = 30
            [optimization]
            verbosity = "detailed"
            depth = "deep"
            [limits]
            max_prompt_chars = 300
        "#;
        // File only.
        let c = resolve_str(file, &env(&[]), &CliOverrides::default()).unwrap();
        assert_eq!(c.provider.generator_model, "file-model");
        assert_eq!(c.provider.timeout_secs, 30);
        assert_eq!(c.limits.max_prompt_chars, 300);
        // Env overrides file.
        let e = env(&[
            (ENV_GENERATOR_MODEL, "env-model"),
            (ENV_BASE_URL, "http://127.0.0.1:9000/v1"),
            (ENV_TIMEOUT_SECS, "5"),
        ]);
        let c = resolve_str(file, &e, &CliOverrides::default()).unwrap();
        assert_eq!(c.provider.generator_model, "env-model");
        assert_eq!(c.provider.base_url.port(), Some(9000));
        assert_eq!(c.provider.timeout_secs, 5);
        // CLI overrides env and file.
        let cli = CliOverrides {
            generator_model: Some("cli-model".into()),
            verbosity: Some(Verbosity::Minimal),
            max_prompt_chars: Some(200),
            ..Default::default()
        };
        let c = resolve_str(file, &e, &cli).unwrap();
        assert_eq!(c.provider.generator_model, "cli-model");
        assert_eq!(c.controls.verbosity, Verbosity::Minimal);
        assert_eq!(c.controls.depth, Depth::Deep);
        assert_eq!(c.limits.max_prompt_chars, 200);
    }

    #[test]
    fn rejects_unknown_fields() {
        let err = resolve_str("[provider]\nbase_urll = \"x\"", &env(&[]), &CliOverrides::default()).unwrap_err();
        assert!(matches!(err, Error::Config(_)));
        let err = resolve_str("[telemetry]\nenabled = true", &env(&[]), &CliOverrides::default()).unwrap_err();
        assert!(matches!(err, Error::Config(_)));
    }

    #[test]
    fn rejects_api_key_in_file_without_echoing_it() {
        let err =
            resolve_str("[provider]\napi_key = \"sk-synthetic-000\"", &env(&[]), &CliOverrides::default()).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains(ENV_API_KEY));
        assert!(!msg.contains("sk-synthetic-000"));
    }

    #[test]
    fn rejects_invalid_values() {
        let none = CliOverrides::default();
        for bad in [
            "[provider]\nbase_url = \"ftp://localhost\"",
            "[provider]\nbase_url = \"not a url\"",
            "[provider]\nbase_url = \"http://user:pw@localhost/v1\"",
            "[provider]\ntimeout_secs = 0",
            "[provider]\ntemperature = 9.0",
            "[limits]\nmax_iterations = 6",
            "[limits]\nmax_iterations = 0",
            "[limits]\nmax_prompt_chars = 0",
            "[limits]\ntotal_token_budget = 0",
            "[optimization]\nreasoning = \"extreme\"",
            "[target]\nprovider_model = \"\"",
            "not = [valid",
        ] {
            assert!(resolve_str(bad, &env(&[]), &none).is_err(), "accepted: {bad}");
        }
        assert!(resolve_str("", &env(&[(ENV_TIMEOUT_SECS, "abc")]), &none).is_err());
    }

    #[test]
    fn target_profile_overrides_load() {
        let c = resolve_str(
            "[target]\nprovider_model = \"qwen4:35b\"\nnative_reasoning_control = true\nquantization = \"Q5\"",
            &env(&[]),
            &CliOverrides::default(),
        )
        .unwrap();
        assert_eq!(c.target.provider_model, "qwen4:35b");
        assert_eq!(c.target.native_reasoning_control.value, Some(true));
        assert_eq!(c.target.quantization.value.as_deref(), Some("Q5"));
    }

    #[test]
    fn api_key_is_redacted_in_debug() {
        let c = resolve_str("", &env(&[(ENV_API_KEY, "synthetic-placeholder-key")]), &CliOverrides::default()).unwrap();
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("synthetic-placeholder-key"));
        assert!(dbg.contains("REDACTED"));
    }

    #[test]
    fn xdg_path_resolution() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let abs = |s: &str| PathBuf::from(root).join(s);
        let vars = |xdg: &str, appdata: Option<PathBuf>| {
            let (xdg, home) = (xdg.to_string(), abs("home"));
            move |k: &str| match k {
                "XDG_CONFIG_HOME" => Some(xdg.clone()),
                "APPDATA" => appdata.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "HOME" => Some(home.to_string_lossy().into_owned()),
                _ => None,
            }
        };
        let xdg = abs("xdg");
        assert_eq!(
            config_path_for_platform(vars(&xdg.to_string_lossy(), None), false),
            Some(xdg.join("proompt").join("config.toml"))
        );
        // Relative XDG_CONFIG_HOME is ignored per the XDG spec.
        let home_cfg = Some(abs("home").join(".config").join("proompt").join("config.toml"));
        assert_eq!(config_path_for_platform(vars("relative", None), false), home_cfg);
        // APPDATA is consulted only on Windows, after XDG_CONFIG_HOME and before HOME.
        let appdata = abs("appdata");
        assert_eq!(config_path_for_platform(vars("", Some(appdata.clone())), false), home_cfg);
        assert_eq!(
            config_path_for_platform(vars("", Some(appdata.clone())), true),
            Some(appdata.join("proompt").join("config.toml"))
        );
        assert_eq!(default_config_path(|_| None), None);
    }

    #[test]
    fn loopback_detection() {
        for u in ["http://localhost:1/v1", "http://127.0.0.1/v1", "http://[::1]:8000/v1"] {
            assert!(is_loopback(&parse_base_url(u).unwrap()), "{u}");
        }
        for u in ["http://192.168.1.10/v1", "https://api.example.com/v1", "http://localhost.example.com/"] {
            assert!(!is_loopback(&parse_base_url(u).unwrap()), "{u}");
        }
    }

    #[test]
    fn example_config_is_valid() {
        let c = resolve_str(EXAMPLE_CONFIG, &env(&[]), &CliOverrides::default()).unwrap();
        assert_eq!(c.limits.max_prompt_chars, 499);
    }
}
