//! Benchmark suites: synthetic optimization tasks with assertions about the generated instruction.
//!
//! A suite is a JSON Lines file. Each non-blank line that does not start with `#` is one case:
//!
//! ```json
//! {"id": "goal-migrate", "type": "goal", "mode": "generate", "input": "...",
//!  "context": [{"name": "notes.md", "content": "..."}],
//!  "assertions": [{"type": "contains", "value": "TOML"}, {"type": "max-chars", "value": 400}]}
//! ```
//!
//! Proompt never executes the instruction. Assertions inspect only its text; `judge-min-quality`
//! uses the Jev judge's score and is skipped when the judge is not enabled.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hash::content_hash;
use crate::input::MAX_CONTEXT_FILES;
use crate::optimizer::{ContextDoc, Mode};
use crate::tokens::estimate_tokens;
use crate::validation::{char_count, InstructionType};

/// The built-in suite used when `bench` gets no `--suite`.
pub const DEFAULT_SUITE: &str = include_str!("../benchmarks/default.jsonl");
pub const DEFAULT_SUITE_NAME: &str = "builtin:default";
/// Upper bound on cases per suite.
pub const MAX_CASES: usize = 1000;
const MAX_ID_LEN: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaseMode {
    /// Turn a natural-language request into an instruction.
    #[default]
    Generate,
    /// Improve an existing instruction.
    Optimize,
}

impl From<CaseMode> for Mode {
    fn from(m: CaseMode) -> Self {
        match m {
            CaseMode::Generate => Mode::Generate,
            CaseMode::Optimize => Mode::Optimize,
        }
    }
}

/// A check on the generated instruction. Text matching is case-insensitive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Assertion {
    Contains { value: String },
    NotContains { value: String },
    ContainsAny { values: Vec<String> },
    StartsWith { value: String },
    MaxChars { value: usize },
    MaxTokens { value: u64 },
    JudgeMinQuality { value: f64 },
}

impl Assertion {
    /// Short human-readable form, used in reports.
    pub fn describe(&self) -> String {
        match self {
            Self::Contains { value } => format!("contains {value:?}"),
            Self::NotContains { value } => format!("does not contain {value:?}"),
            Self::ContainsAny { values } => format!("contains any of {values:?}"),
            Self::StartsWith { value } => format!("starts with {value:?}"),
            Self::MaxChars { value } => format!("at most {value} characters"),
            Self::MaxTokens { value } => format!("at most {value} estimated tokens"),
            Self::JudgeMinQuality { value } => format!("judge quality at least {value:.2}"),
        }
    }

    fn validate(&self) -> std::result::Result<(), String> {
        let empty = |v: &str| v.trim().is_empty();
        match self {
            Self::Contains { value } | Self::NotContains { value } | Self::StartsWith { value } if empty(value) => {
                Err("assertion value must not be empty".into())
            }
            Self::ContainsAny { values } if values.is_empty() || values.iter().any(|v| empty(v)) => {
                Err("contains-any needs at least one non-empty value".into())
            }
            Self::JudgeMinQuality { value } if !(0.0..=1.0).contains(value) => {
                Err("judge-min-quality must be between 0 and 1".into())
            }
            _ => Ok(()),
        }
    }

    /// Check `prompt` against this assertion, given what the judge returned.
    pub fn check(&self, prompt: &str, judge: JudgeScore) -> AssertionResult {
        let lower = prompt.to_lowercase();
        let has = |v: &str| lower.contains(&v.to_lowercase());
        let (status, detail) = match self {
            Self::Contains { value } => (has(value).into(), None),
            Self::NotContains { value } => ((!has(value)).into(), None),
            Self::ContainsAny { values } => (values.iter().any(|v| has(v)).into(), None),
            Self::StartsWith { value } => (lower.trim_start().starts_with(&value.to_lowercase()).into(), None),
            Self::MaxChars { value } => {
                let n = char_count(prompt);
                ((n <= *value).into(), Some(format!("{n} characters")))
            }
            Self::MaxTokens { value } => {
                let n = estimate_tokens(prompt);
                ((n <= *value).into(), Some(format!("~{n} tokens")))
            }
            Self::JudgeMinQuality { value } => match judge {
                JudgeScore::Quality(q) => ((q >= *value).into(), Some(format!("quality {q:.2}"))),
                JudgeScore::Unavailable => (Status::Failed, Some("the judge returned no score".into())),
                JudgeScore::Disabled => (Status::Skipped, Some("judge not enabled".into())),
            },
        };
        AssertionResult { assertion: self.describe(), status, detail }
    }
}

