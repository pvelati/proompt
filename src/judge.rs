//! Prompt quality judge backed by Jev, TypeSafe's calibrated decision model
//! (`POST {base_url}/systemone`).
//!
//! Jev does not generate text: it answers typed questions about a state with calibrated
//! probabilities. Proompt sends the instruction as the state and asks one atomic question per
//! quality property, then combines the answers in code. The results gate CI (`evaluate`) and feed
//! review findings back into the generator (see [`crate::search`]).
//!
//! The same endpoint policy as the generator applies: non-loopback endpoints (including the
//! default TypeSafe cloud API) are refused unless `[judge] allow_remote = true`, and the API key is
//! read only from `TYPESAFE_API_KEY` and never sent over plain HTTP to a non-loopback host.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{is_loopback, JudgeConfig, ProviderConfig, ENV_JUDGE_API_KEY};
use crate::error::{Error, Result};
use crate::provider::{display_url, HttpProvider};
use crate::validation::InstructionType;

/// Answers less confident than this are listed as uncertain unless a caller chooses otherwise.
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.6;

/// Overall-score levels, worst first.
const OVERALL_LEVELS: [&str; 5] = [
    "unusable: the receiving model could not act on it or would very likely do the wrong thing",
    "poor: major gaps or ambiguities; the result would likely miss the intent",
    "adequate: usable, but with gaps the receiving model must guess about",
    "good: clear and complete for the task, with minor room for improvement",
    "excellent: clear, specific, verifiable, and concise; nothing to add or remove",
];

struct Check {
    name: &'static str,
    question: &'static str,
    /// For inverted checks a "yes" answer is a defect.
    inverted: bool,
    finding: &'static str,
}

const CHECKS: [Check; 7] = [
    Check {
        name: "clear",
        question: "Is the instruction clear and unambiguous, so the receiving AI model would know exactly what it is \
                   being asked to do?",
        inverted: false,
        finding: "The instruction is ambiguous; state exactly what the model must do.",
    },
    Check {
        name: "specific",
        question: "Does the instruction name a concrete task and concrete deliverables rather than vague goals?",
        inverted: false,
        finding: "The task or deliverables are vague; name the concrete outputs expected.",
    },
    Check {
        name: "verifiable",
        question: "Does the instruction say how success or completion can be checked?",
        inverted: false,
        finding: "Completion is not verifiable; add acceptance criteria or a check the model must pass.",
    },
    Check {
        name: "constrained",
        question: "Does the instruction state the relevant constraints, such as scope, format, limits, or what not \
                   to do?",
        inverted: false,
        finding: "Relevant constraints (scope, format, limits) are missing.",
    },
    Check {
        name: "self_contained",
        question: "Can the instruction be followed without information that is neither in it nor in files it \
                   explicitly names?",
        inverted: false,
        finding: "The instruction relies on information it neither contains nor points to.",
    },
    Check {
        name: "contradictory",
        question: "Does the instruction contain requirements that contradict each other?",
        inverted: true,
        finding: "The instruction contains contradictory requirements; resolve them.",
    },
    Check {
        name: "padding",
        question: "Does the instruction contain filler, repetition, or text that does not change what the model \
                   should do?",
        inverted: true,
        finding: "The instruction contains filler or repetition; remove it.",
    },
];

