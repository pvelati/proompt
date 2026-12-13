//! Command-line interface: argument parsing and command dispatch.
//! Business logic lives in the `proompt` library and does not depend on clap.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use serde_json::json;

use proompt::bench::{self, BenchOptions, BenchReport, BenchStatus, Execution, Gates};
use proompt::bundle::{self, BundleRequest};
use proompt::calibrate::{self, Scored};
use proompt::config::{
    self, CliOverrides, Config, Depth, EnvOverrides, Objective, Preset, Reasoning, Strategy, Verbosity, ENV_API_KEY,
    ENV_JUDGE_API_KEY,
};
use proompt::error::{Error, Result};
use proompt::hash::content_hash;
use proompt::history;
use proompt::input::{self, InputFormat, MAX_CONTEXT_FILES};
use proompt::judge::{self, Judge, Judgement, Preference, DEFAULT_MIN_CONFIDENCE};
use proompt::model::ModelProfile;
use proompt::optimizer::{self, ArtifactRole, ContextDoc, Estimate, Mode, OptimizeRequest, Outcome, MAX_CANDIDATES};
use proompt::output::{self, FileValidation, Format, Report};
use proompt::provider::{display_url, HttpProvider};
use proompt::search::{self, SearchOptions, DEFAULT_ROUNDS, MAX_ROUNDS};
use proompt::suite;
use proompt::tier::Tier;
use proompt::tokens::{estimate_tokens, TokenCount};
use proompt::validation::{validate_prompt, InstructionType, ValidationReport};

const AFTER_HELP: &str = "\
Input:
  --input TEXT      use TEXT as the input
  --input -         read the input from standard input
  (omitted)         read standard input when it is not a terminal
  --file PATH       add an explicitly selected context document (repeatable)

History (opt-in, file-based):
  --history DIR, PROOMPT_HISTORY_DIR, or [history] dir in the config file
  stores every generate/optimize/bundle run under DIR; see `proompt history --help`

Prompt style tier (pick one; default local-medium):
  --tier TIER       local-small, local-medium, local-high, or frontier
  --params SIZE     parameter size that selects a tier, e.g. 7b or 700m
  [target] tier in the config file sets it too; old [target] profile names are
  mapped to a tier with a warning

Judge (opt-in, Jev by TypeSafe):
  `evaluate` and --judge send the instruction to the [judge] endpoint; a remote
  endpoint requires [judge] allow_remote = true and TYPESAFE_API_KEY

Exit codes:
  0 success           1 internal error      2 usage error
  3 configuration     4 input               5 provider/timeout/malformed response
  6 validation failed 7 token budget        8 output/file exists";

#[derive(Debug, Parser)]
#[command(name = "proompt", version, about = "Local-first, model-aware AI instruction optimizer", after_help = AFTER_HELP)]
pub struct Cli {
    /// Configuration file: .toml, .yaml/.yml, or .json (default: $XDG_CONFIG_HOME/proompt/config.toml)
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Generator model name used for requests
    #[arg(long, global = true, value_name = "NAME")]
    pub model: Option<String>,
    /// Prompt-style tier: local-small, local-medium, local-high, frontier
    #[arg(long, global = true, value_name = "TIER", conflicts_with = "params")]
    pub tier: Option<Tier>,
    /// Parameter size that selects the tier, e.g. 7b or 700m
    #[arg(long, global = true, value_name = "SIZE", value_parser = validate_params, conflicts_with = "tier")]
    pub params: Option<String>,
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
    /// Generate an agent hand-off: GOAL.md, ARCHITECTURE.md, extra documents, and a /goal PROMPT.txt
    Bundle(BundleArgs),
    /// Validate an instruction locally without contacting any endpoint
    Validate(ValidateArgs),
    /// Validate an instruction and score it with the Jev judge (quality gate for CI)
    Evaluate(EvaluateArgs),
    /// Show the target model profile and capability provenance
    Models(ModelsArgs),
    /// Inspect or initialise configuration
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// List or show runs stored in the file-based history
    History(HistoryArgs),
    /// Benchmark the optimizer on a suite of synthetic tasks (scores generated instructions; never runs them)
    Bench(BenchArgs),
    /// Ask the Jev judge which of two instructions is better (both orders, to expose position bias)
    Compare(CompareArgs),
    /// Measure how well judge scores agree with human good/bad labels
    Calibrate(CalibrateArgs),
    /// Run several commands from JSON Lines ({"id", "args"}) and print one JSON result per line
    Batch(BatchArgs),
}

#[derive(Debug, Args)]
pub struct CompareArgs {
    /// Instruction type: natural, system, user, project, goal
    #[arg(long = "type", value_name = "TYPE", default_value = "natural")]
    pub kind: InstructionType,
    /// Baseline instruction file (A)
    pub baseline: PathBuf,
    /// Candidate instruction file (B)
    pub candidate: PathBuf,
    /// Maximum characters in each prompt (default 499)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=1_000_000))]
    pub max_prompt_chars: Option<u64>,
    /// Exit 6 when the baseline consistently wins, or the candidate is invalid while the baseline is valid
    #[arg(long)]
    pub fail_on_regression: bool,
}

#[derive(Debug, Args)]
pub struct CalibrateArgs {
    /// Labels file (JSON Lines: {"id"?, "type", "prompt", "label": "good"|"bad"})
    #[arg(long, value_name = "FILE")]
    pub labels: PathBuf,
    /// Threshold to evaluate, as used by `evaluate --min-quality`
    #[arg(long, value_name = "Q", default_value_t = 0.7, value_parser = unit_interval)]
    pub min_quality: f64,
}