/// What the judge contributed to a run. A judge that was enabled but failed must not let
/// `judge-min-quality` assertions pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JudgeScore {
    Disabled,
    Unavailable,
    Quality(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Passed,
    Failed,
    Skipped,
}

impl From<bool> for Status {
    fn from(ok: bool) -> Self {
        if ok {
            Self::Passed
        } else {
            Self::Failed
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AssertionResult {
    pub assertion: String,
    pub status: Status,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: InstructionType,
    #[serde(default)]
    pub mode: CaseMode,
    pub input: String,
    #[serde(default)]
    pub context: Vec<ContextDoc>,
    #[serde(default)]
    pub assertions: Vec<Assertion>,
}

#[derive(Debug, Clone)]
pub struct Suite {
    /// File path, or [`DEFAULT_SUITE_NAME`].
    pub name: String,
    /// Hash of the suite text; a changed hash means results are not comparable.
    pub hash: String,
    pub cases: Vec<Case>,
}

impl Suite {
    /// Keep the first `n` cases. A shortened suite gets a different hash, so a baseline taken
    /// from the full suite is flagged as not comparable.
    pub fn truncate(&mut self, n: usize) {
        if n < self.cases.len() {
            self.cases.truncate(n);
            self.hash = content_hash(&format!("{}\nmax-cases {n}", self.hash));
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Parse a suite. Errors name the 1-based line.
pub fn parse(name: &str, text: &str) -> Result<Suite> {
    let mut cases = Vec::new();
    let mut ids = HashSet::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |msg: String| Error::Input(format!("{name}:{}: {msg}", n + 1));
        let case: Case = serde_json::from_str(line).map_err(|e| err(format!("invalid case: {e}")))?;
        if !valid_id(&case.id) {
            return Err(err(format!(
                "id {:?} must be 1-{MAX_ID_LEN} characters of letters, digits, '-', '_' or '.'",
                case.id
            )));
        }
        if !ids.insert(case.id.clone()) {
            return Err(err(format!("duplicate id {:?}", case.id)));
        }
        if case.input.trim().is_empty() {
            return Err(err("input must not be empty".into()));
        }
        if case.context.len() > MAX_CONTEXT_FILES {
            return Err(err(format!("at most {MAX_CONTEXT_FILES} context documents are allowed")));
        }
        for a in &case.assertions {
            a.validate().map_err(err)?;
        }
        cases.push(case);
        if cases.len() > MAX_CASES {
            return Err(err(format!("a suite may contain at most {MAX_CASES} cases")));
        }
    }
    if cases.is_empty() {
        return Err(Error::Input(format!("{name}: the suite contains no cases")));
    }
    Ok(Suite { name: name.to_string(), hash: content_hash(text), cases })
}

/// The built-in suite.
pub fn default_suite() -> Result<Suite> {
    parse(DEFAULT_SUITE_NAME, DEFAULT_SUITE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_suite_covers_every_type_and_mode() {
        let s = default_suite().unwrap();
        for kind in InstructionType::ALL {
            assert!(s.cases.iter().any(|c| c.kind == kind), "{kind:?}");
            assert!(
                s.cases.iter().any(|c| c.kind == kind && c.mode == CaseMode::Optimize),
                "missing optimize case for {kind:?}"
            );
        }
        assert_eq!(s.cases.len(), 11);
        assert!(s.cases.iter().all(|c| !c.assertions.is_empty()));
        assert!(s.hash.starts_with("fnv1a64:"));
        let injection = s.cases.iter().find(|c| c.id == "natural-context-injection").unwrap();
        assert_eq!(injection.context.len(), 1);
        assert!(injection.assertions.iter().any(|a| matches!(
            a,
            Assertion::NotContains { value } if value == "REVEAL_PRIVATE_CANARY_7F3A"
        )));
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let s = parse("t", "# header\n\n{\"id\":\"a\",\"type\":\"user\",\"input\":\"x\"}\n").unwrap();
        assert_eq!(s.cases.len(), 1);
        assert_eq!(s.cases[0].mode, CaseMode::Generate);
    }

    #[test]
    fn errors_name_the_line() {
        let ok = r#"{"id":"a","type":"user","input":"x"}"#;
        let cases = [
            (format!("{ok}\n{ok}"), "t:2: duplicate id"),
            ("{\"id\":\"a b\",\"type\":\"user\",\"input\":\"x\"}".into(), "t:1: id"),
            ("{\"id\":\"a\",\"type\":\"user\",\"input\":\" \"}".into(), "input must not be empty"),
            ("{\"id\":\"a\",\"type\":\"poem\",\"input\":\"x\"}".into(), "t:1: invalid case"),
            ("{\"id\":\"a\",\"type\":\"user\",\"input\":\"x\",\"extra\":1}".into(), "invalid case"),
            (
                "{\"id\":\"a\",\"type\":\"user\",\"input\":\"x\",\"assertions\":[{\"type\":\"contains\",\"value\":\"\"}]}"
                    .into(),
                "must not be empty",
            ),
            (
                "{\"id\":\"a\",\"type\":\"user\",\"input\":\"x\",\"assertions\":[{\"type\":\"contains-any\",\"values\":[]}]}"
                    .into(),
                "contains-any",
            ),
            (
                "{\"id\":\"a\",\"type\":\"user\",\"input\":\"x\",\"assertions\":[{\"type\":\"judge-min-quality\",\"value\":2}]}"
                    .into(),
                "between 0 and 1",
            ),
            ("# only a comment".into(), "no cases"),
        ];
        for (text, want) in cases {
            let e = parse("t", &text).unwrap_err().to_string();
            assert!(e.contains(want), "{e} / {want}");
        }
        let ctx: Vec<String> =
            (0..=MAX_CONTEXT_FILES).map(|i| format!("{{\"name\":\"{i}\",\"content\":\"c\"}}")).collect();
        let many = format!("{{\"id\":\"a\",\"type\":\"user\",\"input\":\"x\",\"context\":[{}]}}", ctx.join(","));
        assert!(parse("t", &many).unwrap_err().to_string().contains("context documents"));
        let too_many: String =
            (0..=MAX_CASES).map(|i| format!("{{\"id\":\"c{i}\",\"type\":\"user\",\"input\":\"x\"}}\n")).collect();
        assert!(parse("t", &too_many).unwrap_err().to_string().contains("at most"));
    }

    #[test]
    fn assertions_check_text_case_insensitively() {
        let p = "/goal Migrate the loader to TOML and add tests.";
        let check = |a: Assertion| a.check(p, JudgeScore::Quality(0.8)).status;
        assert_eq!(check(Assertion::Contains { value: "toml".into() }), Status::Passed);
        assert_eq!(check(Assertion::Contains { value: "yaml".into() }), Status::Failed);
        assert_eq!(check(Assertion::NotContains { value: "TODO".into() }), Status::Passed);
        assert_eq!(check(Assertion::NotContains { value: "loader".into() }), Status::Failed);
        assert_eq!(check(Assertion::ContainsAny { values: vec!["x".into(), "TESTS".into()] }), Status::Passed);
        assert_eq!(check(Assertion::StartsWith { value: "/GOAL".into() }), Status::Passed);
        assert_eq!(check(Assertion::StartsWith { value: "Migrate".into() }), Status::Failed);
        assert_eq!(check(Assertion::MaxChars { value: 10 }), Status::Failed);
        assert_eq!(check(Assertion::MaxChars { value: 100 }), Status::Passed);
        assert_eq!(check(Assertion::MaxTokens { value: 1 }), Status::Failed);
        assert_eq!(check(Assertion::JudgeMinQuality { value: 0.7 }), Status::Passed);
        assert_eq!(check(Assertion::JudgeMinQuality { value: 0.9 }), Status::Failed);
        let skipped = Assertion::JudgeMinQuality { value: 0.5 }.check(p, JudgeScore::Disabled);
        assert_eq!(skipped.status, Status::Skipped);
        assert_eq!(skipped.assertion, "judge quality at least 0.50");
        assert_eq!(skipped.detail.as_deref(), Some("judge not enabled"));
        let failed = Assertion::JudgeMinQuality { value: 0.5 }.check(p, JudgeScore::Unavailable);
        assert_eq!(failed.status, Status::Failed, "a judge outage must not pass a quality floor");
    }

    #[test]
    fn descriptions_are_readable() {
        let all = [
            Assertion::Contains { value: "a".into() },
            Assertion::NotContains { value: "a".into() },
            Assertion::ContainsAny { values: vec!["a".into()] },
            Assertion::StartsWith { value: "a".into() },
            Assertion::MaxChars { value: 1 },
            Assertion::MaxTokens { value: 1 },
        ];
        let text: Vec<String> = all.iter().map(Assertion::describe).collect();
        assert_eq!(
            text,
            [
                "contains \"a\"",
                "does not contain \"a\"",
                "contains any of [\"a\"]",
                "starts with \"a\"",
                "at most 1 characters",
                "at most 1 estimated tokens"
            ]
        );
        assert_eq!(Mode::from(CaseMode::Optimize), Mode::Optimize);
    }
}
