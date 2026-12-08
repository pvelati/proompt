//! Judge calibration: compare Jev quality scores with human good/bad labels.
//!
//! A labels file is JSON Lines; each non-blank line that does not start with `#` is
//! `{"id": "...", "type": "goal", "prompt": "...", "label": "good"}` (`id` is optional). The metrics
//! show whether `--min-quality` thresholds used by `evaluate` and `bench` match human judgement.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::validation::InstructionType;

/// Upper bound on labelled samples per file.
pub const MAX_LABELS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Label {
    Good,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Labelled {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: InstructionType,
    pub prompt: String,
    pub label: Label,
}

/// Parse a labels file. Samples without an id get `line-N`.
pub fn parse_labels(name: &str, text: &str) -> Result<Vec<Labelled>> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |msg: String| Error::Input(format!("{name}:{}: {msg}", n + 1));
        let mut l: Labelled = serde_json::from_str(line).map_err(|e| err(format!("invalid label: {e}")))?;
        if l.prompt.trim().is_empty() {
            return Err(err("prompt must not be empty".into()));
        }
        l.id.get_or_insert_with(|| format!("line-{}", n + 1));
        out.push(l);
        if out.len() > MAX_LABELS {
            return Err(err(format!("at most {MAX_LABELS} labels are allowed")));
        }
    }
    if out.is_empty() {
        return Err(Error::Input(format!("{name}: no labels")));
    }
    Ok(out)
}

/// A labelled sample with its judge quality.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Scored {
    pub id: String,
    pub label: Label,
    pub quality: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Confusion {
    /// Labelled good, scored at or above the threshold.
    pub true_good: usize,
    /// Labelled bad, scored at or above the threshold.
    pub false_good: usize,
    /// Labelled bad, scored below the threshold.
    pub true_bad: usize,
    /// Labelled good, scored below the threshold.
    pub false_bad: usize,
}

impl Confusion {
    pub fn at(samples: &[Scored], threshold: f64) -> Self {
        let mut c = Self::default();
        for s in samples {
            match (s.label, s.quality >= threshold) {
                (Label::Good, true) => c.true_good += 1,
                (Label::Bad, true) => c.false_good += 1,
                (Label::Bad, false) => c.true_bad += 1,
                (Label::Good, false) => c.false_bad += 1,
            }
        }
        c
    }

    fn total(self) -> usize {
        self.true_good + self.false_good + self.true_bad + self.false_bad
    }

    pub fn accuracy(self) -> Option<f64> {
        ratio(self.true_good + self.true_bad, self.total())
    }

    /// Of the samples the gate would accept, the share labelled good.
    pub fn precision(self) -> Option<f64> {
        ratio(self.true_good, self.true_good + self.false_good)
    }

    /// Of the samples labelled good, the share the gate would accept.
    pub fn recall(self) -> Option<f64> {
        ratio(self.true_good, self.true_good + self.false_bad)
    }

    pub fn f1(self) -> Option<f64> {
        match (self.precision(), self.recall()) {
            (Some(p), Some(r)) if p + r > 0.0 => Some(2.0 * p * r / (p + r)),
            _ => None,
        }
    }

    /// Cohen's kappa: agreement with the labels beyond chance. `None` when only one label class is
    /// present or chance agreement is 1.
    pub fn kappa(self) -> Option<f64> {
        let n = self.total() as f64;
        let observed = self.accuracy()?;
        let accepted = (self.true_good + self.false_good) as f64;
        let good = (self.true_good + self.false_bad) as f64;
        if good == 0.0 || good == n {
            return None;
        }
        let chance = (accepted * good + (n - accepted) * (n - good)) / (n * n);
        (chance < 1.0).then(|| (observed - chance) / (1.0 - chance))
    }
}