#[derive(Debug, Args)]
pub struct BatchArgs {
    /// JSON Lines file with one {"id": "...", "args": ["generate", "--input", "..."]} per line (default: stdin)
    #[arg(long, value_name = "FILE")]
    pub input: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct BenchArgs {
    /// Suite file (JSON Lines); default: the built-in suite
    #[arg(long, value_name = "FILE")]
    pub suite: Option<PathBuf>,
    /// Run each case N times (1-20); a case fails only when most repeats fail
    #[arg(long, value_name = "N", default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=20))]
    pub repeats: u32,
    /// Only run the first N cases
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub max_cases: Option<u64>,
    /// Score every instruction with the Jev judge (enables judge-min-quality assertions)
    #[arg(long)]
    pub judge: bool,
    /// Candidates per case, as in generate (2-5)
    #[arg(long, value_name = "N", requires = "judge", value_parser = clap::value_parser!(u32).range(2..=i64::from(MAX_CANDIDATES)))]
    pub candidates: Option<u32>,
    /// Improvement rounds for --strategy reflect (1-10, default 3)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_ROUNDS)))]
    pub rounds: Option<u32>,
    /// Strategy: single, refine, reflect (reflect requires --judge)
    #[arg(long, value_name = "STRATEGY")]
    pub strategy: Option<Strategy>,
    /// Preset: light, medium, heavy (explicit flags win)
    #[arg(long, value_name = "PRESET")]
    pub preset: Option<Preset>,
    /// Maximum LLM requests per optimization run (1-5)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=5))]
    pub max_iterations: Option<u32>,
    /// Maximum output tokens per request
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub max_output_tokens: Option<u32>,
    /// Token budget per case run
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub total_token_budget: Option<u64>,
    /// Stop starting new runs once this many budget tokens were used across the whole benchmark
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub max_total_tokens: Option<u64>,
    /// Sampling seed sent to the generator
    #[arg(long, value_name = "N")]
    pub seed: Option<u64>,
    /// Cache identical requests in DIR; a rerun replays them without contacting the endpoints
    #[arg(long, value_name = "DIR")]
    pub cache: Option<PathBuf>,
    /// Previous `bench --format json` report to compare against (regressions, model drift)
    #[arg(long, value_name = "FILE")]
    pub baseline: Option<PathBuf>,
    /// Fail (exit 6) when the case-level pass rate (0-1) is below this value
    #[arg(long, value_name = "RATE", value_parser = unit_interval)]
    pub fail_under: Option<f64>,
    /// Fail (exit 6) when the case-level pass rate drops more than D (0-1) below the baseline
    #[arg(long, value_name = "D", requires = "baseline", value_parser = unit_interval)]
    pub max_drop: Option<f64>,
    /// Also write the JSON report to FILE (replaced if it exists)
    #[arg(long, value_name = "FILE")]
    pub report: Option<PathBuf>,
    /// Also write a JUnit XML report to FILE (replaced if it exists)
    #[arg(long, value_name = "FILE")]
    pub junit: Option<PathBuf>,
    /// Emit GitHub Actions error annotations on stderr for failed runs and gates
    #[arg(long)]
    pub github_annotations: bool,
    /// Record this benchmark run in the history directory DIR
    #[arg(long, value_name = "DIR", conflicts_with = "no_history")]
    pub history: Option<PathBuf>,
    /// Do not record this benchmark in history even if a history directory is configured
    #[arg(long)]
    pub no_history: bool,
    /// Print a worst-case cost estimate without sending anything
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct HistoryArgs {
    /// History directory (overrides PROOMPT_HISTORY_DIR and [history] dir)
    #[arg(long, value_name = "DIR")]
    pub history: Option<PathBuf>,
    #[command(subcommand)]
    pub action: HistoryAction,
}

#[derive(Debug, Subcommand)]
pub enum HistoryAction {
    /// List stored runs, oldest first
    List {
        /// Only runs of this instruction type
        #[arg(long = "type", value_name = "TYPE")]
        kind: Option<InstructionType>,
        /// Show only the most recent N runs
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
        last: Option<u64>,
    },
    /// Show the stored request and report of one run
    Show {
        /// Entry id as printed by `history list`
        id: String,
    },
}

#[derive(Debug, Args)]
pub struct GenArgs {
    /// Instruction type: natural, system, user, project, goal
    #[arg(long = "type", value_name = "TYPE", default_value = "natural")]
    pub kind: InstructionType,
    #[command(flatten)]
    pub run: RunArgs,
}

#[derive(Debug, Args)]
pub struct BundleArgs {
    /// Extra document NAME or NAME=PURPOSE (e.g. REPO.md, "EXTRA-STUFF.md=Deployment notes"); repeatable
    #[arg(long, value_name = "SPEC")]
    pub doc: Vec<String>,
    /// Do not generate ARCHITECTURE.md
    #[arg(long)]
    pub no_architecture: bool,
    #[command(flatten)]
    pub run: RunArgs,
}

/// Options shared by the commands that call the generator.
#[derive(Debug, Args)]
pub struct RunArgs {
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
    /// Strategy: single, refine, reflect (reflect requires --judge)
    #[arg(long, value_name = "STRATEGY")]
    pub strategy: Option<Strategy>,
    /// Preset for strategy, requests, output tokens and budget: light, medium, heavy (explicit flags win)
    #[arg(long, value_name = "PRESET")]
    pub preset: Option<Preset>,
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
    /// Record this run in the history directory DIR
    #[arg(long, value_name = "DIR", conflicts_with = "no_history")]
    pub history: Option<PathBuf>,
    /// Do not record this run even if a history directory is configured
    #[arg(long)]
    pub no_history: bool,
    /// Score the result with the Jev judge; with --strategy refine or reflect, address its findings
    #[arg(long)]
    pub judge: bool,
    /// Generate N candidates in different styles and keep the one the judge scores highest (2-5)
    #[arg(long, value_name = "N", requires = "judge", value_parser = clap::value_parser!(u32).range(2..=i64::from(MAX_CANDIDATES)))]
    pub candidates: Option<u32>,
    /// Improvement rounds for --strategy reflect (1-10, default 3)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_ROUNDS)))]
    pub rounds: Option<u32>,
    /// Sampling seed sent to the generator, for more reproducible runs where the server honours it
    #[arg(long, value_name = "N")]
    pub seed: Option<u64>,
    /// Cache identical generator and judge requests as JSON files in DIR (replays responses offline)
    #[arg(long, value_name = "DIR")]
    pub cache: Option<PathBuf>,
    /// Build the request(s) and print a worst-case cost estimate without sending anything
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Instruction type: natural, system, user, project, goal
    #[arg(long = "type", value_name = "TYPE", default_value = "natural")]
    pub kind: InstructionType,
    /// Prompt text, or "-" for standard input
    #[arg(long, value_name = "TEXT", conflicts_with = "path")]
    pub input: Option<String>,
    /// Input format: text, or json ({"input": "..."})
    #[arg(long, value_name = "FORMAT", default_value = "text", conflicts_with = "path")]
    pub input_format: InputFormat,
    /// Prompt file to validate; repeatable. Exit code 6 if any file is invalid
    #[arg(long, value_name = "FILE")]
    pub path: Vec<PathBuf>,
    /// Also emit GitHub Actions error annotations on stderr for invalid prompts
    #[arg(long)]
    pub github_annotations: bool,
    /// Maximum characters in the prompt (default 499)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=1_000_000))]
    pub max_prompt_chars: Option<u64>,
}

#[derive(Debug, Args)]
pub struct EvaluateArgs {
    #[command(flatten)]
    pub check: ValidateArgs,
    #[command(flatten)]
    pub gate: EvalGate,
}

#[derive(Debug, Clone, Copy, Args)]
pub struct EvalGate {
    /// Fail (exit 6) when the judge quality (0-1) is below this value
    #[arg(long, value_name = "Q", default_value_t = 0.7, value_parser = unit_interval)]
    pub min_quality: f64,
    /// Answers less confident than this (0-1) are reported as uncertain, for human review
    #[arg(long, value_name = "C", default_value_t = DEFAULT_MIN_CONFIDENCE, value_parser = unit_interval)]
    pub min_confidence: f64,
}

fn unit_interval(s: &str) -> std::result::Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|v| (0.0..=1.0).contains(v))
        .ok_or_else(|| format!("'{s}' is not a number between 0 and 1"))
}

