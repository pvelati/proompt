//! Benchmark of Proompt's own optimizer: run a [`Suite`] and score the generated instructions.
//!
//! Nothing here executes an instruction against the target model. Each case asks the generator for
//! an instruction, then checks its text (validity and the case's assertions) and, when the judge is
//! enabled, its Jev quality. Comparing a report with a baseline report shows regressions after a
//! change to Proompt, its configuration, or the generator model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{Config, Controls};
use crate::error::{Error, Result};
use crate::hash::content_hash;
use crate::judge::Judge;
use crate::optimizer::{self, ArtifactRole, Estimate, OptimizeRequest, Outcome};
use crate::provider::HttpProvider;
use crate::search::{self, SearchOptions};
use crate::suite::{AssertionResult, Case, CaseMode, JudgeScore, Status, Suite};
use crate::validation::{char_count, InstructionType};

/// Below this many cases, a pass-rate estimate is too noisy to gate on confidently.
pub const MIN_STABLE_CASES: usize = 30;

#[derive(Debug, Clone, Copy)]
pub struct BenchOptions {
    pub repeats: u32,
    pub search: SearchOptions,
    /// Stop starting new runs once this many budget tokens have been used.
    pub max_total_tokens: Option<u64>,
}

/// One run of one case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseRun {
    pub case: String,
    #[serde(rename = "type")]
    pub kind: InstructionType,
    pub mode: CaseMode,
    pub repeat: u32,
    pub valid: bool,
    pub passed: bool,
    pub quality: Option<f64>,
    pub chars: Option<usize>,
    pub prompt_hash: Option<String>,
    pub requests: u32,
    pub budget_used: u64,
    #[serde(default, skip_deserializing)]
    pub assertions: Vec<AssertionResult>,
    pub error: Option<String>,
    #[serde(default)]
    pub reported_models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuiteInfo {
    pub name: String,
    pub hash: String,
    pub cases: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub cases: usize,
    pub runs: usize,
    pub passed: usize,
    /// Run-level pass rate: every repeat counts separately.
    pub pass_rate: f64,
    /// Cases where at least half of the repeats passed; a case fails only when most repeats fail.
    pub case_passes: usize,
    /// Case-level pass rate used by the gates.
    pub case_pass_rate: f64,
    /// Lower bound of the 95% Wilson interval for `case_pass_rate`.
    pub pass_rate_ci_low: Option<f64>,
    /// Upper bound of the 95% Wilson interval for `case_pass_rate`.
    pub pass_rate_ci_high: Option<f64>,
    pub valid_rate: f64,
    pub mean_quality: Option<f64>,
    pub mean_chars: Option<f64>,
    pub requests: u64,
    pub budget_used: u64,
}

/// Difference between this report and a baseline report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    /// Cases present in both runs; the rates and deltas below cover only these.
    pub compared_cases: usize,
    pub baseline_pass_rate: f64,
    pub pass_rate_delta: f64,
    pub quality_delta: Option<f64>,
    /// Baseline cases that did not run this time (budget stop, `--max-cases`, or a changed suite).
    pub missing_cases: Vec<String>,
    /// Cases whose pass rate fell compared with the baseline.
    pub regressed_cases: Vec<String>,
    /// Cases whose pass rate rose.
    pub improved_cases: Vec<String>,
    /// The suite text changed, so the numbers are not strictly comparable.
    pub suite_changed: bool,
    /// The generator model (configured or reported by the endpoint) changed.
    pub model_drift: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BenchStatus {
    Passed,
    Failed,
    #[serde(rename = "dry-run")]
    DryRun,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub schema_version: &'static str,
    pub proompt_version: &'static str,
    pub command: &'static str,
    pub status: BenchStatus,
    pub suite: SuiteInfo,
    pub generator_model: String,
    pub target_model: String,
    pub reported_models: Vec<String>,
    pub controls: Controls,
    pub judge: bool,
    pub summary: Summary,
    pub runs: Vec<CaseRun>,
    pub baseline: Option<Comparison>,
    /// Quality gates that failed.
    pub gate_failures: Vec<String>,
    /// True when `--max-total-tokens` stopped the benchmark before every run was made.
    pub incomplete: bool,
    pub estimate: Option<Estimate>,
    pub warnings: Vec<String>,
    /// History entry directory, when history is enabled.
    pub history_entry: Option<String>,
}

/// The fields of a stored report that a comparison needs.
#[derive(Debug, Clone, Deserialize)]
pub struct Baseline {
    pub suite: SuiteInfo,
    pub generator_model: String,
    #[serde(default)]
    pub reported_models: Vec<String>,
    pub runs: Vec<CaseRun>,
}

