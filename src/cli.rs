//! Command-line interface: argument parsing and command dispatch.
//! Business logic lives in the `proompt` library and does not depend on clap.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use serde_json::json;

use proompt::config::{
    self, CliOverrides, Config, Depth, EnvOverrides, Objective, Reasoning, Strategy, Verbosity, ENV_API_KEY,
};
use proompt::error::{Error, Result};
use proompt::input::{self, InputFormat, MAX_CONTEXT_FILES};
use proompt::optimizer::{self, ArtifactRole, Mode, OptimizeRequest};
use proompt::output::{self, Format, Report};
use proompt::provider::{display_url, HttpProvider};
use proompt::tokens::{estimate_tokens, TokenCount};
use proompt::validation::{validate_prompt, InstructionType};

const AFTER_HELP: &str = "\
Input:
  --input TEXT      use TEXT as the input
  --input -         read the input from standard input
  (omitted)         read standard input when it is not a terminal
  --file PATH       add an explicitly selected context document (repeatable)

Exit codes:
  0 success           1 internal error      2 usage error
  3 configuration     4 input               5 provider/timeout/malformed response
  6 validation failed 7 token budget        8 output/file exists";

#[derive(Debug, Parser)]
#[command(name = "proompt", version, about = "Local-first, model-aware AI instruction optimizer", after_help = AFTER_HELP)]
pub struct Cli {
    /// Configuration file (default: $XDG_CONFIG_HOME/proompt/config.toml)
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Generator model name used for requests
    #[arg(long, global = true, value_name = "NAME")]
    pub model: Option<String>,
    /// Output format: text, markdown, json
    #[arg(long, global = true, value_name = "FORMAT", default_value = "text")]
    pub format: Format,
    /// Print diagnostics to stderr
    #[arg(short, long, global = true, conflicts_with = "quiet")]
    pub verbose: bool,
    /// Suppress warnings on stderr
    #[arg(short, long, global = true)]
    pub quiet: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Generate an instruction from a natural-language request
    Generate(GenArgs),
    /// Optimize an existing instruction
    Optimize(GenArgs),
    /// Validate an instruction locally without contacting any endpoint
    Validate(ValidateArgs),
    /// Show the target model profile and capability provenance
    Models(ModelsArgs),
    /// Inspect or initialise configuration
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Debug, Args)]
pub struct GenArgs {
    /// Instruction type: natural, system, user, project, goal
    #[arg(long = "type", value_name = "TYPE", default_value = "natural")]
    pub kind: InstructionType,
    /// Input text, or "-" for standard input
    #[arg(long, value_name = "TEXT")]
    pub input: Option<String>,
    /// Input format: text, or json ({"input": "...", "context": [{"name", "content"}]})
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    pub input_format: InputFormat,
    /// Context document (plain text or Markdown); repeatable
    #[arg(long, value_name = "PATH")]
    pub file: Vec<PathBuf>,
    /// Directory to write artifacts into
    #[arg(long, value_name = "DIR")]
    pub output: Option<PathBuf>,
    /// Replace existing artifact files atomically
    #[arg(long, requires = "output")]
    pub force: bool,
    /// Reasoning: off, low, medium, high, auto
    #[arg(long, value_name = "LEVEL")]
    pub reasoning: Option<Reasoning>,
    /// Verbosity: minimal, concise, normal, detailed
    #[arg(long, value_name = "LEVEL")]
    pub verbosity: Option<Verbosity>,
    /// Investigation depth: shallow, standard, deep
    #[arg(long, value_name = "LEVEL")]
    pub depth: Option<Depth>,
    /// Optimization objective: quality, balanced, tokens
    #[arg(long, value_name = "OBJECTIVE")]
    pub optimization: Option<Objective>,
    /// Strategy: single, refine
    #[arg(long, value_name = "STRATEGY")]
    pub strategy: Option<Strategy>,
    /// Maximum characters in the primary prompt (default 499)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=1_000_000))]
    pub max_prompt_chars: Option<u64>,
    /// Maximum output tokens per request
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub max_output_tokens: Option<u32>,
    /// Total token budget across all requests
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub total_token_budget: Option<u64>,
    /// Maximum LLM requests including corrections (1-5, default 2)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=5))]
    pub max_iterations: Option<u32>,
}

