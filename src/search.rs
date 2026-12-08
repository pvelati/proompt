//! Judge-guided search over generated instructions.
//!
//! Proompt never runs the instruction it produces: the Jev judge scores the instruction text, and
//! that score is the selection metric.
//!
//! - Candidates (`--candidates K`): generate K variants that differ only in presentation
//!   ([`VARIANTS`]), judge each, and keep the highest quality one.
//! - `refine`: one more round that rewrites the best instruction to address its findings.
//! - `reflect`: up to `rounds` such rounds; it stops early when no findings remain or a round does
//!   not raise the judge quality.
//!
//! `max_iterations` limits the requests of each optimization run, and `total_token_budget` is shared
//! by all runs. Judge failures become warnings; a valid instruction is never discarded because of
//! them.

use serde::Serialize;

use crate::config::{Config, Strategy};
use crate::hash::content_hash;
use crate::judge::{Judge, Judgement, DEFAULT_MIN_CONFIDENCE};
use crate::optimizer::{
    self, effective_max_output, summarize, ArtifactRole, OptimizeRequest, Outcome, RequestRecord, MIN_OUTPUT_TOKENS,
    VARIANTS,
};
use crate::provider::HttpProvider;
use crate::Error;

/// Default number of `reflect` rounds.
pub const DEFAULT_ROUNDS: u32 = 3;
/// Upper bound for `--rounds`.
pub const MAX_ROUNDS: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    /// Number of candidates, 1..=[`optimizer::MAX_CANDIDATES`].
    pub candidates: u32,
    /// Improvement rounds after candidate selection; see [`rounds_for`].
    pub rounds: u32,
}

/// Improvement rounds implied by a strategy: none for `single`, one for `refine`, `reflect_rounds`
/// for `reflect`.
pub fn rounds_for(strategy: Strategy, reflect_rounds: u32) -> u32 {
    match strategy {
        Strategy::Single => 0,
        Strategy::Refine => 1,
        Strategy::Reflect => reflect_rounds,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Candidate,
    Round,
}

/// One optimization run of the search.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Attempt {
    pub stage: Stage,
    /// 1-based position within its stage.
    pub index: u32,
    pub variant: Option<&'static str>,
    pub valid: bool,
    /// Judge quality in [0, 1], when the judge answered.
    pub quality: Option<f64>,
    pub findings: usize,
    pub prompt_hash: Option<String>,
    /// True for the attempt whose instruction is returned.
    pub selected: bool,
    pub error: Option<String>,
}

pub struct SearchResult {
    pub outcome: Outcome,
    pub judgement: Option<Judgement>,
    pub attempts: Vec<Attempt>,
}

/// Search progress: the best judged outcome so far, or the latest failure when none succeeded.
enum State {
    Best(Box<Best>),
    Failed(Box<Outcome>),
}

struct Best {
    outcome: Outcome,
    judgement: Option<Judgement>,
    attempt: usize,
}

impl Best {
    fn quality(&self) -> Option<f64> {
        self.judgement.as_ref().map(|j| j.quality)
    }
}

fn primary(o: &Outcome) -> Option<String> {
    o.artifacts.iter().find(|a| a.role == ArtifactRole::Primary).map(|a| a.content.clone())
}

fn used_tokens(requests: &[RequestRecord]) -> u64 {
    requests.iter().map(|r| r.budget_charged).fold(0, u64::saturating_add)
}

fn attempt_for(stage: Stage, index: u32, variant: Option<&'static str>, o: &Outcome) -> Attempt {
    Attempt {
        stage,
        index,
        variant,
        valid: o.error.is_none(),
        quality: None,
        findings: 0,
        prompt_hash: primary(o).map(|p| content_hash(&p)),
        selected: false,
        error: o.error.as_ref().map(ToString::to_string),
    }
}

/// Mutable search state shared by the candidate and round phases.
struct Search<'a> {
    provider: &'a HttpProvider,
    cfg: &'a Config,
    req: &'a OptimizeRequest,
    judge: &'a Judge,
    requests: Vec<RequestRecord>,
    warnings: Vec<String>,
    attempts: Vec<Attempt>,
}