#[derive(Debug, Args)]
pub struct ModelsArgs {
    /// Query the endpoint's /models list to verify model availability
    #[arg(long)]
    pub check: bool,
    /// List built-in and external model profiles without loading the configuration
    #[arg(long, conflicts_with = "check")]
    pub list: bool,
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
        Command::Bundle(_) => "bundle",
        Command::Validate(_) => "validate",
        Command::Evaluate(_) => "evaluate",
        Command::Models(_) => "models",
        Command::Config { .. } => "config",
        Command::History(_) => "history",
        Command::Bench(_) => "bench",
        Command::Compare(_) => "compare",
        Command::Calibrate(_) => "calibrate",
        Command::Batch(_) => "batch",
    }
}

fn to_usize(v: Option<u64>) -> Option<usize> {
    v.map(|n| usize::try_from(n).unwrap_or(usize::MAX))
}

/// Validate `--params` at parse time so a bad size is a usage error (exit 2)
/// like every other enum-ish flag, not a configuration error.
fn validate_params(s: &str) -> std::result::Result<String, String> {
    proompt::tier::tier_from_params(s).map(|_| s.to_string()).map_err(|e| e.to_string())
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
        Command::Bundle(a) => bundle_cmd(&cli, a, &diag),
        Command::Validate(a) => validate(&cli, a, None),
        Command::Evaluate(a) => validate(&cli, &a.check, Some(a.gate)),
        Command::Models(a) => models(&cli, a, &diag),
        Command::Config { action } => config_cmd(&cli, action),
        Command::History(a) => history_cmd(&cli, a),
        Command::Bench(a) => bench_cmd(&cli, a, &diag),
        Command::Compare(a) => compare_cmd(&cli, a),
        Command::Calibrate(a) => calibrate_cmd(&cli, a, &diag),
        Command::Batch(a) => batch_cmd(&cli, a),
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

fn run_config(cli: &Cli, r: &RunArgs) -> Result<Config> {
    let mut overrides = CliOverrides {
        generator_model: cli.model.clone(),
        tier: cli.tier,
        params: cli.params.clone(),
        reasoning: r.reasoning,
        verbosity: r.verbosity,
        depth: r.depth,
        objective: r.optimization,
        strategy: r.strategy,
        max_prompt_chars: to_usize(r.max_prompt_chars),
        max_output_tokens: r.max_output_tokens,
        total_token_budget: r.total_token_budget,
        max_iterations: r.max_iterations,
        history_dir: r.history.clone(),
        seed: r.seed,
    };
    if let Some(p) = r.preset {
        p.apply(&mut overrides);
    }
    let cfg = load_config(cli, overrides)?;
    require_judge_for_reflect(&cfg, r.judge)?;
    Ok(cfg)
}

fn require_judge_for_reflect(cfg: &Config, judge: bool) -> Result<()> {
    if cfg.controls.strategy == Strategy::Reflect && !judge {
        return Err(Error::Config("strategy 'reflect' requires --judge".into()));
    }
    Ok(())
}

fn bench_cmd(cli: &Cli, a: &BenchArgs, diag: &Diag) -> Result<u8> {
    let mut suite = match &a.suite {
        Some(p) => suite::parse(&p.display().to_string(), &input::read_text_file(p)?)?,
        None => suite::default_suite()?,
    };
    if let Some(n) = to_usize(a.max_cases) {
        suite.truncate(n);
    }
    let baseline = match &a.baseline {
        Some(p) => Some(bench::Baseline::parse(&input::read_text_file(p)?)?),
        None => None,
    };
    let mut overrides = CliOverrides {
        generator_model: cli.model.clone(),
        tier: cli.tier,
        params: cli.params.clone(),
        strategy: a.strategy,
        max_output_tokens: a.max_output_tokens,
        total_token_budget: a.total_token_budget,
        max_iterations: a.max_iterations,
        history_dir: a.history.clone(),
        seed: a.seed,
        ..CliOverrides::default()
    };
    if let Some(p) = a.preset {
        p.apply(&mut overrides);
    }
    let cfg = load_config(cli, overrides)?;
    require_judge_for_reflect(&cfg, a.judge)?;
    let provider = HttpProvider::new(&cfg.provider)?.with_cache(a.cache.clone());
    let judge = if a.judge { Some(Judge::new(&cfg.judge)?.with_cache(a.cache.clone())) } else { None };
    let opts = BenchOptions {
        repeats: a.repeats,
        search: SearchOptions {
            candidates: a.candidates.unwrap_or(1),
            rounds: search::rounds_for(cfg.controls.strategy, a.rounds.unwrap_or(DEFAULT_ROUNDS)),
        },
        max_total_tokens: a.max_total_tokens,
    };
    diag.info(&format!(
        "suite {} | {} case(s) x {} repeat(s) | endpoint {}",
        suite.name,
        suite.cases.len(),
        a.repeats,
        display_url(&cfg.provider.base_url)
    ));

    let mut report = if a.dry_run {
        BenchReport::new(
            &cfg,
            &suite,
            a.judge,
            Execution::default(),
            Some(bench::estimate(&cfg, &suite, opts, a.judge)),
        )
    } else {
        let exec = bench::run(&provider, &cfg, judge.as_ref(), &suite, opts, |r| diag.info(&bench::run_line(r)));
        BenchReport::new(&cfg, &suite, a.judge, exec, None)
    };
    bench::finalize(&mut report, baseline.as_ref(), Gates { fail_under: a.fail_under, max_drop: a.max_drop });
    if !a.dry_run {
        let history_dir = if a.no_history { None } else { cfg.history_dir.as_ref() };
        if let Some(dir) = history_dir {
            match history::record_bench(dir, &report) {
                Ok(entry) => {
                    diag.info(&format!("recorded history entry {}", entry.display()));
                    report.history_entry = Some(entry.display().to_string());
                }
                Err(e) => {
                    let msg = format!("benchmark not recorded in history: {e}");
                    diag.warn(&msg);
                    report.warnings.push(msg);
                }
            }
        }
    }
    for w in &report.warnings {
        diag.warn(w);
    }
    if a.github_annotations {
        for r in &report.runs {
            if let Some(m) = bench::failure_message(r) {
                eprintln!(
                    "::warning title={}::{}",
                    gh_escape(&format!("proompt bench {}#{}", r.case, r.repeat), true),
                    gh_escape(&m, false)
                );
            }
        }
        for g in &report.gate_failures {
            eprintln!("::error title=proompt bench gate::{}", gh_escape(g, false));
        }
    }
    let json = output::to_json(&report)?;
    if let Some(p) = &a.report {
        output::write_file_safely(p, &json, true)?;
    }
    if let Some(p) = &a.junit {
        output::write_file_safely(p, &bench::junit(&report), true)?;
    }
    print_stdout(&match cli.format {
        Format::Json => json,
        Format::Text => bench::render_text(&report),
        Format::Markdown => bench::render_markdown(&report),
    })?;
    if report.status == BenchStatus::Failed {
        return Ok(Error::Validation(report.gate_failures.join("; ")).exit_code());
    }
    Ok(0)
}

fn read_run_input(r: &RunArgs) -> Result<(String, Vec<ContextDoc>)> {
    let (text, mut context) = read_input(r.input.as_deref(), r.input_format)?;
    if context.len() + r.file.len() > MAX_CONTEXT_FILES {
        return Err(Error::Input(format!("at most {MAX_CONTEXT_FILES} context documents are allowed")));
    }
    for f in &r.file {
        context.push(input::read_context_file(f)?);
    }
    Ok((text, context))
}

struct Prepared {
    cfg: Config,
    text: String,
    context: Vec<ContextDoc>,
    provider: HttpProvider,
    judge: Option<Judge>,
}

/// What the history entry records as the request.
struct HistoryInput<'a> {
    input: &'a str,
    context_names: Vec<String>,
}

