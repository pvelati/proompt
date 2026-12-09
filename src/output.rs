//! Output formatting and safe artifact writing.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::config::Controls;
use crate::error::{Error, Result};
use crate::judge::{self, Judgement};
use crate::optimizer::{Artifact, ArtifactRole, Estimate, ReasoningReport, RequestRecord, StopReason, UsageSummary};
use crate::search::Attempt;
use crate::tokens::{CountKind, TokenCount};
use crate::validation::{InstructionType, ValidationReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Markdown,
    Json,
}

impl std::str::FromStr for Format {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        match s {
            "text" => Ok(Self::Text),
            "markdown" | "md" => Ok(Self::Markdown),
            "json" => Ok(Self::Json),
            _ => Err(format!("invalid value '{s}'; expected one of: text, markdown, json")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorInfo {
    pub code: &'static str,
    pub message: String,
    pub exit_code: u8,
}

impl From<&Error> for ErrorInfo {
    fn from(e: &Error) -> Self {
        Self { code: e.code(), message: e.to_string(), exit_code: e.exit_code() }
    }
}

/// Validation result of one prompt file (`validate --path`).
#[derive(Debug, Clone, Serialize)]
pub struct FileValidation {
    pub path: String,
    pub validation: ValidationReport,
    pub estimated_prompt_tokens: TokenCount,
    /// Stable hash of this file's prompt text.
    pub prompt_hash: String,
    /// Jev judgement (`evaluate` only).
    pub judgement: Option<Judgement>,
}

/// Versioned report for `generate`, `optimize`, and `validate`.
/// Documented in `docs/JSON_SCHEMA.md`.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema_version: &'static str,
    pub proompt_version: &'static str,
    pub command: &'static str,
    pub status: Status,
    pub instruction_type: Option<InstructionType>,
    pub target_model: Option<String>,
    pub generator_model: Option<String>,
    pub artifacts: Vec<Artifact>,
    pub validation: Option<ValidationReport>,
    pub estimated_prompt_tokens: Option<TokenCount>,
    pub controls: Option<Controls>,
    pub reasoning: Option<ReasoningReport>,
    pub usage: Option<UsageSummary>,
    pub requests: Vec<RequestRecord>,
    pub stop_reason: Option<StopReason>,
    pub assumptions: Vec<String>,
    pub warnings: Vec<String>,
    pub written_files: Vec<String>,
    /// Per-file results of `validate --path` (empty otherwise).
    pub files: Vec<FileValidation>,
    /// History entry directory, when history is enabled.
    pub history_entry: Option<String>,
    /// Jev judgement of the primary instruction, when requested.
    pub judgement: Option<Judgement>,
    /// Stable hash of the primary instruction (see [`crate::hash`]).
    pub prompt_hash: Option<String>,
    /// Sampling seed sent to the generator, when configured.
    pub seed: Option<u64>,
    /// Distinct model names reported by the generator endpoint, in order of first use.
    pub reported_models: Vec<String>,
    /// Judge-guided search attempts (`--candidates`, `refine` or `reflect` with `--judge`).
    pub search: Vec<Attempt>,
    /// Worst-case estimate (`--dry-run`); no request was sent.
    pub estimate: Option<Estimate>,
    pub error: Option<ErrorInfo>,
}

impl Report {
    pub fn new(command: &'static str) -> Self {
        Self {
            schema_version: crate::JSON_SCHEMA_VERSION,
            proompt_version: crate::VERSION,
            command,
            status: Status::Ok,
            instruction_type: None,
            target_model: None,
            generator_model: None,
            artifacts: Vec::new(),
            validation: None,
            estimated_prompt_tokens: None,
            controls: None,
            reasoning: None,
            usage: None,
            requests: Vec::new(),
            stop_reason: None,
            assumptions: Vec::new(),
            warnings: Vec::new(),
            written_files: Vec::new(),
            files: Vec::new(),
            history_entry: None,
            judgement: None,
            prompt_hash: None,
            seed: None,
            reported_models: Vec::new(),
            search: Vec::new(),
            estimate: None,
            error: None,
        }
    }