impl Baseline {
    pub fn parse(text: &str) -> Result<Self> {
        serde_json::from_str(text).map_err(|e| Error::Input(format!("baseline is not a bench JSON report: {e}")))
    }
}

fn request_for(case: &Case) -> OptimizeRequest {
    OptimizeRequest::new(case.mode.into(), case.kind, case.input.clone(), case.context.clone())
}

fn record(case: &Case, repeat: u32, outcome: &Outcome, judge: JudgeScore) -> CaseRun {
    let quality = match judge {
        JudgeScore::Quality(q) => Some(q),
        _ => None,
    };
    let prompt = outcome.artifacts.iter().find(|a| a.role == ArtifactRole::Primary).map(|a| a.content.as_str());
    let valid = outcome.error.is_none() && prompt.is_some();
    let assertions: Vec<AssertionResult> = match prompt.filter(|_| valid) {
        Some(p) => case.assertions.iter().map(|a| a.check(p, judge)).collect(),
        None => Vec::new(),
    };
    let mut reported_models: Vec<String> = Vec::new();
    for m in outcome.requests.iter().filter_map(|r| r.reported_model.as_ref()) {
        if !reported_models.contains(m) {
            reported_models.push(m.clone());
        }
    }
    CaseRun {
        case: case.id.clone(),
        kind: case.kind,
        mode: case.mode,
        repeat,
        valid,
        passed: valid && assertions.iter().all(|a| a.status != Status::Failed),
        quality,
        chars: prompt.map(char_count),
        prompt_hash: prompt.map(content_hash),
        requests: outcome.usage.requests,
        budget_used: outcome.usage.budget_used,
        assertions,
        error: outcome.error.as_ref().map(ToString::to_string),
        reported_models,
    }
}

/// The runs of a benchmark and whether it covered the whole suite.
#[derive(Debug, Clone, Default)]
pub struct Execution {
    pub runs: Vec<CaseRun>,
    pub warnings: Vec<String>,
    /// True when `--max-total-tokens` stopped the benchmark before every run was made.
    pub incomplete: bool,
}

/// Run every case `repeats` times. `progress` sees each run as it finishes.
///
/// Repeats after the first use their own cache scope, so a response cache cannot turn N repeats
/// into one replayed sample.
pub fn run(
    provider: &HttpProvider,
    cfg: &Config,
    judge: Option<&Judge>,
    suite: &Suite,
    opts: BenchOptions,
    mut progress: impl FnMut(&CaseRun),
) -> Execution {
    let mut exec = Execution::default();
    let mut used: u64 = 0;
    let scoped: Vec<(HttpProvider, Option<Judge>)> = (1..=opts.repeats)
        .map(|r| {
            let scope = if r == 1 { String::new() } else { format!("bench-repeat-{r}") };
            (provider.clone().with_cache_scope(scope.clone()), judge.map(|j| j.clone().with_cache_scope(scope)))
        })
        .collect();
    'outer: for case in &suite.cases {
        let req = request_for(case);
        for (repeat, (provider, judge)) in (1..).zip(&scoped) {
            if let Some(max) = opts.max_total_tokens.filter(|m| used >= *m) {
                exec.warnings
                    .push(format!("stopped after {} run(s): --max-total-tokens {max} reached", exec.runs.len()));
                exec.incomplete = true;
                break 'outer;
            }
            let (outcome, score) = match judge {
                Some(j) => {
                    let r = search::run(provider, cfg, &req, j, opts.search);
                    let score = r.judgement.map_or(JudgeScore::Unavailable, |j| JudgeScore::Quality(j.quality));
                    (r.outcome, score)
                }
                None => (optimizer::run(provider, cfg, &req), JudgeScore::Disabled),
            };
            for w in &outcome.warnings {
                let w = format!("{}: {w}", case.id);
                if !exec.warnings.contains(&w) {
                    exec.warnings.push(w);
                }
            }
            let run = record(case, repeat, &outcome, score);
            used = used.saturating_add(run.budget_used);
            progress(&run);
            exec.runs.push(run);
        }
    }
    exec
}