/// Everything that can fail before any request is sent: configuration, input, endpoint policies.
fn prepare_run(cli: &Cli, r: &RunArgs, diag: &Diag) -> Result<Prepared> {
    let cfg = run_config(cli, r)?;
    let (text, context) = read_run_input(r)?;
    let provider = HttpProvider::new(&cfg.provider)?.with_cache(r.cache.clone());
    let judge = if r.judge { Some(Judge::new(&cfg.judge)?.with_cache(r.cache.clone())) } else { None };
    diag.info(&format!(
        "endpoint {} | generator model {} | target {} | up to {} request(s) per prompt",
        display_url(&cfg.provider.base_url),
        cfg.provider.generator_model,
        cfg.target.id,
        cfg.limits.max_iterations
    ));
    if judge.is_some() {
        diag.info(&format!("judge endpoint {} | model {}", display_url(&cfg.judge.base_url), cfg.judge.model));
    }
    Ok(Prepared { cfg, text, context, provider, judge })
}

/// Move an outcome into the report and return its error, if any.
fn fill_report(report: &mut Report, cfg: &Config, outcome: Outcome) -> Option<Error> {
    report.target_model = Some(cfg.target.id.clone());
    report.generator_model = Some(cfg.provider.generator_model.clone());
    report.seed = cfg.provider.seed;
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
    report.prompt_hash =
        report.artifacts.iter().find(|a| a.role == ArtifactRole::Primary).map(|a| content_hash(&a.content));
    for m in report.requests.iter().filter_map(|r| r.reported_model.as_ref()) {
        if !report.reported_models.contains(m) {
            report.reported_models.push(m.clone());
        }
    }
    outcome.error
}

/// Print a dry-run report: configuration and input were checked, nothing was sent.
fn finish_dry_run(cli: &Cli, cfg: &Config, mut report: Report, estimate: Estimate) -> Result<u8> {
    report.target_model = Some(cfg.target.id.clone());
    report.generator_model = Some(cfg.provider.generator_model.clone());
    report.controls = Some(cfg.controls);
    report.estimate = Some(estimate);
    print_stdout(&output::render_report(&report, cli.format)?)?;
    Ok(0)
}

/// Write artifacts, record history, and print the report.
fn finish_run(
    cli: &Cli,
    r: &RunArgs,
    cfg: &Config,
    mut report: Report,
    mut error: Option<Error>,
    hist: HistoryInput,
    diag: &Diag,
) -> Result<u8> {
    for (i, rec) in report.requests.iter().enumerate() {
        diag.info(&format!(
            "request {} ({:?}): valid={:?} max_tokens={} budget_charged={}",
            i + 1,
            rec.purpose,
            rec.valid,
            rec.max_tokens,
            rec.budget_charged
        ));
    }
    if let Some(j) = &report.judgement {
        diag.info(&judge::summary(j));
    }
    for w in &report.warnings {
        diag.warn(w);
    }

    if error.is_none() {
        if let Some(dir) = &r.output {
            match output::write_artifacts(dir, &report.artifacts, r.force) {
                Ok(paths) => report.written_files = paths.iter().map(|p| p.display().to_string()).collect(),
                Err(e) => error = Some(e),
            }
        }
    }

    if let Some(e) = &error {
        report.set_error(e);
    }
    let history_dir = if r.no_history { None } else { cfg.history_dir.as_ref() };
    if let Some(dir) = history_dir {
        match history::record(dir, &report, hist.input, &hist.context_names) {
            Ok(entry) => {
                diag.info(&format!("recorded history entry {}", entry.display()));
                report.history_entry = Some(entry.display().to_string());
            }
            Err(e) => {
                let msg = format!("run not recorded in history: {e}");
                diag.warn(&msg);
                report.warnings.push(msg);
            }
        }
    }

    match error {
        None => {
            print_stdout(&output::render_report(&report, cli.format)?)?;
            Ok(0)
        }
        Some(e) => {
            if cli.format == Format::Json {
                print_stdout(&output::to_json(&report)?)?;
            }
            eprintln!("proompt: error: {e}");
            Ok(e.exit_code())
        }
    }
}