#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Instruction type: natural, system, user, project, goal
    #[arg(long = "type", value_name = "TYPE", default_value = "natural")]
    pub kind: InstructionType,
    /// Prompt text, or "-" for standard input
    #[arg(long, value_name = "TEXT")]
    pub input: Option<String>,
    /// Maximum characters in the prompt (default 499)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=1_000_000))]
    pub max_prompt_chars: Option<u64>,
}

#[derive(Debug, Args)]
pub struct ModelsArgs {
    /// Query the endpoint's /models list to verify model availability
    #[arg(long)]
    pub check: bool,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Show the effective configuration (API keys are never shown)
    Show,
    /// Print the configuration file path
    Path,
    /// Write the example configuration; never overwrites an existing file
    Init,
}

struct Diag {
    verbose: bool,
    quiet: bool,
}

impl Diag {
    fn info(&self, msg: &str) {
        if self.verbose {
            eprintln!("proompt: {msg}");
        }
    }
    fn warn(&self, msg: &str) {
        if !self.quiet {
            eprintln!("proompt: warning: {msg}");
        }
    }
}

fn command_name(c: &Command) -> &'static str {
    match c {
        Command::Generate(_) => "generate",
        Command::Optimize(_) => "optimize",
        Command::Validate(_) => "validate",
        Command::Models(_) => "models",
        Command::Config { .. } => "config",
    }
}

fn to_usize(v: Option<u64>) -> Option<usize> {
    v.map(|n| usize::try_from(n).unwrap_or(usize::MAX))
}

fn print_stdout(text: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|_| out.flush())
        .map_err(|e| Error::Output(format!("cannot write to stdout: {e}")))
}

/// Run the parsed command and return the process exit code.
pub fn run(cli: Cli) -> u8 {
    let diag = Diag { verbose: cli.verbose, quiet: cli.quiet };
    let name = command_name(&cli.command);
    let result = match &cli.command {
        Command::Generate(a) => generate(&cli, a, Mode::Generate, &diag),
        Command::Optimize(a) => generate(&cli, a, Mode::Optimize, &diag),
        Command::Validate(a) => validate(&cli, a),
        Command::Models(a) => models(&cli, a, &diag),
        Command::Config { action } => config_cmd(&cli, action),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            if cli.format == Format::Json {
                let mut r = Report::new(name);
                r.set_error(&e);
                if let Ok(s) = output::to_json(&r) {
                    let _ = print_stdout(&s);
                }
            }
            eprintln!("proompt: error: {e}");
            e.exit_code()
        }
    }
}

fn load_config(cli: &Cli, overrides: CliOverrides) -> Result<Config> {
    let env = EnvOverrides::from_process();
    config::load(cli.config.as_deref(), &env, &overrides)
}

fn read_input(inline: Option<&str>, format: InputFormat) -> Result<(String, Vec<optimizer::ContextDoc>)> {
    let stdin = std::io::stdin();
    let is_term = stdin.is_terminal();
    input::resolve_input(inline, format, is_term, || input::read_limited(stdin.lock(), "standard input"))
}