fn type_description(kind: InstructionType) -> &'static str {
    match kind {
        InstructionType::Natural => "a natural-language task request written for an AI model",
        InstructionType::System => "a system prompt that sets an AI model's role, rules, and behaviour",
        InstructionType::User => "a single user message asking an AI model for something",
        InstructionType::Project => "project-level instructions for an AI coding agent working in a repository",
        InstructionType::Goal => "a /goal prompt that starts an autonomous AI agent on a defined objective",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckResult {
    pub name: String,
    pub question: String,
    /// Calibrated probability that the property holds (inverted checks are already flipped).
    pub pass_probability: f64,
    pub passed: bool,
    /// Probability of the more likely answer, in [0.5, 1].
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OverallScore {
    /// Expected level from 0 (unusable) to `levels - 1` (excellent); may be fractional.
    pub score: f64,
    pub levels: u32,
    pub label: String,
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DetectedType {
    pub instruction_type: String,
    pub confidence: f64,
    pub matches_declared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JudgeUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Judgement {
    /// Model version reported by the endpoint.
    pub model: String,
    /// Mean pass probability of all checks, in [0, 1].
    pub quality: f64,
    pub overall: OverallScore,
    pub detected_type: DetectedType,
    pub checks: Vec<CheckResult>,
    /// Actionable defects, suitable as generator feedback.
    pub findings: Vec<String>,
    /// Names of answers whose confidence is below the requested threshold; route these to human review.
    pub uncertain: Vec<String>,
    pub usage: Option<JudgeUsage>,
}

/// Apply the endpoint policy; mirrors the generator provider policy.
pub fn check_policy(cfg: &JudgeConfig) -> Result<()> {
    let local = is_loopback(&cfg.base_url);
    if !local && !cfg.allow_remote {
        return Err(Error::Config(format!(
            "refusing to send the instruction to the non-loopback judge endpoint {}; set judge.allow_remote = true \
             in the configuration file to permit it",
            display_url(&cfg.base_url)
        )));
    }
    if !local && cfg.api_key.is_none() {
        return Err(Error::Config(format!("{ENV_JUDGE_API_KEY} is not set")));
    }
    if !local && cfg.base_url.scheme() == "http" && cfg.api_key.is_some() {
        return Err(Error::Config(format!(
            "refusing to send {ENV_JUDGE_API_KEY} over unencrypted HTTP to a non-loopback endpoint"
        )));
    }
    Ok(())
}

#[derive(Clone)]
pub struct Judge {
    http: HttpProvider,
    model: String,
}

impl Judge {
    pub fn new(cfg: &JudgeConfig) -> Result<Self> {
        check_policy(cfg)?;
        let pc = ProviderConfig {
            base_url: cfg.base_url.clone(),
            generator_model: cfg.model.clone(),
            api_key: cfg.api_key.clone(),
            timeout_secs: cfg.timeout_secs,
            temperature: 0.0,
            seed: None,
            allow_remote: cfg.allow_remote,
        };
        Ok(Self { http: HttpProvider::without_policy_check(&pc)?, model: cfg.model.clone() })
    }

    /// Replay and record judge responses in `dir` (see [`HttpProvider::with_cache`]).
    #[must_use]
    pub fn with_cache(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.http = self.http.with_cache(dir);
        self
    }

    /// See [`HttpProvider::with_cache_scope`].
    #[must_use]
    pub fn with_cache_scope(mut self, scope: String) -> Self {
        self.http = self.http.with_cache_scope(scope);
        self
    }

    /// Judge one instruction. `min_confidence` marks answers for human review.
    pub fn evaluate(&self, kind: InstructionType, instruction: &str, min_confidence: f64) -> Result<Judgement> {
        let body = build_request(&self.model, kind, instruction);
        self.http.post_json("systemone", &body, |b| parse_response(b, kind, min_confidence))
    }
}

pub fn build_request(model: &str, kind: InstructionType, instruction: &str) -> Value {
    let mut questions = serde_json::Map::new();
    for c in &CHECKS {
        questions.insert(c.name.into(), json!({ "type": "noul", "instructions": c.question }));
    }
    let types: BTreeMap<&str, &str> = InstructionType::ALL.iter().map(|k| (k.as_str(), type_description(*k))).collect();
    questions.insert(
        "kind".into(),
        json!({
            "type": "choice",
            "instructions": "Which kind of AI instruction is this?",
            "criteria": types,
        }),
    );
    questions.insert(
        "overall".into(),
        json!({
            "type": "score",
            "instructions": "How effective is this instruction for the receiving AI model?",
            "criteria": OVERALL_LEVELS,
        }),
    );
    json!({
        "model": model,
        "state": { "instruction_type": kind.as_str(), "instruction": instruction },
        "questions": questions,
    })
}

#[derive(Deserialize)]
struct RawResponse {
    #[serde(default)]
    model: Option<String>,
    answers: BTreeMap<String, Value>,
    #[serde(default)]
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

fn malformed(msg: impl Into<String>) -> Error {
    Error::MalformedResponse(format!("judge: {}", msg.into()))
}

fn probability(v: &Value, field: &str, answer: &str) -> Result<f64> {
    v.get(field)
        .and_then(Value::as_f64)
        .filter(|p| (0.0..=1.0).contains(p))
        .ok_or_else(|| malformed(format!("answer {answer:?} lacks a probability {field:?} in [0, 1]")))
}

fn answer<'a>(answers: &'a BTreeMap<String, Value>, name: &str, kind: &str) -> Result<&'a Value> {
    let a = answers.get(name).ok_or_else(|| malformed(format!("missing answer {name:?}")))?;
    if a.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(malformed(format!("answer {name:?} is not of type {kind}")));
    }
    Ok(a)
}

pub fn parse_response(bytes: &[u8], declared: InstructionType, min_confidence: f64) -> Result<Judgement> {
    let raw: RawResponse = serde_json::from_slice(bytes).map_err(|e| malformed(format!("invalid JSON: {e}")))?;
    let mut checks = Vec::new();
    let mut findings = Vec::new();
    let mut uncertain = Vec::new();
    for c in &CHECKS {
        let yes = probability(answer(&raw.answers, c.name, "noul")?, "noul", c.name)?;
        let pass = if c.inverted { 1.0 - yes } else { yes };
        let confidence = pass.max(1.0 - pass);
        let passed = pass >= 0.5;
        if !passed {
            findings.push(c.finding.to_string());
        }
        if confidence < min_confidence {
            uncertain.push(c.name.to_string());
        }
        checks.push(CheckResult {
            name: c.name.into(),
            question: c.question.into(),
            pass_probability: pass,
            passed,
            confidence,
        });
    }

    let kind = answer(&raw.answers, "kind", "choice")?;
    let chosen =
        kind.get("choice").and_then(Value::as_str).ok_or_else(|| malformed("answer \"kind\" lacks a choice"))?;
    if !InstructionType::ALL.iter().any(|k| k.as_str() == chosen) {
        return Err(malformed(format!("answer \"kind\" chose unknown option {chosen:?}")));
    }
    let kind_conf = probability(kind, "confidence", "kind")?;
    let matches_declared = chosen == declared.as_str();
    if !matches_declared && kind_conf >= min_confidence {
        findings.push(format!(
            "It reads like a {chosen} instruction rather than a {} one; make its form fit the declared type.",
            declared.as_str()
        ));
    }
    if kind_conf < min_confidence {
        uncertain.push("kind".into());
    }

    let overall = answer(&raw.answers, "overall", "score")?;
    let levels = OVERALL_LEVELS.len() as u32;
    let score = overall
        .get("score")
        .and_then(Value::as_f64)
        .filter(|s| (0.0..=f64::from(levels - 1)).contains(s))
        .ok_or_else(|| malformed("answer \"overall\" lacks a score in range"))?;
    let overall_conf = probability(overall, "confidence", "overall")?;
    if overall_conf < min_confidence {
        uncertain.push("overall".into());
    }
    let label = OVERALL_LEVELS[score.round() as usize].split(':').next().unwrap_or_default().to_string();

    let quality = checks.iter().map(|c| c.pass_probability).sum::<f64>() / checks.len() as f64;
    Ok(Judgement {
        model: raw.model.unwrap_or_default(),
        quality,
        overall: OverallScore { score, levels, label, confidence: overall_conf },
        detected_type: DetectedType { instruction_type: chosen.to_string(), confidence: kind_conf, matches_declared },
        checks,
        findings,
        uncertain,
        usage: raw.usage.map(|u| JudgeUsage { input_tokens: u.input_tokens, output_tokens: u.output_tokens }),
    })
}

/// Which instruction a pairwise comparison prefers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Preference {
    A,
    B,
    Tie,
}

/// One pairwise answer, mapped back to the caller's A/B labels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Vote {
    pub preferred: Preference,
    pub confidence: f64,
}