fn generate(cli: &Cli, a: &GenArgs, mode: Mode, diag: &Diag) -> Result<u8> {
    let Prepared { cfg, text, context, provider, judge } = prepare_run(cli, &a.run, diag)?;
    let context_names: Vec<String> = context.iter().map(|c| c.name.clone()).collect();
    let req = OptimizeRequest::new(mode, a.kind, text, context);
    let opts = SearchOptions {
        candidates: a.run.candidates.unwrap_or(1),
        rounds: search::rounds_for(cfg.controls.strategy, a.run.rounds.unwrap_or(DEFAULT_ROUNDS)),
    };
    let mut report = Report::new(if mode == Mode::Generate { "generate" } else { "optimize" });
    report.instruction_type = Some(a.kind);
    if a.run.dry_run {
        let (runs, judged) = if judge.is_some() {
            let runs = opts.candidates + opts.rounds;
            (runs, runs)
        } else {
            (1, 0)
        };
        let est = optimizer::estimate(&cfg, &req).repeated(runs, judged, cfg.limits.total_token_budget);
        return finish_dry_run(cli, &cfg, report, est);
    }
    let (outcome, judgement) = match &judge {
        Some(j) => {
            let result = search::run(&provider, &cfg, &req, j, opts);
            report.search = result.attempts;
            (result.outcome, result.judgement)
        }
        None => (optimizer::run(&provider, &cfg, &req), None),
    };
    let error = fill_report(&mut report, &cfg, outcome);
    report.judgement = judgement;
    finish_run(cli, &a.run, &cfg, report, error, HistoryInput { input: &req.input, context_names }, diag)
}

fn bundle_cmd(cli: &Cli, a: &BundleArgs, diag: &Diag) -> Result<u8> {
    let extras = a.doc.iter().map(|d| bundle::parse_doc_spec(d)).collect::<Result<Vec<_>>>()?;
    let docs = bundle::document_plan(extras, !a.no_architecture)?;
    if a.run.candidates.is_some() || a.run.rounds.is_some() {
        return Err(Error::Config("bundle does not support --candidates or --rounds".into()));
    }
    let Prepared { cfg, text, context, provider, judge } = prepare_run(cli, &a.run, diag)?;
    if cfg.controls.strategy == Strategy::Reflect {
        return Err(Error::Config("bundle does not support strategy 'reflect'".into()));
    }
    let context_names: Vec<String> = context.iter().map(|c| c.name.clone()).collect();
    let req = BundleRequest { input: text, context, docs };
    let mut report = Report::new("bundle");
    report.instruction_type = Some(InstructionType::Goal);
    if a.run.dry_run {
        let est = bundle::estimate(&cfg, &req);
        let est = Estimate { judge_requests: u32::from(judge.is_some()), ..est };
        return finish_dry_run(cli, &cfg, report, est);
    }
    let outcome = bundle::run(&provider, &cfg, &req);
    let error = fill_report(&mut report, &cfg, outcome);
    if let (None, Some(j)) = (&error, &judge) {
        let prompt = report.artifacts.iter().find(|x| x.role == ArtifactRole::Primary).map(|x| x.content.clone());
        if let Some(prompt) = prompt {
            match j.evaluate(InstructionType::Goal, &prompt, DEFAULT_MIN_CONFIDENCE) {
                Ok(v) => report.judgement = Some(v),
                Err(e) => report.warnings.push(format!("judge failed: {e}")),
            }
        }
    }
    finish_run(cli, &a.run, &cfg, report, error, HistoryInput { input: &req.input, context_names }, diag)
}

/// Strip a single trailing newline added by shells and editors; everything else is validated as supplied.
fn strip_one_newline(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

/// Escape a GitHub Actions workflow-command value (`property` also escapes `:` and `,`).
fn gh_escape(s: &str, property: bool) -> String {
    let mut out = s.replace('%', "%25").replace('\r', "%0D").replace('\n', "%0A");
    if property {
        out = out.replace(':', "%3A").replace(',', "%2C");
    }
    out
}

fn annotate(file: Option<&str>, v: &proompt::validation::ValidationReport) {
    let location = file.map_or(String::new(), |f| format!("file={},", gh_escape(f, true)));
    for i in &v.issues {
        eprintln!(
            "::error {location}title={}::{}",
            gh_escape(&format!("proompt {}", i.code), true),
            gh_escape(&i.message, false)
        );
    }
}

fn annotate_judgement(file: Option<&str>, j: &Judgement, below_quality: bool) {
    let location = file.map_or(String::new(), |f| format!("file={},", gh_escape(f, true)));
    let level = if below_quality { "error" } else { "warning" };
    for f in &j.findings {
        eprintln!("::{level} {location}title={}::{}", gh_escape("proompt judge", true), gh_escape(f, false));
    }
    if !j.uncertain.is_empty() {
        let msg = format!("low-confidence judge answers, review manually: {}", j.uncertain.join(", "));
        eprintln!("::warning {location}title={}::{}", gh_escape("proompt judge", true), gh_escape(&msg, false));
    }
}

struct Assessment {
    validation: ValidationReport,
    judgement: Option<Judgement>,
    tokens: TokenCount,
    failures: Vec<String>,
}

/// `validate` (no gate) or `evaluate` (judge with gate).
fn validate(cli: &Cli, a: &ValidateArgs, gate: Option<EvalGate>) -> Result<u8> {
    let cfg = load_config(
        cli,
        CliOverrides {
            max_prompt_chars: to_usize(a.max_prompt_chars),
            tier: cli.tier,
            params: cli.params.clone(),
            ..Default::default()
        },
    )?;
    let max = cfg.limits.max_prompt_chars;
    let judge = if gate.is_some() { Some(Judge::new(&cfg.judge)?) } else { None };
    let mut report = Report::new(if gate.is_some() { "evaluate" } else { "validate" });
    report.instruction_type = Some(a.kind);
    report.target_model = Some(cfg.target.id.clone());
    report.warnings.extend(cfg.warnings.iter().cloned());

    let assess = |text: &str, file: Option<&str>| -> Result<Assessment> {
        let validation = validate_prompt(text, a.kind, max);
        let mut failures = Vec::new();
        if !validation.valid {
            failures.push(validation.summary());
        }
        let judgement = match (&judge, gate) {
            (Some(j), Some(g)) => Some(j.evaluate(a.kind, text, g.min_confidence)?),
            _ => None,
        };
        let mut below = false;
        if let (Some(j), Some(g)) = (&judgement, gate) {
            if j.quality < g.min_quality {
                below = true;
                failures.push(format!("judge quality {:.2} is below --min-quality {:.2}", j.quality, g.min_quality));
            }
        }
        if a.github_annotations {
            annotate(file, &validation);
            if let Some(j) = &judgement {
                annotate_judgement(file, j, below);
            }
        }
        Ok(Assessment { validation, judgement, tokens: TokenCount::estimated(estimate_tokens(text)), failures })
    };

    let failures = if a.path.is_empty() {
        let (text, context) = read_input(a.input.as_deref(), a.input_format)?;
        if !context.is_empty() {
            return Err(Error::Input("validate and evaluate do not accept context documents".into()));
        }
        let res = assess(strip_one_newline(&text), None)?;
        report.prompt_hash = Some(content_hash(strip_one_newline(&text)));
        report.validation = Some(res.validation);
        report.judgement = res.judgement;
        report.estimated_prompt_tokens = Some(res.tokens);
        res.failures
    } else {
        let mut failed = Vec::new();
        for path in &a.path {
            let text = input::read_text_file(path)?;
            let display = path.display().to_string();
            let prompt = strip_one_newline(&text);
            let hash = content_hash(prompt);
            let res = assess(prompt, Some(&display))?;
            if report.prompt_hash.is_none() {
                report.prompt_hash = Some(hash.clone());
            }
            if !res.failures.is_empty() {
                failed.push(display.clone());
            }
            report.files.push(FileValidation {
                path: display,
                validation: res.validation,
                estimated_prompt_tokens: res.tokens,
                prompt_hash: hash,
                judgement: res.judgement,
            });
        }
        if failed.is_empty() {
            Vec::new()
        } else {
            vec![format!("{} of {} file(s) failed: {}", failed.len(), report.files.len(), failed.join(", "))]
        }
    };

    if !failures.is_empty() {
        report.set_error(&Error::Validation(failures.join("; ")));
    }
    print_stdout(&output::render_report(&report, cli.format)?)?;
    Ok(report.error.as_ref().map_or(0, |e| e.exit_code))
}

fn header(command: &str, status: &str) -> serde_json::Value {
    json!({
        "schema_version": proompt::JSON_SCHEMA_VERSION,
        "proompt_version": proompt::VERSION,
        "command": command,
        "status": status,
    })
}

fn preference_str(p: Option<Preference>) -> &'static str {
    match p {
        Some(Preference::A) => "baseline",
        Some(Preference::B) => "candidate",
        Some(Preference::Tie) => "tie",
        None => "inconsistent",
    }
}