/// Worst-case cost of running the suite, without sending anything.
pub fn estimate(cfg: &Config, suite: &Suite, opts: BenchOptions, judge: bool) -> Estimate {
    let per_run = if judge { opts.search.candidates + opts.search.rounds } else { 1 };
    let mut total: Option<Estimate> = None;
    for case in &suite.cases {
        let e = optimizer::estimate(cfg, &request_for(case));
        let budget = cfg.limits.total_token_budget;
        let e = e.repeated(
            per_run.saturating_mul(opts.repeats),
            0,
            budget.map(|b| b.saturating_mul(u64::from(opts.repeats))),
        );
        total = Some(match total {
            None => e,
            Some(t) => Estimate {
                optimization_runs: t.optimization_runs.saturating_add(e.optimization_runs),
                max_requests: t.max_requests.saturating_add(e.max_requests),
                first_request_input_tokens: t.first_request_input_tokens.max(e.first_request_input_tokens),
                worst_case_tokens: t.worst_case_tokens.saturating_add(e.worst_case_tokens),
                ..t
            },
        });
    }
    let mut total = total.unwrap_or(Estimate {
        optimization_runs: 0,
        max_requests: 0,
        first_request_input_tokens: 0,
        max_output_tokens_per_request: 0,
        worst_case_tokens: 0,
        judge_requests: 0,
        note: optimizer::ESTIMATE_NOTE,
    });
    if let Some(max) = opts.max_total_tokens {
        total.worst_case_tokens = total.worst_case_tokens.min(max);
    }
    total.judge_requests = if judge { total.optimization_runs } else { 0 };
    total
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0.0, 0u32), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

fn rate(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 / whole as f64
    }
}

/// Per-case `(passed repeats, total repeats)`.
fn case_tallies(runs: &[CaseRun]) -> BTreeMap<&str, (usize, usize)> {
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for r in runs {
        let e = counts.entry(r.case.as_str()).or_default();
        e.0 += usize::from(r.passed);
        e.1 += 1;
    }
    counts
}

/// A case fails only when most of its repeats fail; a tie passes.
fn case_passed(passed: usize, total: usize) -> bool {
    total > 0 && passed.saturating_mul(2) >= total
}