/// A comparison asked in both orders, to expose position bias.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pairwise {
    pub model: String,
    /// A shown first.
    pub a_first: Vote,
    /// B shown first.
    pub b_first: Vote,
    /// Both orders gave the same answer.
    pub consistent: bool,
    /// The agreed preference; `None` when the orders disagree.
    pub winner: Option<Preference>,
    /// Mean confidence of the two answers.
    pub confidence: f64,
}

const PAIR_OPTIONS: [(&str, &str); 3] = [
    ("first", "the first instruction is more effective"),
    ("second", "the second instruction is more effective"),
    ("tie", "both are equally effective"),
];

pub fn build_pair_request(model: &str, kind: InstructionType, first: &str, second: &str) -> Value {
    let criteria: BTreeMap<&str, &str> = PAIR_OPTIONS.into_iter().collect();
    json!({
        "model": model,
        "state": { "instruction_type": kind.as_str(), "first_instruction": first, "second_instruction": second },
        "questions": {
            "better": {
                "type": "choice",
                "instructions": format!(
                    "Both texts are {}. Which one would make the receiving AI model do the intended task better: \
                     clearer, more specific, verifiable, constrained, and without filler?",
                    type_description(kind)
                ),
                "criteria": criteria,
            }
        },
    })
}

/// Parse a pairwise answer. `a_first` tells which order the request used.
pub fn parse_pair_response(bytes: &[u8], a_first: bool) -> Result<(String, Vote)> {
    let raw: RawResponse = serde_json::from_slice(bytes).map_err(|e| malformed(format!("invalid JSON: {e}")))?;
    let a = answer(&raw.answers, "better", "choice")?;
    let choice =
        a.get("choice").and_then(Value::as_str).ok_or_else(|| malformed("answer \"better\" lacks a choice"))?;
    let preferred = match (choice, a_first) {
        ("first", true) | ("second", false) => Preference::A,
        ("second", true) | ("first", false) => Preference::B,
        ("tie", _) => Preference::Tie,
        _ => return Err(malformed(format!("answer \"better\" chose unknown option {choice:?}"))),
    };
    let confidence = probability(a, "confidence", "better")?;
    Ok((raw.model.unwrap_or_default(), Vote { preferred, confidence }))
}