fn compare_cmd(cli: &Cli, a: &CompareArgs) -> Result<u8> {
    let cfg = load_config(cli, CliOverrides { max_prompt_chars: to_usize(a.max_prompt_chars), ..Default::default() })?;
    let judge = Judge::new(&cfg.judge)?;
    let read = |p: &Path| input::read_text_file(p).map(|t| strip_one_newline(&t).to_string());
    let (base, cand) = (read(&a.baseline)?, read(&a.candidate)?);
    let max = cfg.limits.max_prompt_chars;
    let (vb, vc) = (validate_prompt(&base, a.kind, max), validate_prompt(&cand, a.kind, max));
    let pair = judge.compare(a.kind, &base, &cand)?;
    let verdict = preference_str(pair.winner);
    let regression = (vb.valid && !vc.valid) || pair.winner == Some(Preference::A);
    let failed = a.fail_on_regression && regression;
    let text = match cli.format {
        Format::Json => {
            let mut v = header("compare", if failed { "failed" } else { "ok" });
            v["instruction_type"] = json!(a.kind.as_str());
            v["baseline"] = json!({"path": a.baseline.display().to_string(), "validation": vb});
            v["candidate"] = json!({"path": a.candidate.display().to_string(), "validation": vc});
            v["verdict"] = json!(verdict);
            v["regression"] = json!(regression);
            v["pairwise"] = json!(pair);
            output::to_json(&v)?
        }
        _ => {
            let valid = |v: &ValidationReport| if v.valid { "valid" } else { "invalid" };
            let vote = |v: judge::Vote| format!("{} ({:.2})", preference_str(Some(v.preferred)), v.confidence);
            format!(
                "baseline: {} ({})\ncandidate: {} ({})\nbaseline shown first: {}\ncandidate shown first: {}\nverdict: {verdict}{}\n",
                a.baseline.display(),
                valid(&vb),
                a.candidate.display(),
                valid(&vc),
                vote(pair.a_first),
                vote(pair.b_first),
                if pair.consistent { "" } else { " (the answer depends on the order; review manually)" }
            )
        }
    };
    print_stdout(&text)?;
    Ok(if failed { Error::Validation(String::new()).exit_code() } else { 0 })
}

fn calibrate_cmd(cli: &Cli, a: &CalibrateArgs, diag: &Diag) -> Result<u8> {
    let cfg = load_config(cli, CliOverrides::default())?;
    let labels = calibrate::parse_labels(&a.labels.display().to_string(), &input::read_text_file(&a.labels)?)?;
    let judge = Judge::new(&cfg.judge)?;
    let mut samples = Vec::with_capacity(labels.len());
    for l in labels {
        let j = judge.evaluate(l.kind, &l.prompt, DEFAULT_MIN_CONFIDENCE)?;
        let id = l.id.unwrap_or_default();
        diag.info(&format!("{id}: {:?} quality {:.2}", l.label, j.quality));
        samples.push(Scored { id, label: l.label, quality: j.quality });
    }
    let m = calibrate::metrics(&samples, a.min_quality);
    let text = match cli.format {
        Format::Json => {
            let mut v = header("calibrate", "ok");
            v["labels"] = json!(a.labels.display().to_string());
            v["judge_model"] = json!(cfg.judge.model);
            v["metrics"] = json!(m);
            v["samples"] = json!(samples);
            output::to_json(&v)?
        }
        _ => calibrate::lines(&m).into_iter().map(|l| l + "\n").collect(),
    };
    print_stdout(&text)?;
    Ok(0)
}

/// Upper bound on batch items.
const MAX_BATCH_ITEMS: usize = 1000;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchItem {
    id: String,
    args: Vec<String>,
}

/// Set on every batch child so a nested batch is refused even if argument checks were bypassed.
const ENV_IN_BATCH: &str = "PROOMPT_IN_BATCH";

/// Parse and vet one batch line. Returns the item and the global flags it already sets, so the
/// parent's flags are forwarded only where the item does not override them.
fn batch_item(line: &str) -> std::result::Result<(BatchItem, Option<Cli>), String> {
    let item: BatchItem = serde_json::from_str(line).map_err(|e| format!("invalid batch item: {e}"))?;
    if item.args.is_empty() {
        return Err("args must not be empty".into());
    }
    if item.args.iter().any(|a| a == "--format" || a.starts_with("--format=")) {
        return Err("batch items always use --format json; remove --format".into());
    }
    // Arguments that clap rejects cannot reach any subcommand; the child reports the error.
    let parsed = Cli::try_parse_from(std::iter::once("proompt").chain(item.args.iter().map(String::as_str))).ok();
    if matches!(parsed.as_ref().map(|c| &c.command), Some(Command::Batch(_))) {
        return Err("batch items cannot run batch".into());
    }
    Ok((item, parsed))
}