impl Search<'_> {
    /// Remaining shared token budget; `None` when unlimited.
    fn remaining(&self) -> Option<u64> {
        self.cfg.limits.total_token_budget.map(|b| b.saturating_sub(used_tokens(&self.requests)))
    }

    /// True when another optimization run could still send a request.
    fn can_continue(&self) -> bool {
        self.remaining().is_none_or(|r| r >= MIN_OUTPUT_TOKENS)
    }

    /// Run one optimization within whatever remains of the shared budget.
    fn optimize(&mut self, r: &OptimizeRequest) -> Outcome {
        let mut c = self.cfg.clone();
        c.limits.total_token_budget = self.remaining().map(|r| r.max(1));
        let o = optimizer::run(self.provider, &c, r);
        self.requests.extend(o.requests.iter().cloned());
        self.warnings.extend(o.warnings.iter().cloned());
        o
    }

    /// Judge a valid outcome and record the attempt. Returns the attempt index and judgement.
    fn judge(&mut self, o: &Outcome, mut attempt: Attempt) -> (usize, Option<Judgement>) {
        let j = match primary(o).filter(|_| o.error.is_none()) {
            Some(prompt) => match self.judge.evaluate(self.req.kind, &prompt, DEFAULT_MIN_CONFIDENCE) {
                Ok(j) => Some(j),
                Err(e) => {
                    self.warnings.push(format!("judge failed: {e}"));
                    None
                }
            },
            None => None,
        };
        attempt.quality = j.as_ref().map(|j| j.quality);
        attempt.findings = j.as_ref().map_or(0, |j| j.findings.len());
        self.attempts.push(attempt);
        (self.attempts.len() - 1, j)
    }

    /// Fold a candidate into the current state: the best valid outcome so far, or the latest failure.
    fn consider(&mut self, state: Option<State>, o: Outcome, attempt: Attempt) -> State {
        if o.error.is_some() {
            self.attempts.push(attempt);
            return match state {
                Some(State::Best(best)) => State::Best(best),
                _ => State::Failed(Box::new(o)),
            };
        }
        let (index, judgement) = self.judge(&o, attempt);
        let candidate = Best { outcome: o, judgement, attempt: index };
        match state {
            Some(State::Best(best)) if !matches!((candidate.quality(), best.quality()), (Some(q), b) if b.is_none_or(|b| q > b)) => {
                State::Best(best)
            }
            _ => State::Best(Box::new(candidate)),
        }
    }
}

/// Run the search. With one candidate and the `single` strategy this is one optimization run plus
/// one judgement.
pub fn run(
    provider: &HttpProvider,
    cfg: &Config,
    req: &OptimizeRequest,
    judge: &Judge,
    opts: SearchOptions,
) -> SearchResult {
    let mut s = Search { provider, cfg, req, judge, requests: Vec::new(), warnings: Vec::new(), attempts: Vec::new() };

    let first = s.optimize(req);
    let attempt = attempt_for(Stage::Candidate, 1, None, &first);
    let mut state = s.consider(None, first, attempt);
    for (i, variant) in (1..opts.candidates).zip(VARIANTS) {
        // Provider and budget failures would repeat; only invalid output is worth another candidate.
        if matches!(&state, State::Failed(o) if !matches!(o.error, Some(Error::Validation(_)))) {
            break;
        }
        if !s.can_continue() {
            s.warnings.push(format!("token budget exhausted; stopped after {i} candidate(s)"));
            break;
        }
        let mut r = req.clone();
        r.variant = Some(variant);
        let o = s.optimize(&r);
        let attempt = attempt_for(Stage::Candidate, i + 1, r.variant, &o);
        state = s.consider(Some(state), o, attempt);
    }

    let mut best = match state {
        State::Best(best) => *best,
        State::Failed(o) => return finish(s, *o, None),
    };

    for round in 1..=opts.rounds {
        let Some(bj) = &best.judgement else {
            s.warnings.push("no judgement available; improvement rounds skipped".into());
            break;
        };
        if bj.findings.is_empty() {
            break;
        }
        if !s.can_continue() {
            s.warnings.push("judge findings were not addressed: the token budget is exhausted".into());
            break;
        }
        let mut r = req.clone();
        r.feedback = bj.findings.clone();
        r.previous = primary(&best.outcome);
        let o = s.optimize(&r);
        let attempt = attempt_for(Stage::Round, round, None, &o);
        let why = o.error.as_ref().map(|e| format!("produced no valid instruction ({e})"));
        let (index, judgement) = s.judge(&o, attempt);
        let improved = matches!((judgement.as_ref().map(|j| j.quality), best.quality()), (Some(q), Some(b)) if q > b);
        if !improved {
            let why = why.unwrap_or_else(|| "did not raise the judge quality".into());
            s.warnings.push(format!("improvement round {round} {why}; kept the best instruction"));
            break;
        }
        best = Best { outcome: o, judgement, attempt: index };
    }

    s.attempts[best.attempt].selected = true;
    finish(s, best.outcome, best.judgement)
}

fn finish(s: Search<'_>, mut outcome: Outcome, judgement: Option<Judgement>) -> SearchResult {
    let max_output = effective_max_output(s.cfg, &mut Vec::new());
    let mut seen = std::collections::HashSet::new();
    let mut warnings = s.warnings;
    warnings.retain(|w| seen.insert(w.clone()));
    outcome.warnings = warnings;
    outcome.usage = summarize(s.cfg, max_output, &s.requests);
    outcome.requests = s.requests;
    SearchResult { outcome, judgement, attempts: s.attempts }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategies_map_to_rounds() {
        assert_eq!(rounds_for(Strategy::Single, 5), 0);
        assert_eq!(rounds_for(Strategy::Refine, 5), 1);
        assert_eq!(rounds_for(Strategy::Reflect, 5), 5);
    }
}
