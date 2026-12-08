//! Manual tests against a real OpenAI-compatible endpoint.
//!
//! They are `#[ignore]`d and never run in CI. Run them locally with:
//!
//! ```sh
//! PROOMPT_LIVE_BASE_URL=http://127.0.0.1:8080/v1 cargo test --test live -- --ignored --test-threads 1
//! ```
//!
//! Optional: `PROOMPT_LIVE_MODEL` (generator model name), `PROOMPT_API_KEY`.

use std::process::{Command, Output};

fn live(args: &[&str]) -> Option<Output> {
    let Ok(base_url) = std::env::var("PROOMPT_LIVE_BASE_URL") else {
        eprintln!("PROOMPT_LIVE_BASE_URL is not set; skipping");
        return None;
    };
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_proompt"));
    cmd.args(args).env("PROOMPT_BASE_URL", base_url).env("PROOMPT_TIMEOUT_SECS", "300");
    if let Ok(model) = std::env::var("PROOMPT_LIVE_MODEL") {
        cmd.env("PROOMPT_GENERATOR_MODEL", model);
    }
    Some(cmd.output().expect("run proompt"))
}

fn report(o: &Output) -> serde_json::Value {
    eprintln!("{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).expect("JSON report")
}

#[test]
#[ignore = "requires a live endpoint (PROOMPT_LIVE_BASE_URL)"]
fn live_models_check() {
    let Some(o) = live(&["models", "--check", "--format", "json"]) else { return };
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
#[ignore = "requires a live endpoint (PROOMPT_LIVE_BASE_URL)"]
fn live_generate_goal_is_valid() {
    let args = ["generate", "--type", "goal", "--input", "add a --dry-run flag to a CLI tool", "--format", "json"];
    let Some(o) = live(&args) else { return };
    let v = report(&o);
    assert_eq!(o.status.code(), Some(0), "{v:#}");
    assert_eq!(v["validation"]["valid"], true);
    assert!(v["artifacts"][0]["content"].as_str().unwrap().starts_with("/goal "));
}

#[test]
#[ignore = "requires a live endpoint (PROOMPT_LIVE_BASE_URL)"]
fn live_optimize_with_refine_stays_within_limits() {
    let args = [
        "optimize",
        "--input",
        "Please could you maybe write a summary of the attached report, thanks a lot",
        "--strategy",
        "refine",
        "--max-iterations",
        "3",
        "--format",
        "json",
    ];
    let Some(o) = live(&args) else { return };
    let v = report(&o);
    assert_eq!(o.status.code(), Some(0), "{v:#}");
    assert!(v["validation"]["char_count"].as_u64().unwrap() <= 499);
    assert!(v["usage"]["requests"].as_u64().unwrap() <= 3);
}

#[test]
#[ignore = "requires a live endpoint (PROOMPT_LIVE_BASE_URL)"]
fn live_bundle_writes_all_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("handoff");
    let args = [
        "bundle",
        "--input",
        "Build a small CLI that counts words in UTF-8 text files",
        "--doc",
        "REPO.md",
        "--output",
        out.to_str().unwrap(),
        "--format",
        "json",
    ];
    let Some(o) = live(&args) else { return };
    let v = report(&o);
    assert_eq!(o.status.code(), Some(0), "{v:#}");
    for f in ["PROMPT.txt", "GOAL.md", "ARCHITECTURE.md", "REPO.md"] {
        assert!(out.join(f).is_file(), "{f} missing");
    }
}

/// Sends one synthetic prompt to the TypeSafe API. Needs `TYPESAFE_API_KEY`.
#[test]
#[ignore = "requires TYPESAFE_API_KEY and network access to api.typesafe.ai"]
fn live_jev_judge() {
    if std::env::var("TYPESAFE_API_KEY").is_err() {
        eprintln!("TYPESAFE_API_KEY is not set; skipping");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = dir.path().join("judge.yaml");
    std::fs::write(&cfg, "judge:\n  allow_remote: true\n").expect("write config");
    let o = Command::new(env!("CARGO_BIN_EXE_proompt"))
        .args([
            "evaluate",
            "--config",
            cfg.to_str().unwrap(),
            "--type",
            "goal",
            "--min-quality",
            "0",
            "--format",
            "json",
        ])
        .args(["--input", "/goal Add a --dry-run flag to the synthetic CLI; all existing tests must pass."])
        .output()
        .expect("run proompt");
    let v = report(&o);
    assert_eq!(o.status.code(), Some(0), "{v:#}");
    let q = v["judgement"]["quality"].as_f64().expect("quality");
    assert!((0.0..=1.0).contains(&q));
}