/// The child command line: global flags from the parent that the item does not set, then
/// `--format json`, then the item's own arguments.
fn batch_child_args(cli: &Cli, item: &BatchItem, parsed: Option<&Cli>) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let sets = |f: fn(&Cli) -> bool| parsed.is_some_and(f);
    if let Some(c) = cli.config.as_ref().filter(|_| !sets(|p| p.config.is_some())) {
        args.extend(["--config".into(), c.clone().into_os_string()]);
    }
    if let Some(m) = cli.model.as_ref().filter(|_| !sets(|p| p.model.is_some())) {
        args.extend(["--model".into(), m.into()]);
    }
    let item_verbosity = sets(|p| p.quiet || p.verbose);
    if cli.quiet && !item_verbosity {
        args.push("--quiet".into());
    }
    if cli.verbose && !item_verbosity {
        args.push("--verbose".into());
    }
    args.extend(["--format".into(), "json".into()]);
    args.extend(item.args.iter().map(Into::into));
    args
}

fn batch_cmd(cli: &Cli, a: &BatchArgs) -> Result<u8> {
    if std::env::var_os(ENV_IN_BATCH).is_some() {
        return Err(Error::Input("batch cannot run inside a batch item".into()));
    }
    let text = match &a.input {
        Some(p) => input::read_text_file(p)?,
        None => input::read_limited(std::io::stdin().lock(), "standard input")?,
    };
    let exe =
        std::env::current_exe().map_err(|e| Error::Output(format!("cannot locate the proompt executable: {e}")))?;
    let mut first_failure = 0;
    let mut count = 0;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        count += 1;
        if count > MAX_BATCH_ITEMS {
            return Err(Error::Input(format!("a batch may contain at most {MAX_BATCH_ITEMS} items")));
        }
        let result = match batch_item(line) {
            Err(msg) => {
                let code = Error::Input(String::new()).exit_code();
                json!({"id": null, "line": n + 1, "exit_code": code, "report": null, "stderr": msg})
            }
            Ok((item, parsed)) => {
                let out = std::process::Command::new(&exe)
                    .args(batch_child_args(cli, &item, parsed.as_ref()))
                    .env(ENV_IN_BATCH, "1")
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|e| Error::Output(format!("cannot run {}: {e}", exe.display())))?;
                let code = out.status.code().map_or(1, |c| u8::try_from(c).unwrap_or(1));
                let report: Option<serde_json::Value> = serde_json::from_slice(&out.stdout).ok();
                json!({
                    "id": item.id,
                    "line": n + 1,
                    "exit_code": code,
                    "report": report,
                    "stderr": String::from_utf8_lossy(&out.stderr),
                })
            }
        };
        let code = result["exit_code"].as_u64().and_then(|c| u8::try_from(c).ok()).unwrap_or(1);
        if first_failure == 0 {
            first_failure = code;
        }
        let line = serde_json::to_string(&result).map_err(|e| Error::Output(format!("cannot serialize JSON: {e}")))?;
        print_stdout(&(line + "\n"))?;
    }
    if count == 0 {
        return Err(Error::Input("the batch contains no items".into()));
    }
    Ok(first_failure)
}

fn history_cmd(cli: &Cli, a: &HistoryArgs) -> Result<u8> {
    let cfg = load_config(cli, CliOverrides { history_dir: a.history.clone(), ..Default::default() })?;
    let dir = cfg.history_dir.ok_or_else(|| {
        Error::Config(format!("no history directory; use --history DIR, {}, or [history] dir", config::ENV_HISTORY_DIR))
    })?;
    let header = |status: &str| {
        let mut v = header("history", status);
        v["history_dir"] = json!(dir.display().to_string());
        v
    };
    match &a.action {
        HistoryAction::List { kind, last } => {
            let listing = history::list(&dir)?;
            let mut entries: Vec<_> = listing
                .entries
                .into_iter()
                .filter(|e| kind.is_none_or(|k| e.instruction_type.as_deref() == Some(k.as_str())))
                .collect();
            if let Some(n) = to_usize(*last) {
                entries.drain(..entries.len().saturating_sub(n));
            }
            let text = match cli.format {
                Format::Json => {
                    let mut v = header("ok");
                    v["entries"] = json!(entries);
                    v["skipped_lines"] = json!(listing.skipped_lines);
                    output::to_json(&v)?
                }
                _ => entries
                    .iter()
                    .map(|e| {
                        let validity = match e.valid {
                            Some(true) => "valid",
                            Some(false) => "invalid",
                            None => "-",
                        };
                        format!(
                            "{}  {:<8} {:<7} {:<5} {:<7}  {}\n",
                            e.id,
                            e.command,
                            e.instruction_type.as_deref().unwrap_or("-"),
                            e.status,
                            validity,
                            e.preview
                        )
                    })
                    .collect(),
            };
            if listing.skipped_lines > 0 && cli.format != Format::Json && !cli.quiet {
                eprintln!("proompt: warning: skipped {} unreadable index line(s)", listing.skipped_lines);
            }
            print_stdout(&text)?;
        }
        HistoryAction::Show { id } => {
            let (request, report) = history::show(&dir, id)?;
            let text = match cli.format {
                Format::Json => {
                    let mut v = header("ok");
                    v["id"] = json!(id);
                    v["request"] = request;
                    v["report"] = report;
                    output::to_json(&v)?
                }
                _ if report["command"] == "bench" => {
                    let s = &report["summary"];
                    format!(
                        "id: {id}\ntimestamp: {}\ncommand: bench\nsuite: {} ({} case(s))\nstatus: {}\nruns: {}, passed: {}, pass rate: {:.3}\ncase pass rate: {:.3}\nincomplete: {}\n",
                        request["timestamp"].as_str().unwrap_or("-"),
                        request["suite"]["name"].as_str().unwrap_or("-"),
                        request["suite"]["cases"].as_u64().unwrap_or(0),
                        report["status"].as_str().unwrap_or("-"),
                        s["runs"].as_u64().unwrap_or(0),
                        s["passed"].as_u64().unwrap_or(0),
                        s["pass_rate"].as_f64().unwrap_or(0.0),
                        s["case_pass_rate"].as_f64().unwrap_or(0.0),
                        report["incomplete"].as_bool().unwrap_or(false)
                    )
                }
                _ => {
                    let primary = report["artifacts"]
                        .as_array()
                        .and_then(|a| a.iter().find(|x| x["role"] == "primary"))
                        .and_then(|x| x["content"].as_str())
                        .unwrap_or("");
                    format!(
                        "id: {id}\ntimestamp: {}\ncommand: {}\ntype: {}\nstatus: {}\ninput:\n{}\n\nprompt:\n{}\n",
                        request["timestamp"].as_str().unwrap_or("-"),
                        request["command"].as_str().unwrap_or("-"),
                        request["instruction_type"].as_str().unwrap_or("-"),
                        report["status"].as_str().unwrap_or("-"),
                        request["input"].as_str().unwrap_or(""),
                        primary
                    )
                }
            };
            print_stdout(&text)?;
        }
    }
    Ok(0)
}