fn generate(cli: &Cli, a: &GenArgs, mode: Mode, diag: &Diag) -> Result<u8> {
    let cfg = load_config(
        cli,
        CliOverrides {
            generator_model: cli.model.clone(),
            reasoning: a.reasoning,
            verbosity: a.verbosity,
            depth: a.depth,
            objective: a.optimization,
            strategy: a.strategy,
            max_prompt_chars: to_usize(a.max_prompt_chars),
            max_output_tokens: a.max_output_tokens,
            total_token_budget: a.total_token_budget,
            max_iterations: a.max_iterations,
        },
    )?;
    let (text, mut context) = read_input(a.input.as_deref(), a.input_format)?;
    if context.len() + a.file.len() > MAX_CONTEXT_FILES {
        return Err(Error::Input(format!("at most {MAX_CONTEXT_FILES} context documents are allowed")));
    }
    for f in &a.file {
        context.push(input::read_context_file(f)?);
    }
    let provider = HttpProvider::new(&cfg.provider)?;
    diag.info(&format!(
        "endpoint {} | generator model {} | target {} | up to {} request(s)",
        display_url(&cfg.provider.base_url),
        cfg.provider.generator_model,
        cfg.target.id,
        cfg.limits.max_iterations
    ));

    let req = OptimizeRequest { mode, kind: a.kind, input: text, context };
    let outcome = optimizer::run(&provider, &cfg, &req);

    let mut report = Report::new(if mode == Mode::Generate { "generate" } else { "optimize" });
    report.instruction_type = Some(a.kind);
    report.target_model = Some(cfg.target.id.clone());
    report.generator_model = Some(cfg.provider.generator_model.clone());
    report.validation = outcome.validation;
    report.controls = Some(cfg.controls);
    report.reasoning = Some(outcome.reasoning);
    report.usage = Some(outcome.usage);
    report.requests = outcome.requests;
    report.stop_reason = Some(outcome.stop_reason);
    report.assumptions = outcome.assumptions;
    report.warnings = outcome.warnings;
    report.artifacts = outcome.artifacts;
    report.estimated_prompt_tokens = report
        .artifacts
        .iter()
        .find(|a| a.role == ArtifactRole::Primary)
        .map(|a| TokenCount::estimated(estimate_tokens(&a.content)));

    for (i, r) in report.requests.iter().enumerate() {
        diag.info(&format!(
            "request {} ({:?}): valid={:?} max_tokens={} budget_charged={}",
            i + 1,
            r.purpose,
            r.valid,
            r.max_tokens,
            r.budget_charged
        ));
    }
    for w in &report.warnings {
        diag.warn(w);
    }

    let mut error = outcome.error;
    if error.is_none() {
        if let Some(dir) = &a.output {
            match output::write_artifacts(dir, &report.artifacts, a.force) {
                Ok(paths) => report.written_files = paths.iter().map(|p| p.display().to_string()).collect(),
                Err(e) => error = Some(e),
            }
        }
    }

    match error {
        None => {
            print_stdout(&output::render_report(&report, cli.format)?)?;
            Ok(0)
        }
        Some(e) => {
            report.set_error(&e);
            if cli.format == Format::Json {
                print_stdout(&output::to_json(&report)?)?;
            }
            eprintln!("proompt: error: {e}");
            Ok(e.exit_code())
        }
    }
}

fn validate(cli: &Cli, a: &ValidateArgs) -> Result<u8> {
    let cfg = load_config(cli, CliOverrides { max_prompt_chars: to_usize(a.max_prompt_chars), ..Default::default() })?;
    let (text, _) = read_input(a.input.as_deref(), InputFormat::Text)?;
    // Validate exactly what was supplied, except a single trailing newline
    // added by shells and editors.
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    let v = validate_prompt(text, a.kind, cfg.limits.max_prompt_chars);
    let mut report = Report::new("validate");
    report.instruction_type = Some(a.kind);
    report.target_model = Some(cfg.target.id.clone());
    report.estimated_prompt_tokens = Some(TokenCount::estimated(estimate_tokens(text)));
    let valid = v.valid;
    let summary = v.summary();
    report.validation = Some(v);
    if valid {
        print_stdout(&output::render_report(&report, cli.format)?)?;
        return Ok(0);
    }
    let e = Error::Validation(summary);
    report.set_error(&e);
    print_stdout(&output::render_report(&report, cli.format)?)?;
    Ok(e.exit_code())
}

fn models(cli: &Cli, a: &ModelsArgs, diag: &Diag) -> Result<u8> {
    let cfg = load_config(cli, CliOverrides { generator_model: cli.model.clone(), ..Default::default() })?;
    let mut listed: Option<Vec<String>> = None;
    if a.check {
        let provider = HttpProvider::new(&cfg.provider)?;
        diag.info(&format!("querying {}/models", display_url(&cfg.provider.base_url)));
        listed = Some(provider.list_models()?);
    }
    let availability = |name: &str| match &listed {
        Some(ids) => json!({"listed": ids.iter().any(|m| m == name), "source": "verified"}),
        None => json!({"listed": null, "source": "unknown"}),
    };
    let value = json!({
        "schema_version": proompt::JSON_SCHEMA_VERSION,
        "proompt_version": proompt::VERSION,
        "command": "models",
        "status": "ok",
        "endpoint": display_url(&cfg.provider.base_url),
        "target": {
            "profile": cfg.target,
            "availability": availability(&cfg.target.provider_model),
        },
        "generator": {
            "name": cfg.provider.generator_model,
            "availability": availability(&cfg.provider.generator_model),
        },
    });
    match cli.format {
        Format::Json => print_stdout(&output::to_json(&value)?)?,
        Format::Text | Format::Markdown => print_stdout(&models_text(&cfg, &value))?,
    }
    Ok(0)
}

