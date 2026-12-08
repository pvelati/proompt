mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::{chat_body, ok_candidate, MockResponse, MockServer};

const SYNTHETIC_KEY: &str = "sk-synthetic-cli-key-1234";

/// Run the binary with an isolated, minimal environment.
fn run(home: &Path, args: &[&str], env: &[(&str, &str)], stdin: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_proompt"));
    cmd.args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Windows networking (Winsock) needs SystemRoot even in a cleared environment.
    if cfg!(windows) {
        for k in ["SystemRoot", "SYSTEMROOT"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn proompt");
    if let Some(text) = stdin {
        child.stdin.take().expect("stdin").write_all(text.as_bytes()).expect("write stdin");
    }
    child.wait_with_output().expect("wait")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", stdout(o)))
}

fn home() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

#[test]
fn help_and_version() {
    let h = home();
    let o = run(h.path(), &["--help"], &[], None);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    for cmd in ["generate", "optimize", "validate", "models", "config", "Exit codes"] {
        assert!(out.contains(cmd), "help lacks {cmd}");
    }
    let o = run(h.path(), &["--version"], &[], None);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("0.1.0"));
    let o = run(h.path(), &["generate", "--help"], &[], None);
    for flag in [
        "--type",
        "--input",
        "--file",
        "--output",
        "--reasoning",
        "--verbosity",
        "--depth",
        "--optimization",
        "--strategy",
        "--max-prompt-chars",
        "--max-output-tokens",
        "--total-token-budget",
        "--max-iterations",
        "--config",
        "--model",
        "--format",
        "--verbose",
        "--quiet",
    ] {
        assert!(stdout(&o).contains(flag), "generate help lacks {flag}");
    }
}

#[test]
fn usage_errors_exit_2() {
    let h = home();
    for args in [&["generate", "--max-iterations", "9"][..], &["unknown"], &["generate", "--reasoning", "max"]] {
        assert_eq!(run(h.path(), args, &[], None).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn validate_counts_unicode_and_sets_exit_codes() {
    let h = home();
    let o = run(h.path(), &["validate", "--input", "héllo 🦀", "--max-prompt-chars", "7"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("characters: 7 / 7"));
    assert!(stdout(&o).contains("(estimated)"));

    let o =
        run(h.path(), &["validate", "--input", "héllo 🦀!", "--max-prompt-chars", "7", "--format", "json"], &[], None);
    assert_eq!(o.status.code(), Some(6));
    let v = json(&o);
    assert_eq!(v["status"], "error");
    assert_eq!(v["error"]["code"], "validation");
    assert_eq!(v["validation"]["char_count"], 8);
    assert_eq!(v["estimated_prompt_tokens"]["kind"], "estimated");
}

#[test]
fn validate_reads_stdin_and_checks_goal_prefix() {
    let h = home();
    let o = run(h.path(), &["validate", "--type", "goal"], &[], Some("/goal Ship the synthetic parser\n"));
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let o = run(h.path(), &["validate", "--type", "goal", "--input", "-"], &[], Some("Ship it"));
    assert_eq!(o.status.code(), Some(6));
    assert!(stdout(&o).contains("missing_goal_prefix"));
}

#[test]
fn validate_default_limit_is_499() {
    let h = home();
    let ok = "a".repeat(499);
    let bad = "a".repeat(500);
    assert_eq!(run(h.path(), &["validate", "--input", &ok], &[], None).status.code(), Some(0));
    assert_eq!(run(h.path(), &["validate", "--input", &bad], &[], None).status.code(), Some(6));
}

#[test]
fn empty_stdin_is_an_input_error() {
    let h = home();
    let o = run(h.path(), &["generate", "--format", "json"], &[], None);
    assert_eq!(o.status.code(), Some(4));
    assert_eq!(json(&o)["error"]["code"], "input");
}

#[test]
fn generate_text_output_is_the_primary_prompt() {
    let h = home();
    let server = MockServer::start(vec![ok_candidate("Summarise the synthetic report in 3 bullets.")]);
    let o =
        run(h.path(), &["generate", "--input", "summarise report"], &[("PROOMPT_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(stdout(&o), "Summarise the synthetic report in 3 bullets.\n");
}

#[test]
fn generate_json_follows_schema() {
    let h = home();
    let server = MockServer::start(vec![ok_candidate("Do the synthetic task.")]);
    let o = run(
        h.path(),
        &["generate", "--type", "user", "--format", "json", "--reasoning", "high", "--depth", "deep"],
        &[("PROOMPT_BASE_URL", &server.base_url)],
        Some("do the task"),
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["schema_version"], "1");
    assert_eq!(v["proompt_version"], "0.1.0");
    assert_eq!(v["command"], "generate");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["instruction_type"], "user");
    assert_eq!(v["target_model"], "qwen4-35b-a3b");
    assert_eq!(v["artifacts"][0]["name"], "USER.md");
    assert_eq!(v["artifacts"][0]["role"], "primary");
    assert_eq!(v["validation"]["valid"], true);
    assert_eq!(v["controls"]["reasoning"], "high");
    assert_eq!(v["controls"]["depth"], "deep");
    assert_eq!(v["reasoning"]["enforced"], false);
    assert_eq!(v["reasoning"]["native_control"]["source"], "unknown");
    assert_eq!(v["usage"]["requests"], 1);
    assert_eq!(v["usage"]["total_tokens"]["kind"], "reported");
    assert_eq!(v["stop_reason"], "validated");
    assert_eq!(v["estimated_prompt_tokens"]["kind"], "estimated");
    assert!(v["estimated_prompt_tokens"]["value"].as_u64().unwrap() > 0);
    assert!(v["error"].is_null());
    // Diagnostics go to stderr, never stdout.
    assert!(stderr(&o).contains("not enforced"));
}

#[test]
fn json_input_via_stdin() {
    let h = home();
    let server = MockServer::start(vec![ok_candidate("Use the notes.")]);
    let input = r#"{"input":"write a prompt","context":[{"name":"notes.md","content":"synthetic"}]}"#;
    let o = run(
        h.path(),
        &["optimize", "--input-format", "json", "--format", "json"],
        &[("PROOMPT_BASE_URL", &server.base_url)],
        Some(input),
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let body = server.requests()[0].json();
    assert!(body["messages"][1]["content"].as_str().unwrap().contains("<context name=\"notes.md\">"));
}

#[test]
fn context_files_are_read_but_directories_rejected() {
    let h = home();
    let server = MockServer::start(vec![ok_candidate("Ok.")]);
    let f = h.path().join("context.md");
    std::fs::write(&f, "Synthetic context line.").unwrap();
    let url = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["generate", "--input", "x", "--file", f.to_str().unwrap()], &url, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(server.requests()[0].body.contains("Synthetic context line."));
    let o = run(h.path(), &["generate", "--input", "x", "--file", h.path().to_str().unwrap()], &url, None);
    assert_eq!(o.status.code(), Some(4));
}

#[test]
fn output_files_are_never_silently_overwritten() {
    let h = home();
    let out_dir = h.path().join("out");
    let out = out_dir.to_str().unwrap();
    let server = MockServer::start(vec![ok_candidate("First."), ok_candidate("Second."), ok_candidate("Third.")]);
    let url = [("PROOMPT_BASE_URL", server.base_url.as_str())];

    let o = run(h.path(), &["generate", "--input", "x", "--output", out], &url, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("PROMPT.txt"));
    assert_eq!(std::fs::read_to_string(out_dir.join("PROMPT.txt")).unwrap(), "First.");

    let o = run(h.path(), &["generate", "--input", "x", "--output", out, "--format", "json"], &url, None);
    assert_eq!(o.status.code(), Some(8));
    assert_eq!(json(&o)["error"]["code"], "file_exists");
    assert_eq!(std::fs::read_to_string(out_dir.join("PROMPT.txt")).unwrap(), "First.");

    let o = run(h.path(), &["generate", "--input", "x", "--output", out, "--force"], &url, None);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(out_dir.join("PROMPT.txt")).unwrap(), "Third.");
}

#[test]
fn configuration_precedence_cli_env_file() {
    let h = home();
    let server = MockServer::start(vec![ok_candidate("A."), ok_candidate("B.")]);
    let cfg = h.path().join("proompt.toml");
    // The file points at a closed port; the environment must win.
    std::fs::write(
        &cfg,
        "[provider]\nbase_url = \"http://127.0.0.1:9/v1\"\ngenerator_model = \"file-model\"\n[limits]\nmax_prompt_chars = 100\n",
    )
    .unwrap();
    let cfg_s = cfg.to_str().unwrap();
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_GENERATOR_MODEL", "env-model")];

    let o = run(h.path(), &["--config", cfg_s, "generate", "--input", "x"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let o = run(h.path(), &["--config", cfg_s, "generate", "--input", "x", "--model", "cli-model"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));

    let reqs = server.requests();
    assert_eq!(reqs[0].json()["model"], "env-model");
    assert_eq!(reqs[1].json()["model"], "cli-model");
    // File value applies where nothing overrides it.
    assert!(reqs[0].json()["messages"][0]["content"].as_str().unwrap().contains("at most 100 characters"));

    // PROOMPT_CONFIG is used when --config is absent.
    let o = run(h.path(), &["config", "show", "--format", "json"], &[("PROOMPT_CONFIG", cfg_s)], None);
    let v = json(&o);
    assert_eq!(v["provider"]["generator_model"], "file-model");
    assert_eq!(v["limits"]["max_prompt_chars"], 100);
}

#[test]
fn xdg_config_file_is_loaded() {
    let h = home();
    let dir = h.path().join("xdg").join("proompt");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.toml"), "[optimization]\nverbosity = \"detailed\"\n").unwrap();
    let o = run(h.path(), &["config", "show"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("verbosity = detailed"));
}

#[test]
fn invalid_configuration_exits_3() {
    let h = home();
    let cfg = h.path().join("bad.toml");
    std::fs::write(&cfg, "[provider]\napi_key = \"sk-synthetic-should-not-print\"\n").unwrap();
    let o =
        run(h.path(), &["--config", cfg.to_str().unwrap(), "--format", "json", "generate", "--input", "x"], &[], None);
    assert_eq!(o.status.code(), Some(3));
    let v = json(&o);
    assert_eq!(v["error"]["code"], "config");
    assert!(!stdout(&o).contains("sk-synthetic-should-not-print"));
    assert!(!stderr(&o).contains("sk-synthetic-should-not-print"));

    let o = run(h.path(), &["--config", h.path().join("missing.toml").to_str().unwrap(), "config", "show"], &[], None);
    assert_eq!(o.status.code(), Some(3));
}

#[test]
fn remote_endpoint_is_refused_without_network_access() {
    let h = home();
    let o =
        run(h.path(), &["generate", "--input", "x"], &[("PROOMPT_BASE_URL", "https://llm.example.invalid/v1")], None);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("non-loopback"));
}

#[test]
fn secrets_are_never_printed() {
    let h = home();
    let server = MockServer::start(vec![ok_candidate("Ok."), MockResponse::status(401, "{\"error\":\"bad key\"}")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_API_KEY", SYNTHETIC_KEY)];
    let outputs = [
        run(h.path(), &["config", "show"], &env, None),
        run(h.path(), &["config", "show", "--format", "json"], &env, None),
        run(h.path(), &["--verbose", "generate", "--input", "x", "--format", "json"], &env, None),
        run(h.path(), &["--verbose", "generate", "--input", "x", "--format", "json"], &env, None),
    ];
    for o in &outputs {
        assert!(!stdout(o).contains(SYNTHETIC_KEY));
        assert!(!stderr(o).contains(SYNTHETIC_KEY));
    }
    assert!(stdout(&outputs[0]).contains("set (redacted)"));
    assert_eq!(outputs[3].status.code(), Some(5));
    // The key is sent to the configured endpoint only.
    assert_eq!(server.requests()[0].header("authorization"), Some(format!("Bearer {SYNTHETIC_KEY}").as_str()));
}

#[test]
fn provider_failures_exit_5_with_json_error() {
    let h = home();
    let server = MockServer::start(vec![
        MockResponse::ok("garbage"),
        MockResponse::ok(chat_body("x", None)).delayed(std::time::Duration::from_secs(3)),
    ]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_TIMEOUT_SECS", "1")];
    let o = run(h.path(), &["generate", "--input", "x", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(5));
    assert_eq!(json(&o)["error"]["code"], "malformed_response");
    let o = run(h.path(), &["generate", "--input", "x", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(5));
    let v = json(&o);
    assert_eq!(v["error"]["code"], "timeout");
    assert_eq!(v["stop_reason"], "timeout");
}

#[test]
fn validation_failure_after_iterations_exits_6() {
    let h = home();
    let long = "w".repeat(600);
    let server = MockServer::start(vec![ok_candidate(&long), ok_candidate(&long), ok_candidate(&long)]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["generate", "--input", "x", "--format", "json", "--max-iterations", "2"], &env, None);
    assert_eq!(o.status.code(), Some(6));
    let v = json(&o);
    assert_eq!(v["usage"]["requests"], 2);
    assert_eq!(v["stop_reason"], "iteration_limit");
    assert!(v["artifacts"].as_array().unwrap().is_empty());
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn budget_exhaustion_exits_7() {
    let h = home();
    let server = MockServer::start(vec![]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["generate", "--input", "x", "--total-token-budget", "10", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(7));
    assert_eq!(json(&o)["error"]["code"], "budget_exhausted");
    assert!(server.requests().is_empty());
}

#[test]
fn models_reports_unknown_capabilities_and_checks_endpoint() {
    let h = home();
    let o = run(h.path(), &["models"], &[], None);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("Qwen4-35B-A3B"));
    assert!(out.contains("native reasoning control: unknown"));
    assert!(out.contains("not checked"));

    let server = MockServer::start(vec![MockResponse::ok(r#"{"data":[{"id":"qwen4-35b-a3b"}]}"#)]);
    let o = run(
        h.path(),
        &["models", "--check", "--format", "json", "--model", "missing-gen"],
        &[("PROOMPT_BASE_URL", &server.base_url)],
        None,
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["target"]["availability"]["listed"], true);
    assert_eq!(v["target"]["availability"]["source"], "verified");
    assert_eq!(v["generator"]["availability"]["listed"], false);
    assert_eq!(v["target"]["profile"]["quantization"]["source"], "unknown");
}

#[test]
fn config_init_creates_once_and_never_overwrites() {
    let h = home();
    let o = run(h.path(), &["config", "init"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let path = h.path().join("xdg").join("proompt").join("config.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("api_key ="));
    std::fs::write(&path, "# user edits\n").unwrap();
    let o = run(h.path(), &["config", "init"], &[], None);
    assert_eq!(o.status.code(), Some(8));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "# user edits\n");
    let o = run(h.path(), &["config", "path"], &[], None);
    assert!(stdout(&o).contains("config.toml"));
}

#[test]
fn validate_multiple_files_for_ci() {
    let h = home();
    let good = h.path().join("good.txt");
    let bad = h.path().join("bad,1.txt");
    std::fs::write(&good, "/goal Ship the synthetic parser\n").unwrap();
    std::fs::write(&bad, "Ship it\n").unwrap();
    let (g, b) = (good.to_str().unwrap(), bad.to_str().unwrap());

    let o = run(h.path(), &["validate", "--type", "goal", "--path", g], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains(&format!("{g}: valid")));

    let args = ["validate", "--type", "goal", "--path", g, "--path", b, "--format", "json", "--github-annotations"];
    let o = run(h.path(), &args, &[], None);
    assert_eq!(o.status.code(), Some(6));
    let v = json(&o);
    assert_eq!(v["files"].as_array().unwrap().len(), 2);
    assert_eq!(v["files"][0]["validation"]["valid"], true);
    assert_eq!(v["files"][1]["validation"]["valid"], false);
    assert!(v["error"]["message"].as_str().unwrap().contains("1 of 2"));
    let err = stderr(&o);
    assert!(err.contains("::error file="), "{err}");
    assert!(err.contains("bad%2C1.txt"), "property values are escaped: {err}");
    assert!(err.contains("missing_goal_prefix"));

    let o = run(h.path(), &["validate", "--path", h.path().to_str().unwrap()], &[], None);
    assert_eq!(o.status.code(), Some(4), "directories are rejected");
    let o = run(h.path(), &["validate", "--path", g, "--input", "x"], &[], None);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn validate_accepts_json_input() {
    let h = home();
    let o =
        run(h.path(), &["validate", "--input-format", "json", "--format", "json"], &[], Some(r#"{"input": "Do it."}"#));
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json(&o)["validation"]["char_count"], 6);
    let doc = r#"{"input": "Do it.", "context": [{"name": "a.md", "content": "x"}]}"#;
    let o = run(h.path(), &["validate", "--input-format", "json"], &[], Some(doc));
    assert_eq!(o.status.code(), Some(4));
}

#[test]
fn history_records_runs_and_lists_them() {
    let h = home();
    let hist = h.path().join("history");
    let hist_s = hist.to_str().unwrap();
    let ctx = h.path().join("notes.md");
    std::fs::write(&ctx, "synthetic notes").unwrap();
    let server = MockServer::start(vec![ok_candidate("/goal Ship the synthetic parser"), MockResponse::ok("garbage")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_HISTORY_DIR", hist_s)];

    let args = ["generate", "--type", "goal", "--input", "ship", "--file", ctx.to_str().unwrap(), "--format", "json"];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let entry = json(&o)["history_entry"].as_str().unwrap().to_string();
    let entry = Path::new(&entry);
    assert_eq!(std::fs::read_to_string(entry.join("artifacts/PROMPT.txt")).unwrap(), "/goal Ship the synthetic parser");
    let request = std::fs::read_to_string(entry.join("request.json")).unwrap();
    assert!(request.contains("notes.md") && !request.contains("synthetic notes"), "context content is not stored");

    // Failed runs are recorded too; --no-history skips recording.
    let o = run(h.path(), &["generate", "--input", "again"], &env, None);
    assert_eq!(o.status.code(), Some(5));
    let o = run(h.path(), &["generate", "--input", "skip", "--no-history"], &env, None);
    assert_eq!(o.status.code(), Some(5));

    let o = run(h.path(), &["history", "list", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    let entries = v["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["status"], "ok");
    assert_eq!(entries[1]["status"], "error");
    assert_eq!(entries[1]["error_code"], "malformed_response");

    let o = run(h.path(), &["history", "--history", hist_s, "list", "--type", "goal"], &[], None);
    assert_eq!(stdout(&o).lines().count(), 1);
    let id = entries[0]["id"].as_str().unwrap();
    let o = run(h.path(), &["history", "show", id], &env, None);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("/goal Ship the synthetic parser"));
    let o = run(h.path(), &["history", "show", "../etc"], &env, None);
    assert_eq!(o.status.code(), Some(4));
    let o = run(h.path(), &["history", "list"], &[], None);
    assert_eq!(o.status.code(), Some(3), "no history directory configured");
}