fn models(cli: &Cli, a: &ModelsArgs, diag: &Diag) -> Result<u8> {
    if a.list {
        let env = EnvOverrides::from_process();
        let ids = ModelProfile::available(env.models_dir.as_deref());
        match cli.format {
            Format::Json => {
                let value = json!({
                    "schema_version": proompt::JSON_SCHEMA_VERSION,
                    "proompt_version": proompt::VERSION,
                    "command": "models",
                    "status": "ok",
                    "profiles": ids,
                    "models_dir": env.models_dir.as_ref().map(|p| p.display().to_string()),
                });
                print_stdout(&output::to_json(&value)?)?;
            }
            Format::Text | Format::Markdown => {
                let mut text = format!("target profiles ({}):\n", ids.len());
                for id in ids {
                    text.push_str(&format!("  {id}\n"));
                }
                match &env.models_dir {
                    Some(dir) => text.push_str(&format!(
                        "models directory: {} (external profiles override built-in profiles with the same id)\n",
                        dir.display()
                    )),
                    None => text.push_str(
                        "models directory: none (built-in profiles only; set PROOMPT_MODELS_DIR to add more)\n",
                    ),
                }
                print_stdout(&text)?;
            }
        }
        return Ok(0);
    }
    let cfg = load_config(
        cli,
        CliOverrides {
            generator_model: cli.model.clone(),
            tier: cli.tier,
            params: cli.params.clone(),
            ..Default::default()
        },
    )?;
    for w in &cfg.warnings {
        diag.warn(w);
    }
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
            "tier": cfg.tier.as_str(),
            "tier_params": cfg.tier.spec().size_description,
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
    let mut text = format!(
        "{} ({}) [target profile]\n  prompt tier:              {} ({})\n  family/variant:           {}/{}\n  provider model:           {}\n  availability:             {}\n  native reasoning control: {}\n  context window:           {}\n  max output tokens:        {}\n  structured output:        {}\n  quantization:             {}\n  adapter:                  {}\n",
        t.id,
        t.display_name,
        cfg.tier,
        cfg.tier.spec().size_description,
        t.family,
        t.variant,
        t.provider_model,
        avail("target"),
        cap_str(&t.native_reasoning_control),
        cap_str(&t.context_window),
        cap_str(&t.max_output_tokens),
        cap_str(&t.structured_output),
        cap_str(&t.quantization),
        t.adapter.as_deref().unwrap_or("none"),
    );
    if let Some(notes) = &t.notes {
        text.push_str(&format!("  notes:                    {notes}\n"));
    }
    text.push_str("  guidance:\n");
    for line in &t.guidance {
        text.push_str(&format!("    - {line}\n"));
    }
    text.push_str(&format!(
        "generator model: {}\n  availability:             {}\n",
        cfg.provider.generator_model,
        avail("generator"),
    ));
    text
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
            let judge_key = if cfg.judge.api_key.is_some() { "set (redacted)" } else { "not set" };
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
                    "seed": cfg.provider.seed,
                    "allow_remote": cfg.provider.allow_remote,
                },
                "target": cfg.target,
                "optimization": cfg.controls,
                "limits": cfg.limits,
                "history": { "dir": cfg.history_dir.as_ref().map(|p| p.display().to_string()) },
                "judge": {
                    "base_url": cfg.judge.base_url.as_str(),
                    "model": cfg.judge.model,
                    "api_key": judge_key,
                    "timeout_secs": cfg.judge.timeout_secs,
                    "allow_remote": cfg.judge.allow_remote,
                },
            });
            let text = match cli.format {
                Format::Json => output::to_json(&value)?,
                _ => format!(
                    "config_file = {}\n\n[provider]\nbase_url = {}\ngenerator_model = {}\napi_key ({ENV_API_KEY}) = {key}\ntimeout_secs = {}\ntemperature = {}\nseed = {}\nallow_remote = {}\n\n[target]\nid = {}\nprovider_model = {}\n\n[optimization]\nreasoning = {}\nverbosity = {}\ndepth = {}\nobjective = {}\nstrategy = {}\n\n[limits]\nmax_prompt_chars = {}\nmax_input_tokens = {}\nmax_output_tokens = {}\ntotal_token_budget = {}\nmax_iterations = {}\n\n[history]\ndir = {}\n\n[judge]\nbase_url = {}\nmodel = {}\napi_key ({ENV_JUDGE_API_KEY}) = {judge_key}\ntimeout_secs = {}\nallow_remote = {}\n",
                    cfg.source.as_ref().map_or("(none, using defaults)".to_string(), |p| p.display().to_string()),
                    cfg.provider.base_url,
                    cfg.provider.generator_model,
                    cfg.provider.timeout_secs,
                    cfg.provider.temperature,
                    cfg.provider.seed.map_or("unset".into(), |v| v.to_string()),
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
                    cfg.history_dir.as_ref().map_or("unset (history disabled)".into(), |p| p.display().to_string()),
                    cfg.judge.base_url,
                    cfg.judge.model,
                    cfg.judge.timeout_secs,
                    cfg.judge.allow_remote,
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
        let r = a.run;
        assert_eq!(r.reasoning, Some(Reasoning::High));
        assert_eq!(r.verbosity, Some(Verbosity::Minimal));
        assert_eq!(r.depth, Some(Depth::Deep));
        assert_eq!(r.optimization, Some(Objective::Tokens));
        assert_eq!(r.strategy, Some(Strategy::Refine));
        assert_eq!(r.max_prompt_chars, Some(300));
        assert_eq!(r.max_iterations, Some(3));
    }

    #[test]
    fn defaults_when_flags_omitted() {
        let cli = parse(&["optimize"]).unwrap();
        assert_eq!(cli.format, Format::Text);
        let Command::Optimize(a) = cli.command else { panic!("wrong command") };
        assert_eq!(a.kind, InstructionType::Natural);
        assert_eq!(a.run.input_format, InputFormat::Text);
        assert!(a.run.reasoning.is_none() && a.run.max_iterations.is_none() && !a.run.judge);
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
            &["evaluate", "--min-quality", "1.5"],
            &["evaluate", "--min-confidence", "-0.1"],
            &["bundle", "--force"],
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