fn cap_str<T: std::fmt::Display>(c: &proompt::model::Capability<T>) -> String {
    match &c.value {
        Some(v) => format!("{v} ({})", source_str(c.source)),
        None => "unknown".into(),
    }
}

fn source_str(s: proompt::model::CapabilitySource) -> &'static str {
    match s {
        proompt::model::CapabilitySource::Verified => "verified",
        proompt::model::CapabilitySource::Configured => "configured",
        proompt::model::CapabilitySource::Unknown => "unknown",
    }
}

fn models_text(cfg: &Config, v: &serde_json::Value) -> String {
    let t = &cfg.target;
    let avail = |key: &str| match v[key]["availability"]["listed"].as_bool() {
        Some(true) => "listed by endpoint (verified)",
        Some(false) => "NOT listed by endpoint (verified)",
        None => "not checked (use --check)",
    };
    format!(
        "{} ({}) [built-in profile]\n  provider model:           {}\n  availability:             {}\n  native reasoning control: {}\n  context window:           {}\n  max output tokens:        {}\n  structured output:        {}\n  quantization:             {}\ngenerator model: {}\n  availability:             {}\n",
        t.id,
        t.display_name,
        t.provider_model,
        avail("target"),
        cap_str(&t.native_reasoning_control),
        cap_str(&t.context_window),
        cap_str(&t.max_output_tokens),
        cap_str(&t.structured_output),
        cap_str(&t.quantization),
        cfg.provider.generator_model,
        avail("generator"),
    )
}

fn config_target_path(cli: &Cli) -> Result<PathBuf> {
    let env = EnvOverrides::from_process();
    config::config_file_path(cli.config.as_deref(), &env, |k| std::env::var(k).ok())
        .map(|(p, _)| p)
        .ok_or_else(|| Error::Config("cannot determine configuration path; set XDG_CONFIG_HOME or HOME".into()))
}

fn config_cmd(cli: &Cli, action: &ConfigAction) -> Result<u8> {
    match action {
        ConfigAction::Path => {
            let p = config_target_path(cli)?;
            let exists = p.is_file();
            let text = match cli.format {
                Format::Json => output::to_json(&json!({
                    "schema_version": proompt::JSON_SCHEMA_VERSION,
                    "proompt_version": proompt::VERSION,
                    "command": "config",
                    "status": "ok",
                    "path": p.display().to_string(),
                    "exists": exists,
                }))?,
                _ => format!("{}{}\n", p.display(), if exists { "" } else { " (not found)" }),
            };
            print_stdout(&text)?;
        }
        ConfigAction::Init => {
            let p = config_target_path(cli)?;
            create_private_dir(&p)?;
            output::write_file_safely(&p, config::EXAMPLE_CONFIG, false)?;
            let text = match cli.format {
                Format::Json => output::to_json(&json!({
                    "schema_version": proompt::JSON_SCHEMA_VERSION,
                    "proompt_version": proompt::VERSION,
                    "command": "config",
                    "status": "ok",
                    "path": p.display().to_string(),
                    "created": true,
                }))?,
                _ => format!("created {}\n", p.display()),
            };
            print_stdout(&text)?;
        }
        ConfigAction::Show => {
            let cfg = load_config(cli, CliOverrides { generator_model: cli.model.clone(), ..Default::default() })?;
            let key = if cfg.provider.api_key.is_some() { "set (redacted)" } else { "not set" };
            let value = json!({
                "schema_version": proompt::JSON_SCHEMA_VERSION,
                "proompt_version": proompt::VERSION,
                "command": "config",
                "status": "ok",
                "config_file": cfg.source.as_ref().map(|p| p.display().to_string()),
                "provider": {
                    "base_url": cfg.provider.base_url.as_str(),
                    "generator_model": cfg.provider.generator_model,
                    "api_key": key,
                    "timeout_secs": cfg.provider.timeout_secs,
                    "temperature": cfg.provider.temperature,
                    "allow_remote": cfg.provider.allow_remote,
                },
                "target": cfg.target,
                "optimization": cfg.controls,
                "limits": cfg.limits,
            });
            let text = match cli.format {
                Format::Json => output::to_json(&value)?,
                _ => format!(
                    "config_file = {}\n\n[provider]\nbase_url = {}\ngenerator_model = {}\napi_key ({ENV_API_KEY}) = {key}\ntimeout_secs = {}\ntemperature = {}\nallow_remote = {}\n\n[target]\nid = {}\nprovider_model = {}\n\n[optimization]\nreasoning = {}\nverbosity = {}\ndepth = {}\nobjective = {}\nstrategy = {}\n\n[limits]\nmax_prompt_chars = {}\nmax_input_tokens = {}\nmax_output_tokens = {}\ntotal_token_budget = {}\nmax_iterations = {}\n",
                    cfg.source.as_ref().map_or("(none, using defaults)".to_string(), |p| p.display().to_string()),
                    cfg.provider.base_url,
                    cfg.provider.generator_model,
                    cfg.provider.timeout_secs,
                    cfg.provider.temperature,
                    cfg.provider.allow_remote,
                    cfg.target.id,
                    cfg.target.provider_model,
                    cfg.controls.reasoning,
                    cfg.controls.verbosity,
                    cfg.controls.depth,
                    cfg.controls.objective,
                    cfg.controls.strategy,
                    cfg.limits.max_prompt_chars,
                    cfg.limits.max_input_tokens.map_or("unset".into(), |v| v.to_string()),
                    cfg.limits.max_output_tokens,
                    cfg.limits.total_token_budget.map_or("unset".into(), |v| v.to_string()),
                    cfg.limits.max_iterations,
                ),
            };
            print_stdout(&text)?;
        }
    }
    Ok(0)
}

