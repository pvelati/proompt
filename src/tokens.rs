//! Token accounting. Provider-reported usage is authoritative; when it is
//! missing, Proompt falls back to a conservative heuristic that is always
//! labelled as an estimate.

use serde::Serialize;

/// Where a token count came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CountKind {
    /// Reported by the provider for the corresponding request.
    Reported,
    /// Heuristic estimate; not an exact token count.
    Estimated,
    /// Aggregate containing both reported and estimated values.
    Mixed,
    /// Reported by the provider for some requests only; value is a lower bound.
    Partial,
    /// Not reported and not estimable.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TokenCount {
    pub value: Option<u64>,
    pub kind: CountKind,
}

impl TokenCount {
    pub fn reported(value: u64) -> Self {
        Self { value: Some(value), kind: CountKind::Reported }
    }
    pub fn estimated(value: u64) -> Self {
        Self { value: Some(value), kind: CountKind::Estimated }
    }
    pub fn unavailable() -> Self {
        Self { value: None, kind: CountKind::Unavailable }
    }
}

/// Conservative token estimate: one token per three UTF-8 bytes, rounded up.
///
/// This deliberately over-estimates typical English text (~4 bytes/token)
/// and roughly matches one token per CJK character. It is NOT exact.
pub fn estimate_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(3)
}

/// Sum per-request counts into an aggregate, tracking provenance.
pub fn aggregate(counts: &[TokenCount]) -> TokenCount {
    if counts.is_empty() {
        return TokenCount { value: Some(0), kind: CountKind::Reported };
    }
    let mut sum = 0u64;
    let mut reported = 0usize;
    let mut estimated = 0usize;
    let mut missing = 0usize;
    for c in counts {
        match (c.value, c.kind) {
            (Some(v), CountKind::Reported) => {
                sum = sum.saturating_add(v);
                reported += 1;
            }
            (Some(v), _) => {
                sum = sum.saturating_add(v);
                estimated += 1;
            }
            (None, _) => missing += 1,
        }
    }
    let kind = match (reported, estimated, missing) {
        (_, 0, 0) => CountKind::Reported,
        (0, _, 0) => CountKind::Estimated,
        (_, _, 0) => CountKind::Mixed,
        (0, 0, _) => CountKind::Unavailable,
        _ => CountKind::Partial,
    };
    let value = if kind == CountKind::Unavailable { None } else { Some(sum) };
    TokenCount { value, kind }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_is_conservative_and_rounds_up() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("a"), 1);
        assert_eq!(estimate_tokens("abcd"), 2);
        // Each CJK character is 3 bytes -> one token each.
        assert_eq!(estimate_tokens("漢字"), 2);
    }

    #[test]
    fn aggregate_tracks_provenance() {
        let r = TokenCount::reported(10);
        let e = TokenCount::estimated(5);
        let u = TokenCount::unavailable();
        assert_eq!(aggregate(&[r, r]).kind, CountKind::Reported);
        assert_eq!(aggregate(&[e]).kind, CountKind::Estimated);
        let mixed = aggregate(&[r, e]);
        assert_eq!(mixed.kind, CountKind::Mixed);
        assert_eq!(mixed.value, Some(15));
        assert_eq!(aggregate(&[u, u]), TokenCount::unavailable());
        assert_eq!(aggregate(&[r, u]).kind, CountKind::Partial);
    }
}