fn ratio(part: usize, whole: usize) -> Option<f64> {
    (whole > 0).then(|| part as f64 / whole as f64)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BestThreshold {
    pub threshold: f64,
    pub kappa: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Metrics {
    pub samples: usize,
    pub good: usize,
    pub bad: usize,
    pub threshold: f64,
    pub confusion: Confusion,
    pub accuracy: Option<f64>,
    pub precision: Option<f64>,
    pub recall: Option<f64>,
    pub f1: Option<f64>,
    pub kappa: Option<f64>,
    /// Probability that a random good sample scores higher than a random bad one.
    pub auc: Option<f64>,
    /// Threshold on a 0.01 grid with the highest kappa (lowest such threshold on ties).
    pub best_threshold: Option<BestThreshold>,
    pub mean_quality_good: Option<f64>,
    pub mean_quality_bad: Option<f64>,
}

fn mean_of(samples: &[Scored], label: Label) -> Option<f64> {
    let q: Vec<f64> = samples.iter().filter(|s| s.label == label).map(|s| s.quality).collect();
    (!q.is_empty()).then(|| q.iter().sum::<f64>() / q.len() as f64)
}

/// Mann-Whitney AUC; ties count one half.
pub fn auc(samples: &[Scored]) -> Option<f64> {
    let good: Vec<f64> = samples.iter().filter(|s| s.label == Label::Good).map(|s| s.quality).collect();
    let bad: Vec<f64> = samples.iter().filter(|s| s.label == Label::Bad).map(|s| s.quality).collect();
    if good.is_empty() || bad.is_empty() {
        return None;
    }
    let wins: f64 = good
        .iter()
        .flat_map(|g| {
            bad.iter().map(move |b| {
                if g > b {
                    1.0
                } else if g < b {
                    0.0
                } else {
                    0.5
                }
            })
        })
        .sum();
    Some(wins / (good.len() * bad.len()) as f64)
}

pub fn best_threshold(samples: &[Scored]) -> Option<BestThreshold> {
    let mut best: Option<BestThreshold> = None;
    for step in 0..=100u32 {
        let threshold = f64::from(step) / 100.0;
        if let Some(kappa) = Confusion::at(samples, threshold).kappa() {
            if best.is_none_or(|b| kappa > b.kappa) {
                best = Some(BestThreshold { threshold, kappa });
            }
        }
    }
    best
}

pub fn metrics(samples: &[Scored], threshold: f64) -> Metrics {
    let c = Confusion::at(samples, threshold);
    Metrics {
        samples: samples.len(),
        good: samples.iter().filter(|s| s.label == Label::Good).count(),
        bad: samples.iter().filter(|s| s.label == Label::Bad).count(),
        threshold,
        confusion: c,
        accuracy: c.accuracy(),
        precision: c.precision(),
        recall: c.recall(),
        f1: c.f1(),
        kappa: c.kappa(),
        auc: auc(samples),
        best_threshold: best_threshold(samples),
        mean_quality_good: mean_of(samples, Label::Good),
        mean_quality_bad: mean_of(samples, Label::Bad),
    }
}

fn opt(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".into(), |v| format!("{v:.3}"))
}

/// Human-readable metric lines.
pub fn lines(m: &Metrics) -> Vec<String> {
    let c = m.confusion;
    let mut out = vec![
        format!("samples: {} ({} good, {} bad)", m.samples, m.good, m.bad),
        format!(
            "at --min-quality {:.2}: accepted {} good + {} bad, rejected {} bad + {} good",
            m.threshold, c.true_good, c.false_good, c.true_bad, c.false_bad
        ),
        format!(
            "accuracy {} | precision {} | recall {} | F1 {} | kappa {}",
            opt(m.accuracy),
            opt(m.precision),
            opt(m.recall),
            opt(m.f1),
            opt(m.kappa)
        ),
        format!(
            "AUC {} | mean quality good {} / bad {}",
            opt(m.auc),
            opt(m.mean_quality_good),
            opt(m.mean_quality_bad)
        ),
    ];
    if let Some(b) = m.best_threshold {
        out.push(format!("best threshold {:.2} (kappa {:.3})", b.threshold, b.kappa));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(label: Label, quality: f64) -> Scored {
        Scored { id: String::new(), label, quality }
    }

    #[test]
    fn metrics_match_hand_computed_values() {
        let samples =
            [s(Label::Good, 0.9), s(Label::Good, 0.8), s(Label::Good, 0.4), s(Label::Bad, 0.75), s(Label::Bad, 0.2)];
        let m = metrics(&samples, 0.7);
        assert_eq!(m.confusion, Confusion { true_good: 2, false_good: 1, true_bad: 1, false_bad: 1 });
        assert_eq!((m.samples, m.good, m.bad), (5, 3, 2));
        assert!((m.accuracy.unwrap() - 0.6).abs() < 1e-9);
        assert!((m.precision.unwrap() - 2.0 / 3.0).abs() < 1e-9);
        assert!((m.recall.unwrap() - 2.0 / 3.0).abs() < 1e-9);
        assert!((m.f1.unwrap() - 2.0 / 3.0).abs() < 1e-9);
        // chance = (3*3 + 2*2) / 25 = 0.52; kappa = (0.6 - 0.52) / 0.48
        assert!((m.kappa.unwrap() - 0.08 / 0.48).abs() < 1e-9);
        // good beats bad in 5 of 6 pairs (0.4 < 0.75)
        assert!((m.auc.unwrap() - 5.0 / 6.0).abs() < 1e-9);
        let best = m.best_threshold.unwrap();
        assert!((best.threshold - 0.76).abs() < 1e-9 && best.kappa > m.kappa.unwrap(), "{best:?}");
        assert!((m.mean_quality_bad.unwrap() - 0.475).abs() < 1e-9);
        let text = lines(&m).join("\n");
        assert!(text.contains("best threshold 0.76") && text.contains("AUC 0.833"), "{text}");
    }

    #[test]
    fn degenerate_inputs_have_no_ratio() {
        let only_good = [s(Label::Good, 0.5), s(Label::Good, 0.5)];
        let m = metrics(&only_good, 0.7);
        assert_eq!((m.precision, m.f1, m.kappa, m.auc, m.mean_quality_bad), (None, None, None, None, None));
        assert_eq!(m.recall, Some(0.0));
        assert!(m.best_threshold.is_none());
        assert!(lines(&m).iter().any(|l| l.contains("precision n/a")));
        assert_eq!(auc(&[s(Label::Good, 0.5), s(Label::Bad, 0.5)]), Some(0.5));
        assert_eq!(metrics(&[], 0.5).accuracy, None);
    }

    #[test]
    fn labels_parse_with_line_numbers() {
        let text = "# h\n{\"type\":\"goal\",\"prompt\":\"/goal x\",\"label\":\"good\"}\n\n{\"id\":\"b\",\"type\":\"user\",\"prompt\":\"y\",\"label\":\"bad\"}";
        let l = parse_labels("f", text).unwrap();
        assert_eq!(l[0].id.as_deref(), Some("line-2"));
        assert_eq!((l[1].id.as_deref(), l[1].label), (Some("b"), Label::Bad));
        for (text, want) in [
            ("{\"type\":\"goal\",\"prompt\":\"x\",\"label\":\"ok\"}", "f:1: invalid label"),
            ("{\"type\":\"goal\",\"prompt\":\" \",\"label\":\"good\"}", "must not be empty"),
            ("# none", "no labels"),
        ] {
            assert!(parse_labels("f", text).unwrap_err().to_string().contains(want), "{want}");
        }
        let many: String =
            (0..=MAX_LABELS).map(|_| "{\"type\":\"goal\",\"prompt\":\"x\",\"label\":\"good\"}\n").collect();
        assert!(parse_labels("f", &many).unwrap_err().to_string().contains("at most"));
    }
}