fn create_private_dir(file: &Path) -> Result<()> {
    let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return Ok(());
    };
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir).map_err(|e| Error::Output(format!("cannot create {}: {e}", dir.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> std::result::Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("proompt").chain(args.iter().copied()))
    }

    #[test]
    fn clap_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_generate_options() {
        let cli = parse(&[
            "generate",
            "--type",
            "goal",
            "--input",
            "x",
            "--reasoning",
            "high",
            "--verbosity",
            "minimal",
            "--depth",
            "deep",
            "--optimization",
            "tokens",
            "--strategy",
            "refine",
            "--max-prompt-chars",
            "300",
            "--max-output-tokens",
            "512",
            "--total-token-budget",
            "4000",
            "--max-iterations",
            "3",
            "--format",
            "json",
            "--model",
            "gen",
        ])
        .unwrap();
        assert_eq!(cli.format, Format::Json);
        assert_eq!(cli.model.as_deref(), Some("gen"));
        let Command::Generate(a) = cli.command else { panic!("wrong command") };
        assert_eq!(a.kind, InstructionType::Goal);
        assert_eq!(a.reasoning, Some(Reasoning::High));
        assert_eq!(a.verbosity, Some(Verbosity::Minimal));
        assert_eq!(a.depth, Some(Depth::Deep));
        assert_eq!(a.optimization, Some(Objective::Tokens));
        assert_eq!(a.strategy, Some(Strategy::Refine));
        assert_eq!(a.max_prompt_chars, Some(300));
        assert_eq!(a.max_iterations, Some(3));
    }

    #[test]
    fn defaults_when_flags_omitted() {
        let cli = parse(&["optimize"]).unwrap();
        assert_eq!(cli.format, Format::Text);
        let Command::Optimize(a) = cli.command else { panic!("wrong command") };
        assert_eq!(a.kind, InstructionType::Natural);
        assert_eq!(a.input_format, InputFormat::Text);
        assert!(a.reasoning.is_none() && a.max_iterations.is_none());
    }

    #[test]
    fn rejects_invalid_values() {
        for args in [
            &["generate", "--max-iterations", "6"][..],
            &["generate", "--max-iterations", "0"],
            &["generate", "--reasoning", "extreme"],
            &["generate", "--type", "poem"],
            &["generate", "--format", "xml"],
            &["generate", "--force"],
            &["generate", "--max-prompt-chars", "0"],
            &["--verbose", "--quiet", "models"],
            &["deploy"],
        ] {
            assert!(parse(args).is_err(), "accepted {args:?}");
        }
    }

    #[test]
    fn global_options_work_after_subcommand() {
        let cli = parse(&["models", "--format", "json", "--config", "/tmp/x.toml", "-q"]).unwrap();
        assert_eq!(cli.format, Format::Json);
        assert!(cli.quiet);
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/x.toml")));
    }
}