/// Combine the two orders.
pub fn combine(model: String, a_first: Vote, b_first: Vote) -> Pairwise {
    let consistent = a_first.preferred == b_first.preferred;
    Pairwise {
        model,
        a_first,
        b_first,
        consistent,
        winner: consistent.then_some(a_first.preferred),
        confidence: (a_first.confidence + b_first.confidence) / 2.0,
    }
}

impl Judge {
    /// Ask which of two instructions is better, in both orders.
    pub fn compare(&self, kind: InstructionType, a: &str, b: &str) -> Result<Pairwise> {
        let (model, a_first) = self
            .http
            .post_json("systemone", &build_pair_request(&self.model, kind, a, b), |r| parse_pair_response(r, true))?;
        let (_, b_first) = self
            .http
            .post_json("systemone", &build_pair_request(&self.model, kind, b, a), |r| parse_pair_response(r, false))?;
        Ok(combine(model, a_first, b_first))
    }
}

/// One-line summary for logs and text output.
pub fn summary(j: &Judgement) -> String {
    format!(
        "quality {:.2} | overall {} ({:.1}/{}) | {} finding(s) | {} uncertain",
        j.quality,
        j.overall.label,
        j.overall.score,
        j.overall.levels - 1,
        j.findings.len(),
        j.uncertain.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse_base_url, Secret};

    fn response(nouls: &[(&str, f64)], choice: &str, conf: f64, score: f64) -> String {
        let mut answers = serde_json::Map::new();
        for (n, p) in nouls {
            answers.insert((*n).into(), json!({"type": "noul", "noul": p}));
        }
        answers.insert("kind".into(), json!({"type": "choice", "choice": choice, "confidence": conf}));
        answers.insert("overall".into(), json!({"type": "score", "score": score, "confidence": conf}));
        json!({"model": "jev-test", "answers": answers, "usage": {"input_tokens": 10, "output_tokens": 0}}).to_string()
    }

    fn all(p_good: f64, p_bad: f64) -> Vec<(&'static str, f64)> {
        CHECKS.iter().map(|c| (c.name, if c.inverted { p_bad } else { p_good })).collect()
    }

    #[test]
    fn request_has_one_question_per_check_plus_kind_and_overall() {
        let v = build_request("jev-latest", InstructionType::Goal, "Ship it.");
        assert_eq!(v["questions"].as_object().unwrap().len(), CHECKS.len() + 2);
        assert_eq!(v["state"]["instruction"], "Ship it.");
        assert_eq!(v["questions"]["kind"]["criteria"].as_object().unwrap().len(), 5);
        assert_eq!(v["questions"]["overall"]["criteria"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn inverted_checks_are_flipped_and_findings_reported() {
        let mut nouls = all(0.9, 0.1);
        nouls[2].1 = 0.2; // not verifiable
        nouls[5].1 = 0.8; // contradictory
        let j = parse_response(response(&nouls, "goal", 0.9, 3.0).as_bytes(), InstructionType::Goal, 0.6).unwrap();
        assert_eq!(j.findings.len(), 2, "{:?}", j.findings);
        assert!(!j.checks[5].passed);
        assert!((j.checks[5].pass_probability - 0.2).abs() < 1e-9);
        assert_eq!(j.overall.label, "good");
        assert!(j.detected_type.matches_declared);
        assert!(j.uncertain.is_empty());
    }

    #[test]
    fn type_mismatch_and_low_confidence_are_reported() {
        let j = parse_response(response(&all(0.55, 0.1), "user", 0.95, 2.0).as_bytes(), InstructionType::Goal, 0.6)
            .unwrap();
        assert!(j.findings.iter().any(|f| f.contains("user instruction")));
        assert_eq!(j.uncertain.len(), 5);
    }

    #[test]
    fn low_confidence_kind_and_overall_are_uncertain() {
        let j = parse_response(response(&all(0.95, 0.05), "goal", 0.4, 3.0).as_bytes(), InstructionType::Goal, 0.6)
            .unwrap();
        assert_eq!(j.uncertain, ["kind", "overall"]);
        let mut bad: serde_json::Value = serde_json::from_str(&response(&all(0.9, 0.1), "goal", 0.9, 3.0)).unwrap();
        bad["answers"]["clear"] = json!({"type": "score", "score": 1, "confidence": 0.9});
        let err = parse_response(bad.to_string().as_bytes(), InstructionType::Goal, 0.6).unwrap_err();
        assert!(err.to_string().contains("not of type noul"), "{err}");
    }

    #[test]
    fn malformed_answers_are_rejected() {
        let mut nouls = all(0.9, 0.1);
        nouls.pop();
        assert!(parse_response(response(&nouls, "goal", 0.9, 3.0).as_bytes(), InstructionType::Goal, 0.5).is_err());
        let bad = [
            response(&all(1.5, 0.1), "goal", 0.9, 3.0),
            response(&all(0.9, 0.1), "poem", 0.9, 3.0),
            response(&all(0.9, 0.1), "goal", 0.9, 7.0),
            "{}".into(),
        ];
        for b in bad {
            assert!(matches!(
                parse_response(b.as_bytes(), InstructionType::Goal, 0.5),
                Err(Error::MalformedResponse(_))
            ));
        }
    }

    #[test]
    fn remote_judge_requires_opt_in_key_and_tls() {
        let cfg = |url: &str, remote: bool, key: bool| JudgeConfig {
            base_url: parse_base_url(url).unwrap(),
            model: "jev-latest".into(),
            api_key: key.then(|| Secret::new("k".into())),
            timeout_secs: 5,
            allow_remote: remote,
        };
        assert!(check_policy(&cfg("https://api.typesafe.ai/v1", false, true)).is_err());
        assert!(check_policy(&cfg("https://api.typesafe.ai/v1", true, false)).is_err());
        assert!(check_policy(&cfg("http://judge.example/v1", true, true)).is_err());
        assert!(check_policy(&cfg("https://api.typesafe.ai/v1", true, true)).is_ok());
        assert!(check_policy(&cfg("http://127.0.0.1:9/v1", false, false)).is_ok());
    }

    #[test]
    fn pairwise_maps_orders_back_and_detects_position_bias() {
        let v = build_pair_request("jev", InstructionType::User, "A text", "B text");
        assert_eq!(v["state"]["first_instruction"], "A text");
        assert_eq!(v["questions"]["better"]["criteria"].as_object().unwrap().len(), 3);
        let body = |c: &str| {
            json!({"model": "jev-1", "answers": {"better": {"type": "choice", "choice": c, "confidence": 0.8}}})
                .to_string()
        };
        let (model, vote) = parse_pair_response(body("first").as_bytes(), true).unwrap();
        assert_eq!((model.as_str(), vote.preferred), ("jev-1", Preference::A));
        assert_eq!(parse_pair_response(body("first").as_bytes(), false).unwrap().1.preferred, Preference::B);
        assert_eq!(parse_pair_response(body("second").as_bytes(), false).unwrap().1.preferred, Preference::A);
        assert_eq!(parse_pair_response(body("second").as_bytes(), true).unwrap().1.preferred, Preference::B);
        assert_eq!(parse_pair_response(body("tie").as_bytes(), false).unwrap().1.preferred, Preference::Tie);
        assert!(parse_pair_response(body("third").as_bytes(), true)
            .unwrap_err()
            .to_string()
            .contains("unknown option"));
        assert!(parse_pair_response(b"{\"answers\":{\"better\":{\"type\":\"choice\"}}}", true).is_err());
        assert!(parse_pair_response(b"[]", true).is_err());

        let a = Vote { preferred: Preference::A, confidence: 0.9 };
        let b = Vote { preferred: Preference::B, confidence: 0.7 };
        let agreed = combine("m".into(), a, a);
        assert_eq!((agreed.winner, agreed.consistent), (Some(Preference::A), true));
        let biased = combine("m".into(), a, b);
        assert_eq!((biased.winner, biased.consistent), (None, false));
        assert!((biased.confidence - 0.8).abs() < 1e-9);
    }
}