    pub fn set_error(&mut self, e: &Error) {
        self.status = Status::Error;
        self.error = Some(e.into());
    }
}

/// Serialize any value as pretty JSON followed by a newline.
pub fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map(|s| s + "\n")
        .map_err(|e| Error::Output(format!("cannot serialize JSON: {e}")))
}

fn fence_for(content: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in content.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

fn count_str(c: &TokenCount) -> String {
    match (c.value, c.kind) {
        (None, _) => "unavailable".into(),
        (Some(v), CountKind::Reported) => format!("{v}"),
        (Some(v), CountKind::Estimated) => format!("~{v} (estimated)"),
        (Some(v), CountKind::Mixed) => format!("~{v} (partly estimated)"),
        (Some(v), CountKind::Partial) => format!("≥{v} (partially reported)"),
        (Some(v), CountKind::Unavailable) => format!("{v}"),
    }
}

fn validation_lines(v: &ValidationReport) -> Vec<String> {
    let mut lines = vec![
        format!("valid: {}", if v.valid { "yes" } else { "no" }),
        format!("characters: {} / {}", v.char_count, v.max_prompt_chars),
    ];
    for i in &v.issues {
        lines.push(format!("issue [{}]: {}", i.code, i.message));
    }
    lines
}

/// Render a successful report. Errors are rendered by the caller.
pub fn render_report(report: &Report, format: Format) -> Result<String> {
    match format {
        Format::Json => to_json(report),
        Format::Text => Ok(render_text(report)),
        Format::Markdown => Ok(render_markdown(report)),
    }
}

/// Human-readable judgement lines.
pub fn judgement_lines(j: &Judgement) -> Vec<String> {
    let mut lines = vec![format!("judge: {}", judge::summary(j))];
    for c in &j.checks {
        lines.push(format!(
            "check {}: {} (p={:.2}, confidence {:.2})",
            c.name,
            if c.passed { "pass" } else { "FAIL" },
            c.pass_probability,
            c.confidence
        ));
    }
    lines.push(format!(
        "detected type: {} (confidence {:.2})",
        j.detected_type.instruction_type, j.detected_type.confidence
    ));
    lines.extend(j.findings.iter().map(|f| format!("finding: {f}")));
    if !j.uncertain.is_empty() {
        lines.push(format!("uncertain (review manually): {}", j.uncertain.join(", ")));
    }
    lines
}

/// Human-readable dry-run estimate lines.
pub fn estimate_lines(e: &Estimate) -> Vec<String> {
    vec![
        "dry run: no request was sent".into(),
        format!("optimization runs: {}", e.optimization_runs),
        format!("generator requests: at most {}", e.max_requests),
        format!("first request input: ~{} tokens (estimated)", e.first_request_input_tokens),
        format!("output per request: at most {} tokens", e.max_output_tokens_per_request),
        format!("worst case: ~{} tokens (estimated)", e.worst_case_tokens),
        format!("judge requests: {}", e.judge_requests),
        format!("note: {}", e.note),
    ]
}

/// Human-readable search attempt lines.
pub fn search_lines(attempts: &[Attempt]) -> Vec<String> {
    attempts
        .iter()
        .map(|a| {
            let stage = match a.stage {
                crate::search::Stage::Candidate => "candidate",
                crate::search::Stage::Round => "round",
            };
            let quality = a.quality.map_or("unjudged".to_string(), |q| format!("quality {q:.2}"));
            let status = if a.valid { "valid" } else { "invalid" };
            let selected = if a.selected { " [selected]" } else { "" };
            format!("{stage} {}: {status}, {quality}, {} finding(s){selected}", a.index, a.findings)
        })
        .collect()
}

fn render_text(r: &Report) -> String {
    if let Some(e) = &r.estimate {
        return estimate_lines(e).into_iter().map(|l| l + "\n").collect();
    }
    if r.command == "validate" || r.command == "evaluate" {
        let mut out = String::new();
        if let Some(v) = &r.validation {
            for l in validation_lines(v) {
                out.push_str(&l);
                out.push('\n');
            }
        }
        if let Some(t) = &r.estimated_prompt_tokens {
            out.push_str(&format!("tokens: {}\n", count_str(t)));
        }
        if let Some(j) = &r.judgement {
            for l in judgement_lines(j) {
                out.push_str(&format!("{l}\n"));
            }
        }
        for f in &r.files {
            out.push_str(&format!("{}: {}\n", f.path, if f.validation.valid { "valid" } else { "INVALID" }));
            for l in validation_lines(&f.validation).iter().skip(1) {
                out.push_str(&format!("  {l}\n"));
            }
            for l in f.judgement.iter().flat_map(judgement_lines) {
                out.push_str(&format!("  {l}\n"));
            }
        }
        return out;
    }
    if !r.written_files.is_empty() {
        return r.written_files.iter().map(|f| format!("wrote {f}\n")).collect();
    }
    match r.artifacts.iter().find(|a| a.role == ArtifactRole::Primary) {
        Some(a) => format!("{}\n", a.content),
        None => String::new(),
    }
}

fn render_markdown(r: &Report) -> String {
    let mut s = String::from("# Proompt result\n\n");
    for a in &r.artifacts {
        let fence = fence_for(&a.content);
        let lang = if a.name.ends_with(".md") { "markdown" } else { "text" };
        s.push_str(&format!("## {}\n\n{fence}{lang}\n{}\n{fence}\n\n", a.name, a.content));
    }
    if let Some(v) = &r.validation {
        s.push_str("## Validation\n\n");
        for l in validation_lines(v) {
            s.push_str(&format!("- {l}\n"));
        }
        if let Some(t) = &r.estimated_prompt_tokens {
            s.push_str(&format!("- tokens: {}\n", count_str(t)));
        }
        if let Some(h) = &r.prompt_hash {
            s.push_str(&format!("- hash: {h}\n"));
        }
        s.push('\n');
    }
    if !r.files.is_empty() {
        s.push_str("## Files\n\n");
        for f in &r.files {
            s.push_str(&format!("### {}\n\n", f.path));
            for l in validation_lines(&f.validation) {
                s.push_str(&format!("- {l}\n"));
            }
            for l in f.judgement.iter().flat_map(judgement_lines) {
                s.push_str(&format!("- {l}\n"));
            }
            s.push('\n');
        }
    }
    if let Some(e) = &r.estimate {
        s.push_str("## Estimate\n\n");
        for l in estimate_lines(e) {
            s.push_str(&format!("- {l}\n"));
        }
        s.push('\n');
    }
    if !r.search.is_empty() {
        s.push_str("## Search\n\n");
        for l in search_lines(&r.search) {
            s.push_str(&format!("- {l}\n"));
        }
        s.push('\n');
    }
    if let Some(j) = &r.judgement {
        s.push_str("## Judgement\n\n");
        for l in judgement_lines(j) {
            s.push_str(&format!("- {l}\n"));
        }
        s.push('\n');
    }
    if let Some(u) = &r.usage {
        s.push_str("## Usage\n\n");
        s.push_str(&format!("- requests: {}\n", u.requests));
        s.push_str(&format!("- input tokens: {}\n", count_str(&u.input_tokens)));
        s.push_str(&format!("- output tokens: {}\n", count_str(&u.output_tokens)));
        s.push_str(&format!("- reasoning tokens: {}\n", count_str(&u.reasoning_tokens)));
        s.push_str(&format!("- total tokens: {}\n", count_str(&u.total_tokens)));
        s.push_str(&format!("- note: {}\n\n", u.note));
    }
    if !r.assumptions.is_empty() {
        s.push_str("## Assumptions\n\n");
        for a in &r.assumptions {
            s.push_str(&format!("- {a}\n"));
        }
        s.push('\n');
    }
    if !r.warnings.is_empty() {
        s.push_str("## Warnings\n\n");
        for w in &r.warnings {
            s.push_str(&format!("- {w}\n"));
        }
        s.push('\n');
    }
    if let Some(h) = &r.history_entry {
        s.push_str(&format!("## History\n\n- {h}\n\n"));
    }
    if !r.written_files.is_empty() {
        s.push_str("## Written files\n\n");
        for f in &r.written_files {
            s.push_str(&format!("- {f}\n"));
        }
        s.push('\n');
    }
    s
}

fn open_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Write `content` to `dest` without silently overwriting.
///
/// Content goes to a temporary file in the same directory first. Without
/// `force`, the temporary file is hard-linked into place, which fails
/// atomically if `dest` exists; on filesystems without hard links the
/// content is written through an exclusive `create_new` open instead. With
/// `force`, the temporary file atomically replaces `dest`.
pub fn write_file_safely(dest: &Path, content: &str, force: bool) -> Result<()> {
    let dir = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = dest.file_name().ok_or_else(|| Error::Output(format!("invalid output path {}", dest.display())))?;
    let tmp = dir.join(format!(".{}.proompt-{}.tmp", name.to_string_lossy(), std::process::id()));
    let write_to = |path: &Path| -> std::io::Result<()> {
        let mut f = open_new(path)?;
        let r = f.write_all(content.as_bytes()).and_then(|()| f.sync_all());
        if r.is_err() {
            // Only remove a file this call created.
            let _ = std::fs::remove_file(path);
        }
        r
    };
    let map_err = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Error::FileExists(dest.display().to_string())
        } else {
            Error::Output(format!("cannot write {}: {e}", dest.display()))
        }
    };
    write_to(&tmp).map_err(|e| Error::Output(format!("cannot write {}: {e}", tmp.display())))?;
    if force {
        return std::fs::rename(&tmp, dest).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            map_err(e)
        });
    }
    let linked = std::fs::hard_link(&tmp, dest);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(map_err(e)),
        // No hard-link support (e.g. FAT/exFAT, some network filesystems).
        Err(_) => write_to(dest).map_err(map_err),
    }
}