/// Two-sided 95% Wilson score interval for a binomial proportion.
fn wilson(passed: usize, total: usize) -> Option<(f64, f64)> {
    if total == 0 {
        return None;
    }
    let n = total as f64;
    let p = passed as f64 / n;
    let z = 1.96;
    let z2 = z * z;
    let denominator = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / denominator;
    let margin = z * ((p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt()) / denominator;
    Some(((center - margin).max(0.0), (center + margin).min(1.0)))
}

pub fn summarize(runs: &[CaseRun]) -> Summary {
    let tallies = case_tallies(runs);
    let case_passes = tallies.values().filter(|(p, n)| case_passed(*p, *n)).count();
    let interval = wilson(case_passes, tallies.len());
    let passed = runs.iter().filter(|r| r.passed).count();
    Summary {
        cases: tallies.len(),
        runs: runs.len(),
        passed,
        pass_rate: rate(passed, runs.len()),
        case_passes,
        case_pass_rate: rate(case_passes, tallies.len()),
        pass_rate_ci_low: interval.map(|(low, _)| low),
        pass_rate_ci_high: interval.map(|(_, high)| high),
        valid_rate: rate(runs.iter().filter(|r| r.valid).count(), runs.len()),
        mean_quality: mean(runs.iter().filter_map(|r| r.quality)),
        mean_chars: mean(runs.iter().filter_map(|r| r.chars).map(|c| c as f64)),
        requests: runs.iter().map(|r| u64::from(r.requests)).sum(),
        budget_used: runs.iter().map(|r| r.budget_used).fold(0, u64::saturating_add),
    }
}

fn case_rates(runs: &[CaseRun]) -> BTreeMap<&str, f64> {
    case_tallies(runs).into_iter().map(|(k, (p, n))| (k, if case_passed(p, n) { 1.0 } else { 0.0 })).collect()
}

/// Distinct reported models across runs, in first-seen order.
pub fn reported_models(runs: &[CaseRun]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in runs.iter().flat_map(|r| &r.reported_models) {
        if !out.contains(m) {
            out.push(m.clone());
        }
    }
    out
}

pub fn compare(report: &BenchReport, base: &Baseline) -> Comparison {
    let now = case_rates(&report.runs);
    let before = case_rates(&base.runs);
    let mut regressed = Vec::new();
    let mut improved = Vec::new();
    for (case, rate) in &now {
        match before.get(case) {
            Some(b) if rate < b => regressed.push((*case).to_string()),
            Some(b) if rate > b => improved.push((*case).to_string()),
            _ => {}
        }
    }
    let mut drift = Vec::new();
    if report.generator_model != base.generator_model {
        drift.push(format!("generator model {:?} -> {:?}", base.generator_model, report.generator_model));
    }
    if !base.reported_models.is_empty()
        && !report.reported_models.is_empty()
        && report.reported_models != base.reported_models
    {
        drift.push(format!("reported models {:?} -> {:?}", base.reported_models, report.reported_models));
    }
    let shared = |runs: &[CaseRun], other: &BTreeMap<&str, f64>| {
        summarize(&runs.iter().filter(|r| other.contains_key(r.case.as_str())).cloned().collect::<Vec<_>>())
    };
    let (now_shared, base_shared) = (shared(&report.runs, &before), shared(&base.runs, &now));
    Comparison {
        compared_cases: now_shared.cases,
        baseline_pass_rate: base_shared.case_pass_rate,
        pass_rate_delta: now_shared.case_pass_rate - base_shared.case_pass_rate,
        quality_delta: match (now_shared.mean_quality, base_shared.mean_quality) {
            (Some(a), Some(b)) => Some(a - b),
            _ => None,
        },
        missing_cases: before.keys().filter(|c| !now.contains_key(*c)).map(|c| (*c).to_string()).collect(),
        regressed_cases: regressed,
        improved_cases: improved,
        suite_changed: report.suite.hash != base.suite.hash,
        model_drift: (!drift.is_empty()).then(|| drift.join("; ")),
    }
}

/// Quality gates; each failure is described in the result.
#[derive(Debug, Clone, Copy, Default)]
pub struct Gates {
    /// Minimum pass rate (0-1).
    pub fail_under: Option<f64>,
    /// Maximum allowed drop of the pass rate against the baseline (0-1).
    pub max_drop: Option<f64>,
}

pub fn check_gates(report: &BenchReport, gates: Gates) -> Vec<String> {
    let mut failures = Vec::new();
    if report.incomplete && (gates.fail_under.is_some() || gates.max_drop.is_some()) {
        failures.push("the benchmark stopped early (--max-total-tokens); gates need a complete run".into());
    }
    if let Some(min) = gates.fail_under {
        if report.summary.case_pass_rate < min {
            failures
                .push(format!("case pass rate {:.3} is below --fail-under {min:.3}", report.summary.case_pass_rate));
        }
    }
    if let (Some(_), Some(c)) = (gates.max_drop, &report.baseline) {
        if c.compared_cases == 0 {
            failures.push("--max-drop: no case in common with the baseline; refresh the baseline".into());
        } else if !c.missing_cases.is_empty() {
            failures.push(format!(
                "--max-drop: {} baseline case(s) did not run; refresh the baseline or run the full suite",
                c.missing_cases.len()
            ));
        }
    }
    if let (Some(max), Some(c)) = (gates.max_drop, &report.baseline) {
        // A small epsilon keeps an exact-threshold drop from failing on float rounding.
        if -c.pass_rate_delta > max + 1e-9 {
            failures.push(format!(
                "pass rate dropped by {:.3} against the baseline (--max-drop {max:.3})",
                -c.pass_rate_delta
            ));
        }
    }
    failures
}

impl BenchReport {
    /// A report for an executed benchmark (`estimate` is `None`) or a dry run (`estimate` is set).
    /// Call [`finalize`] afterwards to compare and gate it.
    pub fn new(cfg: &Config, suite: &Suite, judge: bool, exec: Execution, estimate: Option<Estimate>) -> Self {
        Self {
            schema_version: crate::JSON_SCHEMA_VERSION,
            proompt_version: crate::VERSION,
            command: "bench",
            status: if estimate.is_some() { BenchStatus::DryRun } else { BenchStatus::Passed },
            suite: SuiteInfo { name: suite.name.clone(), hash: suite.hash.clone(), cases: suite.cases.len() },
            generator_model: cfg.provider.generator_model.clone(),
            target_model: cfg.target.id.clone(),
            reported_models: reported_models(&exec.runs),
            controls: cfg.controls,
            judge,
            summary: summarize(&exec.runs),
            runs: exec.runs,
            baseline: None,
            gate_failures: Vec::new(),
            incomplete: exec.incomplete,
            estimate,
            warnings: exec.warnings,
            history_entry: None,
        }
    }
}

/// Compare with the baseline, add its warnings, and apply the gates. A dry run is left untouched.
pub fn finalize(report: &mut BenchReport, baseline: Option<&Baseline>, gates: Gates) {
    if report.status == BenchStatus::DryRun {
        return;
    }
    let few_cases = report.suite.cases < MIN_STABLE_CASES;
    if few_cases {
        let warning = format!(
            "suite has {} case(s); pass-rate estimates are noisy below {MIN_STABLE_CASES} cases",
            report.suite.cases
        );
        if !report.warnings.contains(&warning) {
            report.warnings.push(warning);
        }
    }
    report.baseline = baseline.map(|b| compare(report, b));
    if let Some(c) = &report.baseline {
        if let Some(d) = &c.model_drift {
            report.warnings.push(format!("model drift since the baseline: {d}"));
        }
        if c.suite_changed {
            report.warnings.push("the suite changed since the baseline; results may not be comparable".into());
        }
        if !c.missing_cases.is_empty() {
            report.warnings.push(format!(
                "{} baseline case(s) did not run and are excluded from the comparison: {}",
                c.missing_cases.len(),
                c.missing_cases.join(", ")
            ));
        }
    }
    report.gate_failures = check_gates(report, gates);
    report.status = if report.gate_failures.is_empty() { BenchStatus::Passed } else { BenchStatus::Failed };
}

/// Why a run failed, in one line.
pub fn failure_message(r: &CaseRun) -> Option<String> {
    if r.passed {
        return None;
    }
    if let Some(e) = &r.error {
        return Some(format!("no valid instruction: {e}"));
    }
    let failed: Vec<String> = r
        .assertions
        .iter()
        .filter(|a| a.status == Status::Failed)
        .map(|a| match &a.detail {
            Some(d) => format!("{} ({d})", a.assertion),
            None => a.assertion.clone(),
        })
        .collect();
    Some(if failed.is_empty() { "invalid instruction".into() } else { format!("failed: {}", failed.join("; ")) })
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c == '\t' || c == '\n' || c == '\r' || !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out
}

/// JUnit XML, one test case per run, for CI test reporters.
pub fn junit(report: &BenchReport) -> String {
    let failures = report.runs.iter().filter(|r| !r.passed).count();
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    s.push_str(&format!(
        "<testsuites name=\"proompt bench\" tests=\"{}\" failures=\"{failures}\">\n  <testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\">\n",
        report.runs.len(),
        xml_escape(&report.suite.name),
        report.runs.len()
    ));
    for r in &report.runs {
        let name = xml_escape(&format!("{}#{}", r.case, r.repeat));
        let classname = format!("proompt.bench.{}", r.kind.as_str());
        match failure_message(r) {
            None => s.push_str(&format!("    <testcase classname=\"{classname}\" name=\"{name}\"/>\n")),
            Some(m) => s.push_str(&format!(
                "    <testcase classname=\"{classname}\" name=\"{name}\">\n      <failure message=\"{}\"/>\n    </testcase>\n",
                xml_escape(&m)
            )),
        }
    }
    s.push_str("  </testsuite>\n</testsuites>\n");
    s
}

fn pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

fn opt_f(v: Option<f64>, digits: usize) -> String {
    v.map_or_else(|| "n/a".into(), |v| format!("{v:.digits$}"))
}

fn summary_lines(r: &BenchReport) -> Vec<String> {
    let s = &r.summary;
    let mut lines = vec![
        format!("suite: {} ({} case(s), {})", r.suite.name, r.suite.cases, r.suite.hash),
        format!("generator: {} | target: {}", r.generator_model, r.target_model),
    ];
    if r.status == BenchStatus::DryRun {
        lines.push("status: dry run".into());
        return lines;
    }
    let interval = match (s.pass_rate_ci_low, s.pass_rate_ci_high) {
        (Some(low), Some(high)) => format!("95% CI {} to {}", pct(low), pct(high)),
        _ => "95% CI n/a".into(),
    };
    lines.extend([
        format!("cases {}/{} passed ({}) | {interval}", s.case_passes, s.cases, pct(s.case_pass_rate)),
        format!(
            "passed {}/{} run(s) ({}) | valid {} | mean quality {} | mean chars {}",
            s.passed,
            s.runs,
            pct(s.pass_rate),
            pct(s.valid_rate),
            opt_f(s.mean_quality, 2),
            opt_f(s.mean_chars, 0)
        ),
        format!("requests {} | budget tokens {}", s.requests, s.budget_used),
    ]);
    if let Some(c) = &r.baseline {
        lines.push(format!(
            "baseline: pass rate {} ({:+.1} pts) | quality delta {}",
            pct(c.baseline_pass_rate),
            c.pass_rate_delta * 100.0,
            c.quality_delta.map_or_else(|| "n/a".into(), |d| format!("{d:+.3}"))
        ));
        if !c.regressed_cases.is_empty() {
            lines.push(format!("regressed: {}", c.regressed_cases.join(", ")));
        }
        if !c.improved_cases.is_empty() {
            lines.push(format!("improved: {}", c.improved_cases.join(", ")));
        }
        if !c.missing_cases.is_empty() {
            lines.push(format!("not run (excluded from the comparison): {}", c.missing_cases.join(", ")));
        }
        if c.suite_changed {
            lines.push("note: the suite changed since the baseline".into());
        }
        if let Some(d) = &c.model_drift {
            lines.push(format!("model drift: {d}"));
        }
    }
    if r.incomplete {
        lines.push("note: stopped early; not every run was made".into());
    }
    for g in &r.gate_failures {
        lines.push(format!("gate failed: {g}"));
    }
    lines.push(format!("status: {}", if r.status == BenchStatus::Passed { "passed" } else { "failed" }));
    lines
}

pub fn run_line(r: &CaseRun) -> String {
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let mut line = format!("{verdict} {}#{} [{}]", r.case, r.repeat, r.kind.as_str());
    if let Some(q) = r.quality {
        line.push_str(&format!(" quality {q:.2}"));
    }
    if let Some(c) = r.chars {
        line.push_str(&format!(" {c} chars"));
    }
    if let Some(m) = failure_message(r) {
        line.push_str(&format!(" - {m}"));
    }
    line
}

pub fn render_text(r: &BenchReport) -> String {
    let mut out = String::new();
    if let Some(e) = &r.estimate {
        for l in crate::output::estimate_lines(e) {
            out.push_str(&l);
            out.push('\n');
        }
    }
    for run in &r.runs {
        out.push_str(&run_line(run));
        out.push('\n');
    }
    for l in summary_lines(r) {
        out.push_str(&l);
        out.push('\n');
    }
    out
}

pub fn render_markdown(r: &BenchReport) -> String {
    let mut out = String::from("# Proompt benchmark\n\n");
    for l in summary_lines(r) {
        out.push_str(&format!("- {l}\n"));
    }
    if let Some(e) = &r.estimate {
        out.push_str("\n## Estimate\n\n");
        for l in crate::output::estimate_lines(e) {
            out.push_str(&format!("- {l}\n"));
        }
    }
    if !r.runs.is_empty() {
        out.push_str("\n## Runs\n\n| Case | Type | Result | Quality | Chars | Notes |\n|---|---|---|---|---|---|\n");
        for run in &r.runs {
            out.push_str(&format!(
                "| {}#{} | {} | {} | {} | {} | {} |\n",
                run.case,
                run.repeat,
                run.kind.as_str(),
                if run.passed { "pass" } else { "fail" },
                opt_f(run.quality, 2),
                run.chars.map_or_else(|| "n/a".into(), |c| c.to_string()),
                failure_message(run).unwrap_or_default().replace('|', "\\|")
            ));
        }
    }
    if !r.warnings.is_empty() {
        out.push_str("\n## Warnings\n\n");
        for w in &r.warnings {
            out.push_str(&format!("- {w}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::Assertion;

    fn run_of(case: &str, repeat: u32, passed: bool, quality: Option<f64>) -> CaseRun {
        CaseRun {
            case: case.into(),
            kind: InstructionType::Goal,
            mode: CaseMode::Generate,
            repeat,
            valid: passed,
            passed,
            quality,
            chars: passed.then_some(100),
            prompt_hash: None,
            requests: 1,
            budget_used: 50,
            assertions: if passed {
                Vec::new()
            } else {
                vec![Assertion::Contains { value: "TOML".into() }.check("x", JudgeScore::Disabled)]
            },
            error: None,
            reported_models: vec!["m1".into()],
        }
    }

    fn report(runs: Vec<CaseRun>) -> BenchReport {
        BenchReport {
            schema_version: crate::JSON_SCHEMA_VERSION,
            proompt_version: "test",
            command: "bench",
            status: BenchStatus::Passed,
            suite: SuiteInfo { name: "s<&>".into(), hash: "h1".into(), cases: 2 },
            generator_model: "gen".into(),
            target_model: "target".into(),
            reported_models: reported_models(&runs),
            controls: Controls::default(),
            judge: true,
            summary: summarize(&runs),
            runs,
            baseline: None,
            gate_failures: Vec::new(),
            incomplete: false,
            estimate: None,
            warnings: vec!["w".into()],
            history_entry: None,
        }
    }

    #[test]
    fn summary_rates_and_means() {
        let s =
            summarize(&[run_of("a", 1, true, Some(0.8)), run_of("a", 2, false, None), run_of("b", 1, true, Some(0.6))]);
        assert_eq!((s.cases, s.runs, s.passed, s.requests, s.budget_used), (2, 3, 2, 3, 150));
        assert!((s.pass_rate - 2.0 / 3.0).abs() < 1e-9);
        // One pass and one fail is a tie, so the case does not fail.
        assert_eq!((s.case_passes, s.case_pass_rate), (2, 1.0));
        assert!((s.mean_quality.unwrap() - 0.7).abs() < 1e-9);
        assert_eq!(s.mean_chars, Some(100.0));
        let empty = summarize(&[]);
        assert_eq!((empty.pass_rate, empty.case_pass_rate, empty.mean_quality), (0.0, 0.0, None));
        assert_eq!((empty.pass_rate_ci_low, empty.pass_rate_ci_high), (None, None));
    }

    #[test]
    fn case_majority_and_wilson_interval() {
        // 2 of 3 passes is a majority; 1 of 3 is not. Ties pass.
        assert!(case_passed(2, 3) && !case_passed(1, 3) && case_passed(1, 2) && !case_passed(0, 0));
        let s = summarize(&[
            run_of("a", 1, true, None),
            run_of("a", 2, false, None),
            run_of("a", 3, false, None),
            run_of("b", 1, true, None),
            run_of("b", 2, true, None),
        ]);
        assert_eq!((s.cases, s.passed, s.case_passes), (2, 3, 1));
        assert!((s.case_pass_rate - 0.5).abs() < 1e-9);
        // The 95% Wilson interval for 1 of 2 covers 0.5 and stays inside [0, 1].
        let (low, high) = wilson(1, 2).unwrap();
        assert!(low > 0.0 && low < 0.5 && high > 0.5 && high < 1.0, "{low}..{high}");
        let (five, _) = wilson(5, 10).unwrap();
        assert!((five - 0.2366).abs() < 0.001, "{five}");
        assert_eq!(wilson(0, 0), None);
        assert_eq!((s.pass_rate_ci_low, s.pass_rate_ci_high), (Some(low), Some(high)));
    }

    #[test]
    fn small_suites_get_one_warning() {
        let mut r = report(vec![run_of("a", 1, true, None)]);
        finalize(&mut r, None, Gates::default());
        let warning = "suite has 2 case(s); pass-rate estimates are noisy below 30 cases";
        assert_eq!(r.warnings.iter().filter(|w| *w == warning).count(), 1, "{:?}", r.warnings);
        finalize(&mut r, None, Gates::default());
        assert_eq!(r.warnings.iter().filter(|w| *w == warning).count(), 1, "{:?}", r.warnings);
    }

    #[test]
    fn comparison_uses_case_majority() {
        let base = report(vec![run_of("a", 1, true, None), run_of("a", 2, true, None), run_of("a", 3, false, None)]);
        let base = Baseline::parse(&serde_json::to_string(&base).unwrap()).unwrap();
        let now = report(vec![run_of("a", 1, true, None), run_of("a", 2, false, None), run_of("a", 3, false, None)]);
        let c = compare(&now, &base);
        assert_eq!(c.regressed_cases, ["a"]);
        assert_eq!(c.pass_rate_delta, -1.0);
        let tie = report(vec![run_of("a", 1, true, None), run_of("a", 2, false, None)]);
        let base = Baseline::parse(&serde_json::to_string(&tie).unwrap()).unwrap();
        assert!(compare(&tie, &base).regressed_cases.is_empty(), "a tie still passes");
    }

    #[test]
    fn comparison_finds_regressions_and_drift() {
        let base_report = report(vec![run_of("a", 1, true, Some(0.9)), run_of("b", 1, false, Some(0.5))]);
        let json = serde_json::to_string(&base_report).unwrap();
        let mut base = Baseline::parse(&json).unwrap();
        let mut now = report(vec![run_of("a", 1, false, Some(0.4)), run_of("b", 1, true, Some(0.6))]);
        let c = compare(&now, &base);
        assert_eq!(c.regressed_cases, ["a"]);
        assert_eq!(c.improved_cases, ["b"]);
        assert_eq!(c.pass_rate_delta, 0.0);
        assert!((c.quality_delta.unwrap() + 0.2).abs() < 1e-9);
        assert!(!c.suite_changed && c.model_drift.is_none());

        base.generator_model = "old".into();
        base.reported_models = vec!["m0".into()];
        base.suite.hash = "h0".into();
        base.runs.iter_mut().for_each(|r| r.quality = None);
        let c = compare(&now, &base);
        assert!(c.suite_changed && c.quality_delta.is_none());
        let drift = c.model_drift.unwrap();
        assert!(drift.contains("\"old\" -> \"gen\"") && drift.contains("reported models"), "{drift}");

        base.runs.iter_mut().for_each(|r| r.passed = true);
        now.baseline = Some(compare(&now, &base));
        let gates = Gates { fail_under: Some(0.9), max_drop: Some(0.1) };
        let f = check_gates(&now, gates);
        assert_eq!(f.len(), 2, "{f:?}");
        base.runs[1].passed = false;
        now.baseline = Some(compare(&now, &base));
        assert!(check_gates(&now, Gates { fail_under: Some(0.5), max_drop: Some(0.1) }).is_empty());
        assert!(Baseline::parse("{}").unwrap_err().to_string().contains("baseline"));
    }

    #[test]
    fn comparison_covers_only_shared_cases_and_lists_missing_ones() {
        let base =
            report(vec![run_of("a", 1, true, Some(0.9)), run_of("b", 1, false, None), run_of("c", 1, false, None)]);
        let base = Baseline::parse(&serde_json::to_string(&base).unwrap()).unwrap();
        let now = report(vec![run_of("a", 1, true, Some(0.7))]);
        let c = compare(&now, &base);
        assert_eq!((c.compared_cases, c.baseline_pass_rate, c.pass_rate_delta), (1, 1.0, 0.0));
        assert_eq!(c.missing_cases, ["b", "c"]);
        assert!((c.quality_delta.unwrap() + 0.2).abs() < 1e-9);

        let mut r = now.clone();
        finalize(&mut r, Some(&base), Gates::default());
        assert_eq!(r.status, BenchStatus::Passed);
        assert!(r.warnings.iter().any(|w| w.contains("2 baseline case(s) did not run") && w.contains("b, c")));
        finalize(&mut r, Some(&base), Gates { fail_under: None, max_drop: Some(0.1) });
        assert_eq!(r.status, BenchStatus::Failed, "a partial comparison cannot prove --max-drop");
        assert!(r.gate_failures[0].contains("2 baseline case(s) did not run"), "{:?}", r.gate_failures);
        let mut disjoint = report(vec![run_of("x", 1, true, None)]);
        finalize(&mut disjoint, Some(&base), Gates { fail_under: None, max_drop: Some(0.1) });
        assert!(disjoint.gate_failures[0].contains("no case in common"), "{:?}", disjoint.gate_failures);

        let mut r = now.clone();
        r.incomplete = true;
        finalize(&mut r, None, Gates::default());
        assert_eq!(r.status, BenchStatus::Passed, "no gates, nothing to fail");
        finalize(&mut r, None, Gates { fail_under: Some(0.0), max_drop: None });
        assert_eq!(r.status, BenchStatus::Failed);
        assert!(r.gate_failures[0].contains("stopped early"), "{:?}", r.gate_failures);

        let mut dry = now;
        dry.status = BenchStatus::DryRun;
        finalize(&mut dry, Some(&base), Gates { fail_under: Some(1.0), max_drop: None });
        assert!(dry.baseline.is_none() && dry.gate_failures.is_empty() && dry.status == BenchStatus::DryRun);
    }

    #[test]
    fn junit_and_renderers_escape_and_list_failures() {
        let mut errored = run_of("c", 1, false, None);
        errored.error = Some("provider error <500>".into());
        let mut invalid = run_of("d", 1, false, None);
        invalid.assertions.clear();
        let mut r = report(vec![run_of("a", 1, true, Some(0.8)), run_of("b", 1, false, None), errored, invalid]);
        let x = junit(&r);
        assert!(x.contains("tests=\"4\" failures=\"3\""), "{x}");
        assert!(x.contains("name=\"s&lt;&amp;&gt;\""));
        assert!(x.contains("<testcase classname=\"proompt.bench.goal\" name=\"a#1\"/>"));
        assert!(x.contains("failed: contains &quot;TOML&quot;"), "{x}");
        assert!(x.contains("no valid instruction: provider error &lt;500&gt;"));
        assert!(x.contains("message=\"invalid instruction\""));
        assert_eq!(xml_escape("a'\u{1}b\n"), "a&apos;b\n");

        r.baseline = Some(Comparison {
            compared_cases: 2,
            missing_cases: vec!["z".into()],
            baseline_pass_rate: 0.5,
            pass_rate_delta: -0.25,
            quality_delta: Some(0.1),
            regressed_cases: vec!["b".into()],
            improved_cases: vec!["a".into()],
            suite_changed: true,
            model_drift: Some("generator model".into()),
        });
        r.gate_failures = vec!["pass rate low".into()];
        r.incomplete = true;
        r.status = BenchStatus::Failed;
        let t = render_text(&r);
        for want in [
            "PASS a#1 [goal] quality 0.80 100 chars",
            "FAIL b#1 [goal] - failed: contains \"TOML\"",
            "passed 1/4 run(s) (25.0%)",
            "baseline: pass rate 50.0% (-25.0 pts) | quality delta +0.100",
            "regressed: b",
            "improved: a",
            "not run (excluded from the comparison): z",
            "stopped early",
            "suite changed",
            "model drift: generator model",
            "gate failed: pass rate low",
            "status: failed",
        ] {
            assert!(t.contains(want), "{want}\n{t}");
        }
        let md = render_markdown(&r);
        assert!(md.contains("| a#1 | goal | pass | 0.80 | 100 |  |"), "{md}");
        assert!(md.contains("## Warnings"));

        r.runs.clear();
        r.status = BenchStatus::DryRun;
        r.baseline = None;
        r.estimate = Some(Estimate {
            optimization_runs: 1,
            max_requests: 2,
            first_request_input_tokens: 3,
            max_output_tokens_per_request: 4,
            worst_case_tokens: 5,
            judge_requests: 0,
            note: "n",
        });
        assert!(render_text(&r).contains("status: dry run"));
        assert!(render_markdown(&r).contains("## Estimate"));
    }
}
