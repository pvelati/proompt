//! Local validation of generated instructions. The LLM is never trusted to
//! enforce limits.

use serde::{Deserialize, Serialize};

pub const GOAL_PREFIX: &str = "/goal";

/// Supported instruction types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstructionType {
    Natural,
    System,
    User,
    Project,
    Goal,
}

impl InstructionType {
    pub const ALL: [InstructionType; 5] = [Self::Natural, Self::System, Self::User, Self::Project, Self::Goal];

    pub fn as_str(self) -> &'static str {
        match self {
            InstructionType::Natural => "natural",
            InstructionType::System => "system",
            InstructionType::User => "user",
            InstructionType::Project => "project",
            InstructionType::Goal => "goal",
        }
    }

    /// File name of the primary artifact for this type.
    pub fn primary_artifact(self) -> &'static str {
        match self {
            InstructionType::Natural | InstructionType::Goal => "PROMPT.txt",
            InstructionType::System => "SYSTEM.md",
            InstructionType::User => "USER.md",
            InstructionType::Project => "PROJECT.md",
        }
    }
}

impl std::str::FromStr for InstructionType {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "natural" => Ok(Self::Natural),
            "system" => Ok(Self::System),
            "user" => Ok(Self::User),
            "project" => Ok(Self::Project),
            "goal" => Ok(Self::Goal),
            _ => Err(format!("invalid value '{s}'; expected one of: natural, system, user, project, goal")),
        }
    }
}

/// Count Unicode scalar values (Rust `char`s). Whitespace and newlines count.
pub fn char_count(text: &str) -> usize {
    text.chars().count()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub code: String,
    pub message: String,
}

impl Issue {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    pub valid: bool,
    pub char_count: usize,
    pub max_prompt_chars: usize,
    pub issues: Vec<Issue>,
}

impl ValidationReport {
    pub fn summary(&self) -> String {
        self.issues.iter().map(|i| i.message.as_str()).collect::<Vec<_>>().join("; ")
    }
}

/// Validate a complete primary prompt.
pub fn validate_prompt(text: &str, kind: InstructionType, max_prompt_chars: usize) -> ValidationReport {
    let count = char_count(text);
    let mut issues = Vec::new();

    if text.trim().is_empty() {
        issues.push(Issue::new("empty", "prompt is empty"));
    }
    if count > max_prompt_chars {
        issues.push(Issue::new("too_long", format!("prompt has {count} characters; the limit is {max_prompt_chars}")));
    }
    if kind == InstructionType::Goal {
        let rest = text.strip_prefix(GOAL_PREFIX);
        match rest {
            Some(r) if r.starts_with([' ', '\n']) && !r.trim().is_empty() => {}
            Some(_) => issues.push(Issue::new(
                "goal_without_objective",
                "goal prompt must contain an objective after the /goal prefix",
            )),
            None => issues.push(Issue::new("missing_goal_prefix", "goal prompt must start with \"/goal \"")),
        }
    }
    if text.contains('\0') {
        issues.push(Issue::new("nul_character", "prompt contains a NUL character"));
    }

    ValidationReport { valid: issues.is_empty(), char_count: count, max_prompt_chars, issues }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_unicode_scalar_values_not_bytes() {
        assert_eq!(char_count("abc"), 3);
        assert_eq!(char_count("héllo"), 5);
        assert_eq!(char_count("漢字"), 2);
        assert_eq!(char_count("🦀"), 1);
        // "e" + combining acute accent is two scalar values.
        assert_eq!(char_count("e\u{301}"), 2);
        // Family emoji built with zero-width joiners: 5 scalar values.
        assert_eq!(char_count("👨\u{200d}👩\u{200d}👧"), 5);
    }

    #[test]
    fn nul_characters_are_rejected() {
        let r = validate_prompt("a\0b", InstructionType::System, 499);
        assert!(!r.valid);
        assert!(r.issues.iter().any(|i| i.code == "nul_character"));
        for t in InstructionType::ALL {
            assert_eq!(t.as_str().parse::<InstructionType>(), Ok(t));
        }
    }

    #[test]
    fn whitespace_and_newlines_count() {
        assert_eq!(char_count(" a\n\tb \r\n"), 8);
    }

    #[test]
    fn limit_is_inclusive() {
        let text = "x".repeat(499);
        assert!(validate_prompt(&text, InstructionType::Natural, 499).valid);
        let text = "x".repeat(500);
        let r = validate_prompt(&text, InstructionType::Natural, 499);
        assert!(!r.valid);
        assert_eq!(r.issues[0].code, "too_long");
        assert_eq!(r.char_count, 500);
    }

    #[test]
    fn multibyte_text_at_limit_is_valid() {
        let text = "🦀".repeat(10);
        assert_eq!(text.len(), 40);
        assert!(validate_prompt(&text, InstructionType::Natural, 10).valid);
    }

    #[test]
    fn goal_prefix_counts_toward_limit() {
        let body = "x".repeat(10);
        let text = format!("/goal {body}");
        assert!(validate_prompt(&text, InstructionType::Goal, 16).valid);
        assert!(!validate_prompt(&text, InstructionType::Goal, 15).valid);
    }

    #[test]
    fn goal_requires_prefix_and_objective() {
        let r = validate_prompt("Do things", InstructionType::Goal, 499);
        assert_eq!(r.issues[0].code, "missing_goal_prefix");
        let r = validate_prompt("/goal   ", InstructionType::Goal, 499);
        assert_eq!(r.issues[0].code, "goal_without_objective");
        let r = validate_prompt("/goalx do", InstructionType::Goal, 499);
        assert!(!r.valid);
        assert!(validate_prompt("/goal Ship v1", InstructionType::Goal, 499).valid);
    }

    #[test]
    fn empty_prompt_is_invalid() {
        let r = validate_prompt(" \n", InstructionType::System, 499);
        assert!(!r.valid);
        assert_eq!(r.issues[0].code, "empty");
    }
}