/// Write all artifacts into `dir`. Existing files are checked before any
/// file is written, so a refusal leaves the directory unchanged.
pub fn write_artifacts(dir: &Path, artifacts: &[Artifact], force: bool) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir).map_err(|e| Error::Output(format!("cannot create {}: {e}", dir.display())))?;
    if !force {
        for a in artifacts {
            let p = dir.join(&a.name);
            if p.symlink_metadata().is_ok() {
                return Err(Error::FileExists(p.display().to_string()));
            }
        }
    }
    let mut written = Vec::new();
    for a in artifacts {
        let p = dir.join(&a.name);
        write_file_safely(&p, &a.content, force)?;
        written.push(p);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(name: &str, content: &str) -> Artifact {
        Artifact { name: name.into(), role: ArtifactRole::Primary, content: content.into() }
    }

    #[test]
    fn refuses_to_overwrite_without_force() {
        let dir = tempfile::tempdir().unwrap();
        let arts = [art("PROMPT.txt", "first")];
        write_artifacts(dir.path(), &arts, false).unwrap();
        let err = write_artifacts(dir.path(), &[art("PROMPT.txt", "second")], false).unwrap_err();
        assert!(matches!(err, Error::FileExists(_)));
        assert_eq!(std::fs::read_to_string(dir.path().join("PROMPT.txt")).unwrap(), "first");
        write_artifacts(dir.path(), &[art("PROMPT.txt", "third")], true).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("PROMPT.txt")).unwrap(), "third");
        // No temporary files are left behind.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn precheck_leaves_directory_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("GOAL.md"), "keep").unwrap();
        let arts = [art("PROMPT.txt", "p"), art("GOAL.md", "g")];
        assert!(write_artifacts(dir.path(), &arts, false).is_err());
        assert!(!dir.path().join("PROMPT.txt").exists());
    }

    #[test]
    fn atomic_no_overwrite_detects_race() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("SYSTEM.md");
        std::fs::write(&p, "existing").unwrap();
        assert!(matches!(write_file_safely(&p, "new", false), Err(Error::FileExists(_))));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "existing");
    }

    #[test]
    fn foreign_temp_file_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join(format!(".PROMPT.txt.proompt-{}.tmp", std::process::id()));
        std::fs::write(&stale, "not ours").unwrap();
        assert!(write_file_safely(&dir.path().join("PROMPT.txt"), "x", false).is_err());
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "not ours");
        assert!(!dir.path().join("PROMPT.txt").exists());
    }

    #[test]
    fn written_content_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let content = "/goal Ship 🦀\n";
        write_artifacts(dir.path(), &[art("PROMPT.txt", content)], false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("PROMPT.txt")).unwrap(), content);
    }

    #[test]
    fn markdown_fence_exceeds_content_backticks() {
        assert_eq!(fence_for("plain"), "```");
        assert_eq!(fence_for("has ```` four"), "`````");
    }

    #[test]
    fn json_report_has_schema_fields() {
        let mut r = Report::new("generate");
        r.set_error(&Error::Timeout(5));
        let v: serde_json::Value = serde_json::from_str(&to_json(&r).unwrap()).unwrap();
        assert_eq!(v["schema_version"], "1");
        assert_eq!(v["status"], "error");
        assert_eq!(v["error"]["code"], "timeout");
        assert_eq!(v["error"]["exit_code"], 5);
        assert!(v["artifacts"].as_array().unwrap().is_empty());
    }
}
