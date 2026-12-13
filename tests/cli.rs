mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::{candidate, chat_body, closed_port_url, ok_candidate, MockResponse, MockServer};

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
    // LLVM_PROFILE_FILE keeps coverage of the child process under `cargo llvm-cov`.
    let keep: &[&str] =
        if cfg!(windows) { &["SystemRoot", "SYSTEMROOT", "LLVM_PROFILE_FILE"] } else { &["LLVM_PROFILE_FILE"] };
    {
        for k in keep {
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
        let mut handle = child.stdin.take().expect("stdin");
        // The child may exit before draining stdin (for example, `batch` refuses
        // to run inside a batch item up front). A broken pipe is then an
        // expected outcome, not a test error; the assertions below still check
        // the exit code and output.
        match handle.write_all(text.as_bytes()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
            Err(e) => panic!("write stdin: {e}"),
        }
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
fn tier_flags_select_tier_and_enforce_its_budget() {
    let h = home();
    // Usage errors: unknown tier, bad size, mutually exclusive flags.
    for args in [
        &["generate", "--tier", "nope", "--input", "x"][..],
        &["generate", "--params", "bogus", "--input", "x"][..],
        &["generate", "--tier", "local-small", "--params", "7b", "--input", "x"][..],
    ] {
        assert_eq!(run(h.path(), args, &[], None).status.code(), Some(2), "{args:?}");
    }

    // A 600-character candidate fits local-high (799) and frontier (1199),
    // but not local-small (349) or local-medium (499): the tier budget is the
    // validated hard limit.
    let long = "a".repeat(600);
    for (tier, code) in [("local-small", 6), ("local-medium", 6), ("local-high", 0), ("frontier", 0)] {
        let server = MockServer::start(vec![ok_candidate(&long), ok_candidate(&long), ok_candidate(&long)]);
        let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
        let o = run(h.path(), &["generate", "--tier", tier, "--input", "x", "--format", "json"], &env, None);
        assert_eq!(o.status.code(), Some(code), "{tier}: {}", stderr(&o));
        if code == 0 {
            assert_eq!(json(&o)["artifacts"][0]["content"].as_str().unwrap().chars().count(), 600);
        }
    }
}

#[test]
fn params_select_tier_end_to_end() {
    let h = home();
    // 7b -> local-small: its 349-character budget rejects a 600-character candidate.
    let long = "a".repeat(600);
    let server = MockServer::start(vec![ok_candidate(&long), ok_candidate(&long), ok_candidate(&long)]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["generate", "--params", "7b", "--input", "x", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    // 70b -> local-high: the same candidate fits within the 799-character budget.
    let server = MockServer::start(vec![ok_candidate(&long)]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["generate", "--params", "70b", "--input", "x", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
}

#[test]
fn legacy_profile_warns_and_models_reports_tier() {
    let h = home();
    let cfg_path = h.path().join("config.toml");
    std::fs::write(&cfg_path, "[target]\nprofile = \"qwen4-35b-a3b/base\"\n").unwrap();
    let cfg = cfg_path.to_str().unwrap();
    let server = MockServer::start(vec![ok_candidate("Summarise the synthetic report in 3 bullets.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["generate", "--config", cfg, "--input", "summarise report"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("deprecated"), "{}", stderr(&o));

    let o = run(h.path(), &["models", "--config", cfg, "--format", "json"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json(&o)["target"]["tier"], "local-medium");

    // Default tier without any configuration; --params and --tier override it.
    let o = run(h.path(), &["models", "--format", "json"], &[], None);
    assert_eq!(json(&o)["target"]["tier"], "local-medium");
    let o = run(h.path(), &["models", "--params", "7b"], &[], None);
    assert!(stdout(&o).contains("local-small"), "{}", stdout(&o));
    let o = run(h.path(), &["models", "--tier", "frontier", "--format", "json"], &[], None);
    assert_eq!(json(&o)["target"]["tier"], "frontier");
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
    assert_eq!(v["target_model"], "qwen4-35b-a3b/base");
    assert_eq!(v["artifacts"][0]["name"], "USER.md");
    assert_eq!(v["artifacts"][0]["role"], "primary");
    assert_eq!(v["validation"]["valid"], true);
    assert_eq!(v["controls"]["reasoning"], "high");
    assert_eq!(v["controls"]["depth"], "deep");
    assert_eq!(v["reasoning"]["enforced"], false);
    assert_eq!(v["reasoning"]["native_control"]["source"], "configured");
    assert_eq!(v["usage"]["requests"], 1);
    assert_eq!(v["usage"]["total_tokens"]["kind"], "reported");
    assert_eq!(v["stop_reason"], "validated");
    assert_eq!(v["estimated_prompt_tokens"]["kind"], "estimated");
    assert!(v["estimated_prompt_tokens"]["value"].as_u64().unwrap() > 0);
    assert!(v["error"].is_null());
    // Diagnostics go to stderr, never stdout.
    assert!(stderr(&o).contains("prompt-level guidance"));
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
fn models_reports_profile_capabilities_and_checks_endpoint() {
    let h = home();
    let o = run(h.path(), &["models"], &[], None);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("Qwen4-35B-A3B"));
    assert!(out.contains("qwen4-35b-a3b/base"));
    assert!(out.contains("native reasoning control: true (configured)"));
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
fn models_list_and_external_profiles_work() {
    let h = home();
    let models = h.path().join("models");
    let profile_dir = models.join("qwen4-35b-a3b").join("house-lora");
    std::fs::create_dir_all(&profile_dir).unwrap();
    std::fs::write(
        profile_dir.join("profile.toml"),
        "schema_version = 1\nid = \"qwen4-35b-a3b/house-lora\"\nextends = \"qwen4-35b-a3b/base\"\ndisplay_name = \"House Qwen LoRA\"\nprovider_model = \"house-qwen\"\nquantization = \"GGUF Q5_K_M\"\nadapter = \"house-style-v3\"\nguidance = [\"Follow the synthetic house style.\"]\n",
    )
    .unwrap();
    let models = models.to_str().unwrap();

    let o = run(h.path(), &["models", "--list", "--format", "json"], &[("PROOMPT_MODELS_DIR", models)], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    let profiles = v["profiles"].as_array().unwrap();
    assert!(profiles.iter().any(|p| p == "qwen4-35b-a3b/base"));
    assert!(profiles.iter().any(|p| p == "inkling-2-mini/base"));
    assert!(profiles.iter().any(|p| p == "qwen4-35b-a3b/house-lora"));

    let o = run(h.path(), &["models", "--list"], &[("PROOMPT_MODELS_DIR", models)], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("qwen4-35b-a3b/base"));
    assert!(out.contains("inkling-2-mini/base"));
    assert!(out.contains("qwen4-35b-a3b/house-lora"));
    assert!(out.contains("models directory:"));
    let o = run(h.path(), &["models", "--list"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("built-in profiles only"));

    let config_dir = h.path().join("xdg").join("proompt");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(config_dir.join("config.toml"), "[target]\nprofile = \"qwen4-35b-a3b/house-lora\"\n").unwrap();
    let o = run(h.path(), &["models", "--format", "json"], &[("PROOMPT_MODELS_DIR", models)], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    let profile = &v["target"]["profile"];
    assert_eq!(profile["id"], "qwen4-35b-a3b/house-lora");
    assert_eq!(profile["display_name"], "House Qwen LoRA");
    assert_eq!(profile["provider_model"], "house-qwen");
    assert_eq!(profile["adapter"], "house-style-v3");
    assert_eq!(profile["quantization"]["value"], "GGUF Q5_K_M");
    assert_eq!(profile["context_window"]["value"], 1_048_576);
    assert_eq!(profile["guidance"], serde_json::json!(["Follow the synthetic house style."]));
}

#[test]
fn unknown_model_profile_is_a_config_error() {
    let h = home();
    let config_dir = h.path().join("xdg").join("proompt");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(config_dir.join("config.toml"), "[target]\nprofile = \"missing/base\"\n").unwrap();
    let o = run(h.path(), &["models"], &[], None);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("unknown model profile"));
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
    assert_eq!(v["files"][0]["prompt_hash"], proompt::hash::content_hash("/goal Ship the synthetic parser"));
    assert_eq!(v["prompt_hash"], v["files"][0]["prompt_hash"]);
    assert_eq!(v["files"][1]["prompt_hash"], proompt::hash::content_hash("Ship it"));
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
    assert_eq!(json(&o)["prompt_hash"], proompt::hash::content_hash("Do it."));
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
    assert!(entries[0]["prompt_hash"].as_str().unwrap().starts_with("fnv1a64:"));
    assert!(entries[1]["prompt_hash"].is_null());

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

fn doc(text: &str) -> MockResponse {
    MockResponse::ok(chat_body(text, Some((200, 50, 250))))
}

/// A Jev `/systemone` response: `good` is the "yes" probability of the positive checks, `bad` of the
/// inverted ones.
fn jev(good: f64, bad: f64, kind: &str, score: f64) -> MockResponse {
    let mut answers = serde_json::Map::new();
    for n in ["clear", "specific", "verifiable", "constrained", "self_contained"] {
        answers.insert(n.into(), serde_json::json!({"type": "noul", "noul": good}));
    }
    for n in ["contradictory", "padding"] {
        answers.insert(n.into(), serde_json::json!({"type": "noul", "noul": bad}));
    }
    answers.insert("kind".into(), serde_json::json!({"type": "choice", "choice": kind, "confidence": 0.9}));
    answers.insert("overall".into(), serde_json::json!({"type": "score", "score": score, "confidence": 0.8}));
    MockResponse::ok(
        serde_json::json!({"model": "jev-synthetic", "answers": answers, "usage": {"input_tokens": 50, "output_tokens": 0}})
            .to_string(),
    )
}

#[test]
fn bundle_writes_documents_and_goal_prompt() {
    let h = home();
    let out = h.path().join("handoff");
    let prompt =
        "/goal Build the synthetic parser. Read GOAL.md (authoritative), ARCHITECTURE.md and EXTRA-STUFF.md first.";
    let server = MockServer::start(vec![
        doc("```markdown\n# Goal\n1. Parse synthetic rows.\n```"),
        doc("<think>plan</think># Architecture\nOne module."),
        doc(""), // unusable: retried once
        doc("# Extra\nDeployment notes."),
        ok_candidate(prompt),
    ]);
    let args = [
        "bundle",
        "--input",
        "build a synthetic parser",
        "--doc",
        "EXTRA-STUFF.md=Deployment notes",
        "--output",
        out.to_str().unwrap(),
        "--format",
        "json",
    ];
    let o = run(h.path(), &args, &[("PROOMPT_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["command"], "bundle");
    assert_eq!(v["instruction_type"], "goal");
    assert_eq!(v["prompt_hash"], proompt::hash::content_hash(prompt));
    let names: Vec<&str> = v["artifacts"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["PROMPT.txt", "GOAL.md", "ARCHITECTURE.md", "EXTRA-STUFF.md"]);
    assert_eq!(v["usage"]["requests"], 5);
    assert_eq!(v["requests"][2]["valid"], false);
    assert_eq!(v["requests"][0]["purpose"], "document");
    assert_eq!(std::fs::read_to_string(out.join("GOAL.md")).unwrap(), "# Goal\n1. Parse synthetic rows.");
    assert_eq!(std::fs::read_to_string(out.join("ARCHITECTURE.md")).unwrap(), "# Architecture\nOne module.");
    assert_eq!(std::fs::read_to_string(out.join("PROMPT.txt")).unwrap(), prompt);

    let reqs = server.requests();
    let arch_user = reqs[1].json()["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(arch_user.contains("<document name=\"GOAL.md\">"), "later documents see GOAL.md");
    let prompt_user = reqs[4].json()["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(prompt_user.contains("EXTRA-STUFF.md") && prompt_user.contains("Deployment notes."));
    let prompt_system = reqs[4].json()["messages"][0]["content"].as_str().unwrap().to_string();
    assert!(prompt_system.contains("goal_document: null"));
}

#[test]
fn bundle_failure_writes_nothing() {
    let h = home();
    let out = h.path().join("handoff");
    let server = MockServer::start(vec![doc("# Goal\nX"), doc(" "), doc("")]);
    let args = ["bundle", "--input", "x", "--output", out.to_str().unwrap()];
    let o = run(h.path(), &args, &[("PROOMPT_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    assert!(!out.exists() || std::fs::read_dir(&out).unwrap().next().is_none());

    for bad in ["../GOAL.md", "PROMPT.txt", "a.exe"] {
        let o = run(h.path(), &["bundle", "--input", "x", "--doc", bad], &[], None);
        assert_eq!(o.status.code(), Some(4), "{bad}");
    }
}

#[test]
fn evaluate_gates_on_judge_quality() {
    let h = home();
    let path = h.path().join("PROMPT.txt");
    std::fs::write(&path, "/goal Ship the synthetic parser; all tests pass.\n").unwrap();
    let server = MockServer::start(vec![jev(0.9, 0.1, "goal", 3.6), jev(0.3, 0.7, "user", 1.0)]);
    let env = [("PROOMPT_JUDGE_BASE_URL", server.base_url.as_str()), ("TYPESAFE_API_KEY", SYNTHETIC_KEY)];

    let args = ["evaluate", "--type", "goal", "--path", path.to_str().unwrap(), "--format", "json"];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["command"], "evaluate");
    assert_eq!(v["prompt_hash"], proompt::hash::content_hash("/goal Ship the synthetic parser; all tests pass."));
    assert_eq!(
        v["files"][0]["prompt_hash"],
        proompt::hash::content_hash("/goal Ship the synthetic parser; all tests pass.")
    );
    let j = &v["files"][0]["judgement"];
    assert!((j["quality"].as_f64().unwrap() - 0.9).abs() < 1e-9);
    assert_eq!(j["overall"]["label"], "excellent");
    assert_eq!(j["detected_type"]["matches_declared"], true);

    let reqs = server.requests();
    assert!(reqs[0].path.ends_with("/systemone"), "{}", reqs[0].path);
    assert_eq!(reqs[0].header("authorization"), Some(format!("Bearer {SYNTHETIC_KEY}").as_str()));
    let body = reqs[0].json();
    assert_eq!(body["model"], "jev-latest");
    assert_eq!(body["state"]["instruction"], "/goal Ship the synthetic parser; all tests pass.");
    assert_eq!(body["questions"]["kind"]["type"], "choice");

    let o = run(h.path(), &["evaluate", "--type", "goal", "--input", "/goal x", "--github-annotations"], &env, None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("::error title=proompt judge::"), "{err}");
    assert!(stdout(&o).contains("FAIL"));
    assert!(!stdout(&o).contains(SYNTHETIC_KEY) && !err.contains(SYNTHETIC_KEY));
}

#[test]
fn evaluate_refuses_remote_judge_and_rejects_malformed_answers() {
    let h = home();
    // Default endpoint is the TypeSafe cloud API: refused without opt-in, before any network access.
    let o = run(h.path(), &["evaluate", "--input", "x"], &[("TYPESAFE_API_KEY", SYNTHETIC_KEY)], None);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("judge.allow_remote"), "{}", stderr(&o));
    let cfg = h.path().join("c.toml");
    std::fs::write(&cfg, "[judge]\nallow_remote = true\n").unwrap();
    let o = run(h.path(), &["evaluate", "--config", cfg.to_str().unwrap(), "--input", "x"], &[], None);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("TYPESAFE_API_KEY is not set"));
    std::fs::write(&cfg, "[judge]\napi_key = \"k\"\n").unwrap();
    let o = run(h.path(), &["config", "--config", cfg.to_str().unwrap(), "show"], &[], None);
    assert_eq!(o.status.code(), Some(3));

    let server = MockServer::start(vec![MockResponse::ok("{\"answers\": {}}")]);
    let o = run(h.path(), &["evaluate", "--input", "x"], &[("PROOMPT_JUDGE_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
}

#[test]
fn generate_judge_refine_addresses_findings() {
    let h = home();
    // Refine: generate + self-review (2 requests), then one judge-driven round (3rd request).
    let gen = MockServer::start(vec![
        ok_candidate("Do the task."),
        ok_candidate("Do the task."),
        ok_candidate("Parse rows; report invalid line numbers."),
    ]);
    let judge = MockServer::start(vec![jev(0.3, 0.2, "natural", 1.0), jev(0.9, 0.1, "natural", 3.0)]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let args = [
        "generate",
        "--input",
        "parse rows",
        "--judge",
        "--strategy",
        "refine",
        "--max-iterations",
        "3",
        "--format",
        "json",
    ];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["artifacts"][0]["content"], "Parse rows; report invalid line numbers.");
    assert!(v["judgement"]["quality"].as_f64().unwrap() > 0.8);
    assert_eq!(v["usage"]["requests"], 3);
    let second = gen.requests()[2].json()["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(second.contains("<review_findings>") && second.contains("acceptance criteria"), "{second}");

    // A judge outage never discards the generated prompt.
    let gen = MockServer::start(vec![ok_candidate("Do the task.")]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", "http://127.0.0.1:9/v1")];
    let o = run(h.path(), &["generate", "--input", "x", "--judge"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("judge failed"));
}

#[test]
fn yaml_and_json_config_files_with_cli_precedence() {
    let h = home();
    let yaml = h.path().join("proompt.yaml");
    std::fs::write(&yaml, "optimization:\n  verbosity: minimal\nlimits:\n  max_prompt_chars: 120\n").unwrap();
    let json_cfg = h.path().join("proompt.json");
    std::fs::write(&json_cfg, r#"{"optimization": {"verbosity": "detailed"}, "limits": {"max_prompt_chars": 90}}"#)
        .unwrap();
    for (path, verbosity, chars) in [(&yaml, "minimal", 120), (&json_cfg, "detailed", 90)] {
        let o = run(h.path(), &["config", "show", "--format", "json", "--config", path.to_str().unwrap()], &[], None);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let v = json(&o);
        assert_eq!(v["optimization"]["verbosity"], verbosity);
        assert_eq!(v["limits"]["max_prompt_chars"], chars);
    }
    // Command-line options override the file.
    let long = "x".repeat(100);
    let o = run(h.path(), &["validate", "--config", yaml.to_str().unwrap(), "--input", &long], &[], None);
    assert_eq!(o.status.code(), Some(0));
    let args = ["validate", "--config", yaml.to_str().unwrap(), "--max-prompt-chars", "50", "--input", &long];
    assert_eq!(run(h.path(), &args, &[], None).status.code(), Some(6));
    std::fs::write(&yaml, "provider:\n  api_key: synthetic\n").unwrap();
    let o = run(h.path(), &["config", "show", "--config", yaml.to_str().unwrap()], &[], None);
    assert_eq!(o.status.code(), Some(3));
}

fn refine_args<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut v = vec!["generate", "--input", "parse rows", "--judge", "--strategy", "refine", "--format", "json"];
    v.extend_from_slice(extra);
    v
}

#[test]
fn judge_refinement_keeps_the_first_prompt_when_it_cannot_improve() {
    let h = home();
    let run_case = |gen: Vec<MockResponse>, judge: Vec<MockResponse>, extra: &[&str]| {
        let gen = MockServer::start(gen);
        let judge = MockServer::start(judge);
        let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
        let o = run(h.path(), &refine_args(extra), &env, None);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let v = json(&o);
        assert_eq!(v["artifacts"][0]["content"], "Do the task.");
        v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let first = || vec![ok_candidate("Do the task."), ok_candidate("Do the task.")];
    let weak = || jev(0.3, 0.2, "natural", 1.0);
    let has = |w: &[String], s: &str| assert!(w.iter().any(|x| x.contains(s)), "{s}: {w:?}");

    let two = |p: &str| vec![ok_candidate(p), ok_candidate(p)];
    let gen = |round: Vec<MockResponse>| first().into_iter().chain(round).collect::<Vec<_>>();
    has(
        &run_case(gen(two("Do the other task.")), vec![weak(), jev(0.2, 0.2, "natural", 1.0)], &[]),
        "improvement round 1 did not raise the judge quality",
    );
    let w = run_case(gen(two("Do the other task.")), vec![weak(), MockResponse::ok("{}")], &[]);
    has(&w, "judge failed");
    has(&w, "improvement round 1 did not raise");
    has(&run_case(gen(vec![MockResponse::ok("garbage")]), vec![weak()], &[]), "round 1 produced no valid instruction");
}

#[test]
fn markdown_and_text_reports_cover_all_sections() {
    let h = home();
    let out = h.path().join("out");
    let hist = h.path().join("hist");
    let with_assumption = serde_json::json!({
        "prompt": "/goal Ship the synthetic parser", "goal_document": null, "context_document": null,
        "assumptions": ["synthetic assumption"]
    });
    let reply = || MockResponse::ok(chat_body(&with_assumption.to_string(), Some((100, 20, 120))));
    let gen = MockServer::start(vec![reply(), reply()]);
    // Weak first judgement with no iterations left: kept with a warning.
    let judge = MockServer::start(vec![jev(0.3, 0.1, "goal", 1.0), jev(0.5, 0.1, "goal", 2.0)]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let args = [
        "generate",
        "--type",
        "goal",
        "--input",
        "ship",
        "--judge",
        "--strategy",
        "refine",
        "--output",
        out.to_str().unwrap(),
        "--history",
        hist.to_str().unwrap(),
        "--format",
        "markdown",
    ];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let md = stdout(&o);
    for section in ["# Proompt result", "## PROMPT.txt", "## Validation", "## Judgement", "## Usage", "## Warnings"] {
        assert!(md.contains(section), "{section} missing:\n{md}");
    }
    for section in ["## Assumptions", "## History", "## Written files"] {
        assert!(md.contains(section), "{section} missing:\n{md}");
    }

    // evaluate --path in markdown, and the uncertain-answer annotation in text mode.
    let path = h.path().join("p.txt");
    std::fs::write(&path, "/goal x").unwrap();
    let args = ["evaluate", "--type", "goal", "--path", path.to_str().unwrap(), "--format", "markdown"];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    let md = stdout(&o);
    assert!(md.contains("## Files") && md.contains("quality"), "{md}");
    let args = ["evaluate", "--min-quality", "0", "--input", "/goal x", "--type", "goal", "--github-annotations"];
    let o = run(h.path(), &args, &[("PROOMPT_JUDGE_BASE_URL", &closed_port_url())], None);
    assert_eq!(o.status.code(), Some(5));
}

#[test]
fn evaluate_flags_uncertain_answers_for_review() {
    let h = home();
    let judge = MockServer::start(vec![jev(0.55, 0.1, "goal", 3.0)]);
    let args = ["evaluate", "--min-quality", "0", "--type", "goal", "--input", "/goal x", "--github-annotations"];
    let o = run(h.path(), &args, &[("PROOMPT_JUDGE_BASE_URL", &judge.base_url)], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("::warning title=proompt judge::low-confidence"), "{}", stderr(&o));
    assert!(stdout(&o).contains("uncertain (review manually)"));
}

#[test]
fn bundle_budget_prompt_failure_and_judge() {
    let h = home();
    // Documents use the whole budget: the prompt cannot be generated.
    let server = MockServer::start(vec![doc("# Goal\nX"), doc("# Arch\nY")]);
    let args = ["bundle", "--input", "x", "--total-token-budget", "500", "--format", "json"];
    let o = run(h.path(), &args, &[("PROOMPT_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(7), "{}", stderr(&o));
    assert_eq!(json(&o)["stop_reason"], "budget_exhausted");

    // A provider failure while writing a document stops the bundle.
    let server = MockServer::start(vec![MockResponse::status(503, "{}")]);
    let o = run(h.path(), &["bundle", "--input", "x"], &[("PROOMPT_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));

    // Invalid prompt: no artifacts are reported or written.
    let long = format!("/goal {}", "x".repeat(600));
    let server = MockServer::start(vec![doc("# Goal\nX"), doc("# Arch\nY"), ok_candidate(&long), ok_candidate(&long)]);
    let o =
        run(h.path(), &["bundle", "--input", "x", "--format", "json"], &[("PROOMPT_BASE_URL", &server.base_url)], None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    assert!(json(&o)["artifacts"].as_array().unwrap().is_empty());

    // A prompt that ignores the documents is kept with a warning, and --judge scores it.
    let server = MockServer::start(vec![doc("# Goal\nX"), ok_candidate("/goal Do it.")]);
    let judge = MockServer::start(vec![jev(0.9, 0.1, "goal", 3.0)]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let args = ["bundle", "--input", "x", "--no-architecture", "--judge", "--format", "json"];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert!(v["warnings"].to_string().contains("PROMPT.txt does not mention GOAL.md"), "{v}");
    assert!(v["judgement"]["quality"].as_f64().is_some());
}

#[test]
fn history_list_last_show_json_and_missing_entries() {
    let h = home();
    let hist = h.path().join("history");
    let env = [("PROOMPT_HISTORY_DIR", hist.to_str().unwrap())];
    for i in 0..2 {
        let server = MockServer::start(vec![ok_candidate(&format!("Prompt {i}."))]);
        let env = [env[0], ("PROOMPT_BASE_URL", server.base_url.as_str())];
        assert_eq!(run(h.path(), &["generate", "--input", "x"], &env, None).status.code(), Some(0));
    }
    let o = run(h.path(), &["history", "list", "--last", "1", "--format", "json"], &env, None);
    let entries = json(&o)["entries"].as_array().unwrap().clone();
    assert_eq!(entries.len(), 1);
    let o = run(h.path(), &["history", "list"], &env, None);
    assert!(stdout(&o).contains("valid"), "{}", stdout(&o));
    let id = entries[0]["id"].as_str().unwrap();
    let o = run(h.path(), &["history", "show", id, "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["id"], id);
    assert_eq!(v["report"]["artifacts"][0]["content"], "Prompt 1.");
    let o = run(h.path(), &["history", "show", "20990101T000000Z-0000"], &env, None);
    assert_eq!(o.status.code(), Some(4));
}

#[test]
fn config_path_and_init_in_json() {
    let h = home();
    let o = run(h.path(), &["config", "path", "--format", "json"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json(&o)["exists"], false);
    let o = run(h.path(), &["config", "init", "--format", "json"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json(&o)["created"], true);
}

#[test]
fn reflect_runs_rounds_until_quality_stops_improving() {
    let h = home();
    let gen = MockServer::start(vec![
        ok_candidate("Do the task."),
        ok_candidate("Do the task well."),
        ok_candidate("Do the task well, then stop."),
    ]);
    let judge = MockServer::start(vec![
        jev(0.3, 0.2, "natural", 1.0),
        jev(0.45, 0.1, "natural", 2.0),
        jev(0.4, 0.1, "natural", 2.0),
    ]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let args = ["generate", "--input", "parse rows", "--judge", "--strategy", "reflect", "--rounds", "4"];
    let o = run(h.path(), &[&args[..], &["--max-iterations", "1", "--format", "json"]].concat(), &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["artifacts"][0]["content"], "Do the task well.");
    let search = v["search"].as_array().unwrap();
    assert_eq!(search.len(), 3);
    assert_eq!(search[1]["stage"], "round");
    assert_eq!(search[1]["selected"], true);
    assert_eq!(v["reported_models"], serde_json::json!(["synthetic-model"]));
    assert!(v["prompt_hash"].as_str().unwrap().starts_with("fnv1a64:"));
    let round = &gen.requests()[1].json()["messages"][1]["content"];
    assert!(
        round.as_str().unwrap().contains("<previous_instruction>\nDo the task.\n</previous_instruction>"),
        "{round}"
    );

    let md = MockServer::start(vec![ok_candidate("Do the task.")]);
    let mj = MockServer::start(vec![jev(0.9, 0.0, "natural", 3.0)]);
    let env = [("PROOMPT_BASE_URL", md.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", mj.base_url.as_str())];
    let o = run(h.path(), &[&args[..], &["--max-iterations", "1", "--format", "markdown"]].concat(), &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let text = stdout(&o);
    assert!(
        text.contains("## Search") && text.contains("candidate 1: valid, quality") && text.contains("[selected]"),
        "{text}"
    );
    assert!(text.contains("- hash: fnv1a64:"), "{text}");
}

#[test]
fn candidates_keep_the_highest_judged_style() {
    let h = home();
    let gen = MockServer::start(vec![
        ok_candidate("Do the task."),
        MockResponse::ok("garbage"),
        ok_candidate("Parse the rows into records."),
    ]);
    let judge = MockServer::start(vec![jev(0.4, 0.2, "natural", 1.0), jev(0.8, 0.1, "natural", 2.0)]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let args = ["generate", "--input", "parse rows", "--judge", "--candidates", "3", "--max-iterations", "1"];
    let o = run(h.path(), &[&args[..], &["--format", "json"]].concat(), &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["artifacts"][0]["content"], "Parse the rows into records.");
    let search = v["search"].as_array().unwrap();
    assert_eq!(search.iter().map(|a| a["valid"].as_bool().unwrap()).collect::<Vec<_>>(), [true, false, true]);
    assert_eq!(search[2]["selected"], true);
    assert!(search[1]["variant"].is_string());
    let system = gen.requests()[2].json()["messages"][0]["content"].as_str().unwrap().to_string();
    assert!(system.contains("- Style: "), "{system}");

    let o = run(h.path(), &["generate", "--input", "x", "--candidates", "2"], &[], None);
    assert_eq!(o.status.code(), Some(2));
    let o = run(h.path(), &["generate", "--input", "x", "--strategy", "reflect"], &[], None);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("requires --judge"));
    for extra in [&["--strategy", "reflect", "--judge"][..], &["--rounds", "2"][..]] {
        let o = run(h.path(), &[&["bundle", "--input", "x"][..], extra].concat(), &[], None);
        assert_eq!(o.status.code(), Some(3), "{extra:?} {}", stderr(&o));
    }
}

#[test]
fn dry_run_estimates_without_sending() {
    let h = home();
    let server = MockServer::start(vec![]);
    let judge = MockServer::start(vec![]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let o = run(
        h.path(),
        &["generate", "--input", "parse rows", "--dry-run", "--preset", "light", "--format", "json"],
        &env,
        None,
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["estimate"]["optimization_runs"], 1);
    assert_eq!(v["estimate"]["max_requests"], 1);
    assert_eq!(v["estimate"]["judge_requests"], 0);
    assert_eq!(v["controls"]["strategy"], "single");
    assert!(v["estimate"]["worst_case_tokens"].as_u64().unwrap() <= 4000);

    let args = ["generate", "--input", "x", "--dry-run", "--judge", "--candidates", "2", "--strategy", "reflect"];
    let o = run(h.path(), &[&args[..], &["--rounds", "2", "--format", "json"]].concat(), &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["estimate"]["optimization_runs"], 4);
    assert_eq!(v["estimate"]["judge_requests"], 4);

    let o = run(h.path(), &["bundle", "--input", "x", "--dry-run", "--judge", "--doc", "REPO.md"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.starts_with("dry run: no request was sent"), "{text}");
    assert!(text.contains("judge requests: 1"), "{text}");
    let o = run(h.path(), &["bundle", "--input", "x", "--dry-run", "--format", "markdown"], &env, None);
    assert!(stdout(&o).contains("## Estimate"));
    assert!(server.requests().is_empty() && judge.requests().is_empty());
}

#[test]
fn cache_replays_identical_requests_and_seed_is_sent() {
    let h = home();
    let cache = h.path().join("cache");
    let server = MockServer::start(vec![ok_candidate("Parse the rows.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let cache_arg = cache.to_str().unwrap();
    let args = ["generate", "--input", "parse rows", "--seed", "7", "--cache", cache_arg, "--format", "json"];
    for _ in 0..2 {
        let o = run(h.path(), &args, &env, None);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(json(&o)["artifacts"][0]["content"], "Parse the rows.");
    }
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1, "second run must be served from the cache");
    assert_eq!(reqs[0].json()["seed"], 7);
    let o = run(h.path(), &args, &env, None);
    assert_eq!(json(&o)["seed"], 7);
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);

    // A different request misses the cache and reaches the (now exhausted) server.
    let o = run(h.path(), &["generate", "--input", "other", "--cache", cache_arg], &env, None);
    assert_eq!(o.status.code(), Some(5));
    // A corrupt entry is a miss, not an error.
    for e in std::fs::read_dir(&cache).unwrap() {
        std::fs::write(e.unwrap().path(), "not json").unwrap();
    }
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(5));
}

const BENCH_SUITE: &str = r#"# synthetic
{"id":"goal-a","type":"goal","input":"Migrate config to TOML","assertions":[{"type":"contains","value":"toml"},{"type":"judge-min-quality","value":0.5}]}
{"id":"user-b","type":"user","mode":"optimize","input":"please summarize","assertions":[{"type":"contains","value":"bullet"}]}
"#;

#[test]
fn bench_scores_cases_writes_reports_and_compares_with_a_baseline() {
    let h = home();
    let suite = h.path().join("suite.jsonl");
    std::fs::write(&suite, BENCH_SUITE).unwrap();
    let report = h.path().join("bench.json");
    let junit = h.path().join("junit.xml");
    let (s, r, j) = (suite.to_str().unwrap(), report.to_str().unwrap(), junit.to_str().unwrap());

    let server =
        MockServer::start(vec![ok_candidate("/goal Migrate the config to TOML."), ok_candidate("Summarize the text.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let args = ["bench", "--suite", s, "--report", r, "--junit", j, "--github-annotations", "--seed", "3"];
    let o = run(h.path(), &[&args[..], &["--format", "json"]].concat(), &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["command"], "bench");
    assert_eq!(v["status"], "passed");
    assert_eq!(v["summary"]["runs"], 2);
    assert_eq!(v["summary"]["pass_rate"], 0.5);
    assert_eq!(v["reported_models"], serde_json::json!(["synthetic-model"]));
    assert_eq!(v["runs"][0]["assertions"][1]["status"], "skipped");
    assert_eq!(v["runs"][1]["passed"], false);
    assert_eq!(std::fs::read_to_string(&report).unwrap(), stdout(&o));
    let xml = std::fs::read_to_string(&junit).unwrap();
    assert!(xml.contains("failures=\"1\"") && xml.contains("name=\"user-b#1\""), "{xml}");
    assert!(
        stderr(&o).contains("::warning title=proompt bench user-b#1::failed: contains \"bullet\""),
        "{}",
        stderr(&o)
    );
    assert_eq!(server.requests()[0].json()["seed"], 3);

    // Both cases now fail: the regression gate trips and the model drift is reported.
    let server = MockServer::start(vec![ok_candidate("/goal Migrate the config."), ok_candidate("Summarize.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let args =
        ["bench", "--suite", s, "--baseline", r, "--max-drop", "0.1", "--fail-under", "0.4", "--github-annotations"];
    let o = run(h.path(), &[&args[..], &["--model", "other-gen"]].concat(), &env, None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    let text = stdout(&o);
    for want in [
        "regressed: goal-a",
        "model drift: generator model",
        "gate failed: pass rate dropped by 0.500",
        "status: failed",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    assert!(stderr(&o).contains("::error title=proompt bench gate::case pass rate 0.000 is below --fail-under 0.400"));
    assert!(stderr(&o).contains("warning: model drift since the baseline"));

    // The budget cap stops the benchmark before the second run.
    let server = MockServer::start(vec![ok_candidate("/goal Migrate the config to TOML.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["bench", "--suite", s, "--max-total-tokens", "1", "--format", "markdown"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let md = stdout(&o);
    assert!(md.contains("| goal-a#1 | goal | pass |") && md.contains("stopped after 1 run(s)"), "{md}");
}

#[test]
fn bench_runs_can_be_recorded_in_history() {
    let h = home();
    let suite = h.path().join("suite.jsonl");
    std::fs::write(&suite, BENCH_SUITE).unwrap();
    let history = h.path().join("history");
    let (s, hist) = (suite.to_str().unwrap(), history.to_str().unwrap());

    let server =
        MockServer::start(vec![ok_candidate("/goal Migrate the config to TOML."), ok_candidate("Summarize the text.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let o = run(h.path(), &["bench", "--suite", s, "--history", hist, "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    let entry = v["history_entry"].as_str().expect("history entry").to_string();
    assert!(entry.starts_with(hist), "{entry}");

    let o = run(h.path(), &["history", "--history", hist, "list", "--format", "json"], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let list = json(&o);
    let entries = list["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["command"], "bench");
    assert_eq!(entries[0]["status"], "passed");
    assert_eq!(entries[0]["instruction_type"], serde_json::Value::Null);
    assert!(entries[0]["preview"].as_str().unwrap().contains("pass rate 0.500"));

    let id = entries[0]["id"].as_str().unwrap();
    let o = run(h.path(), &["history", "--history", hist, "show", id], &[], None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("command: bench") && text.contains("pass rate: 0.500"), "{text}");

    // --no-history wins over a configured directory.
    let skip = h.path().join("skipped-history");
    let skip_s = skip.to_str().unwrap();
    let server = MockServer::start(vec![ok_candidate("/goal Migrate the config to TOML."), ok_candidate("Summary.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str()), ("PROOMPT_HISTORY_DIR", skip_s)];
    let o = run(h.path(), &["bench", "--suite", s, "--no-history", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json(&o)["history_entry"], serde_json::Value::Null);
    assert!(!skip.exists());
}

#[test]
fn bench_with_judge_checks_quality_and_rejects_bad_input() {
    let h = home();
    let suite = h.path().join("suite.jsonl");
    std::fs::write(&suite, BENCH_SUITE.lines().take(2).collect::<Vec<_>>().join("\n")).unwrap();
    let s = suite.to_str().unwrap();
    let gen = MockServer::start(vec![
        ok_candidate("/goal Migrate the config to TOML."),
        ok_candidate("/goal Migrate the config to TOML."),
    ]);
    let judge = MockServer::start(vec![jev(0.9, 0.0, "goal", 3.0), jev(0.2, 0.9, "goal", 1.0)]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let o = run(h.path(), &["bench", "--suite", s, "--judge", "--repeats", "2", "--format", "json"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["runs"][0]["passed"], true);
    assert_eq!(v["runs"][1]["passed"], false);
    assert_eq!(v["runs"][1]["assertions"][1]["status"], "failed");
    assert!(v["summary"]["mean_quality"].as_f64().is_some());

    let o = run(
        h.path(),
        &["bench", "--dry-run", "--judge", "--candidates", "2", "--max-cases", "1", "--format", "json"],
        &env,
        None,
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["status"], "dry-run");
    assert_eq!(v["suite"]["name"], "builtin:default");
    assert_eq!(v["estimate"]["judge_requests"], 2);

    let bad = h.path().join("bad.jsonl");
    std::fs::write(&bad, "{\"id\":\"x\"}").unwrap();
    let o = run(h.path(), &["bench", "--suite", bad.to_str().unwrap()], &[], None);
    assert_eq!(o.status.code(), Some(4));
    assert!(stderr(&o).contains("bad.jsonl:1: invalid case"));
    let o = run(h.path(), &["bench", "--strategy", "reflect", "--dry-run"], &[], None);
    assert_eq!(o.status.code(), Some(3));
    let o = run(h.path(), &["bench", "--dry-run", "--baseline", bad.to_str().unwrap()], &[], None);
    assert_eq!(o.status.code(), Some(4));
}

fn pair(choice: &str, confidence: f64) -> MockResponse {
    MockResponse::ok(
        serde_json::json!({"model": "jev-synthetic", "answers": {"better": {"type": "choice", "choice": choice, "confidence": confidence}}})
            .to_string(),
    )
}

#[test]
fn compare_reports_consistent_preferences_and_gates_regressions() {
    let h = home();
    let a = h.path().join("a.txt");
    let b = h.path().join("b.txt");
    std::fs::write(&a, "Summarize the notes in five bullets.\n").unwrap();
    std::fs::write(&b, "Summarize the notes.\n").unwrap();
    let (pa, pb) = (a.to_str().unwrap(), b.to_str().unwrap());
    let case = |answers: Vec<MockResponse>, extra: &[&str]| {
        let judge = MockServer::start(answers);
        let env = [("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
        let o = run(h.path(), &[&["compare", pa, pb][..], extra].concat(), &env, None);
        let states: Vec<String> =
            judge.requests().iter().map(|r| r.json()["state"]["first_instruction"].to_string()).collect();
        (o, states)
    };

    // Baseline preferred in both orders: a regression.
    let (o, states) =
        case(vec![pair("first", 0.9), pair("second", 0.7)], &["--fail-on-regression", "--format", "json"]);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(
        (v["verdict"].as_str(), v["regression"].as_bool(), v["status"].as_str()),
        (Some("baseline"), Some(true), Some("failed"))
    );
    assert_eq!(v["pairwise"]["confidence"], 0.8);
    assert_eq!(states, ["\"Summarize the notes in five bullets.\"", "\"Summarize the notes.\""]);

    // Order-dependent answer: inconsistent, not a regression.
    let (o, _) = case(vec![pair("first", 0.6), pair("first", 0.6)], &["--fail-on-regression"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("verdict: inconsistent (the answer depends on the order"), "{text}");
    assert!(
        text.contains("baseline shown first: baseline (0.60)")
            && text.contains("candidate shown first: candidate (0.60)")
    );

    let (o, _) = case(vec![pair("tie", 0.8), pair("tie", 0.8)], &[]);
    assert!(stdout(&o).contains("verdict: tie\n"));
    let (o, _) = case(vec![pair("nope", 0.8)], &[]);
    assert_eq!(o.status.code(), Some(5));
}

#[test]
fn calibrate_reports_agreement_with_labels() {
    let h = home();
    let labels = h.path().join("labels.jsonl");
    std::fs::write(
        &labels,
        "{\"id\":\"g\",\"type\":\"natural\",\"prompt\":\"Summarize the notes in five bullets.\",\"label\":\"good\"}\n\
         {\"type\":\"natural\",\"prompt\":\"Do stuff.\",\"label\":\"bad\"}\n",
    )
    .unwrap();
    let l = labels.to_str().unwrap();
    let judge = MockServer::start(vec![jev(0.9, 0.0, "natural", 3.0), jev(0.2, 0.9, "natural", 1.0)]);
    let env = [("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let o = run(h.path(), &["calibrate", "--labels", l, "--format", "json", "-v"], &env, None);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!(v["metrics"]["accuracy"], 1.0);
    assert_eq!(v["metrics"]["kappa"], 1.0);
    assert_eq!(v["metrics"]["auc"], 1.0);
    assert_eq!(v["samples"][1]["id"], "line-2");
    assert!(stderr(&o).contains("g: Good quality"));

    let judge = MockServer::start(vec![jev(0.9, 0.0, "natural", 3.0), jev(0.2, 0.9, "natural", 1.0)]);
    let env = [("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let o = run(h.path(), &["calibrate", "--labels", l, "--min-quality", "0.5"], &env, None);
    assert!(stdout(&o).contains("samples: 2 (1 good, 1 bad)"), "{}", stdout(&o));
    let o = run(h.path(), &["calibrate", "--labels", h.path().join("none").to_str().unwrap()], &[], None);
    assert_eq!(o.status.code(), Some(4));
}

#[test]
fn batch_runs_items_and_reports_each_result() {
    let h = home();
    let items = "# synthetic\n\
        {\"id\":\"ok\",\"args\":[\"validate\",\"--type\",\"user\",\"--input\",\"Summarize the notes.\"]}\n\
        {\"id\":\"bad\",\"args\":[\"validate\",\"--type\",\"goal\",\"--input\",\"no goal prefix\"]}\n\
        {\"id\":\"fmt\",\"args\":[\"validate\",\"--format\",\"text\"]}\n\
        {\"id\":\"nested\",\"args\":[\"batch\"]}\n\
        {\"id\":\"empty\",\"args\":[]}\n\
        not json\n";
    let o = run(h.path(), &["batch"], &[], Some(items));
    assert_eq!(o.status.code(), Some(6), "exit code of the first failing item: {}", stderr(&o));
    let lines: Vec<serde_json::Value> = stdout(&o).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[0]["id"], "ok");
    assert_eq!(lines[0]["exit_code"], 0);
    assert_eq!(lines[0]["report"]["command"], "validate");
    assert_eq!(lines[1]["exit_code"], 6);
    assert_eq!(lines[1]["report"]["validation"]["valid"], false);
    for (i, want) in [(2, "--format"), (3, "cannot run batch"), (4, "must not be empty"), (5, "invalid batch item")] {
        assert_eq!(lines[i]["exit_code"], 4);
        assert!(lines[i]["stderr"].as_str().unwrap().contains(want), "{want}: {}", lines[i]);
    }
    assert_eq!(lines[5]["line"], 7);

    let file = h.path().join("items.jsonl");
    std::fs::write(&file, "{\"id\":\"bad\",\"args\":[\"validate\",\"--type\",\"goal\",\"--input\",\"x\"]}\n").unwrap();
    let cfg = h.path().join("cfg.toml");
    std::fs::write(&cfg, "").unwrap();
    let o = run(h.path(), &["--config", cfg.to_str().unwrap(), "batch", "--input", file.to_str().unwrap()], &[], None);
    assert_eq!(o.status.code(), Some(6));
    let o = run(h.path(), &["batch"], &[], Some("# nothing\n"));
    assert_eq!(o.status.code(), Some(4));
}

#[test]
fn batch_refuses_nesting_and_forwards_global_flags() {
    let h = home();
    // A leading global flag must not hide the batch subcommand.
    let o = run(h.path(), &["batch"], &[], Some("{\"id\":\"n\",\"args\":[\"-q\",\"batch\"]}\n"));
    assert_eq!(o.status.code(), Some(4));
    assert!(stdout(&o).contains("cannot run batch"), "{}", stdout(&o));
    // Children carry a marker, so batch refuses to run inside a batch item.
    let o = run(h.path(), &["batch"], &[("PROOMPT_IN_BATCH", "1")], Some("{\"id\":\"m\",\"args\":[\"models\"]}\n"));
    assert_eq!(o.status.code(), Some(4));
    assert!(stderr(&o).contains("inside a batch item"), "{}", stderr(&o));

    // --model is forwarded unless the item sets its own.
    let server = MockServer::start(vec![ok_candidate("Parse the rows."), ok_candidate("Parse the rows.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let items = "{\"id\":\"a\",\"args\":[\"generate\",\"--input\",\"parse rows\"]}\n\
        {\"id\":\"b\",\"args\":[\"--model\",\"own-gen\",\"-v\",\"generate\",\"--input\",\"parse rows\"]}\n";
    let o = run(h.path(), &["--model", "parent-gen", "-q", "batch"], &env, Some(items));
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let models: Vec<_> = server.requests().iter().map(|r| r.json()["model"].as_str().unwrap().to_owned()).collect();
    assert_eq!(models, ["parent-gen", "own-gen"]);
}

#[test]
fn cache_never_stores_unparseable_responses() {
    let h = home();
    let cache = h.path().join("cache");
    let server = MockServer::start(vec![MockResponse::ok("garbage"), ok_candidate("Parse the rows.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let args = ["generate", "--input", "parse rows", "--max-iterations", "1", "--cache", cache.to_str().unwrap()];
    assert_eq!(run(h.path(), &args, &env, None).status.code(), Some(5));
    assert!(!cache.exists() || std::fs::read_dir(&cache).unwrap().count() == 0, "a malformed reply is not cached");
    for _ in 0..2 {
        assert_eq!(run(h.path(), &args, &env, None).status.code(), Some(0));
    }
    assert_eq!(server.requests().len(), 2, "the good reply is cached and replayed");
}

#[test]
fn bench_repeats_are_sampled_separately_under_the_cache() {
    let h = home();
    let suite = h.path().join("suite.jsonl");
    std::fs::write(&suite, BENCH_SUITE.lines().nth(2).unwrap()).unwrap();
    let cache = h.path().join("cache");
    let server = MockServer::start(vec![ok_candidate("Summarize in bullet points."), ok_candidate("Summarize.")]);
    let env = [("PROOMPT_BASE_URL", server.base_url.as_str())];
    let args = [
        "bench",
        "--suite",
        suite.to_str().unwrap(),
        "--repeats",
        "2",
        "--cache",
        cache.to_str().unwrap(),
        "--fail-under",
        "0.9",
    ];
    for _ in 0..2 {
        let o = run(h.path(), &[&args[..], &["--format", "json"]].concat(), &env, None);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let v = json(&o);
        assert_eq!((v["runs"][0]["passed"].as_bool(), v["runs"][1]["passed"].as_bool()), (Some(true), Some(false)));
        // One pass and one fail tie, so the case passes even though half the runs failed.
        assert_eq!(v["summary"]["pass_rate"], 0.5);
        assert_eq!(v["summary"]["case_pass_rate"], 1.0);
        assert_eq!(v["summary"]["case_passes"], 1);
        assert!(v["summary"]["pass_rate_ci_low"].as_f64().unwrap() < 0.5);
        assert!(v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("below 30 cases")));
    }
    assert_eq!(server.requests().len(), 2, "one request per repeat, then both replayed from the cache");
}

#[test]
fn bench_gates_fail_on_judge_outage_and_partial_runs() {
    let h = home();
    let suite = h.path().join("suite.jsonl");
    std::fs::write(&suite, BENCH_SUITE).unwrap();
    let s = suite.to_str().unwrap();

    // The judge is enabled but down: the quality floor fails instead of being skipped.
    let gen = MockServer::start(vec![ok_candidate("/goal Migrate the config to TOML.")]);
    let judge = MockServer::start(vec![]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
    let o = run(h.path(), &["bench", "--suite", s, "--judge", "--max-cases", "1", "--format", "json"], &env, None);
    let v = json(&o);
    assert_eq!(v["runs"][0]["assertions"][1]["status"], "failed", "{v}");
    assert_eq!(v["runs"][0]["assertions"][1]["detail"], "the judge returned no score");
    assert_eq!(v["runs"][0]["passed"], false);

    // --max-cases changes the suite hash, and a budget stop fails any gate.
    let full = json(&run(h.path(), &["bench", "--suite", s, "--dry-run", "--format", "json"], &[], None));
    assert_ne!(full["suite"]["hash"], v["suite"]["hash"]);
    let gen = MockServer::start(vec![ok_candidate("/goal Migrate the config to TOML.")]);
    let env = [("PROOMPT_BASE_URL", gen.base_url.as_str())];
    let args = ["bench", "--suite", s, "--max-total-tokens", "1", "--fail-under", "0", "--format", "json"];
    let o = run(h.path(), &args, &env, None);
    assert_eq!(o.status.code(), Some(6), "{}", stderr(&o));
    let v = json(&o);
    assert_eq!((v["incomplete"].as_bool(), v["status"].as_str()), (Some(true), Some("failed")));
    assert!(v["gate_failures"][0].as_str().unwrap().contains("stopped early"));
}

#[test]
fn search_stops_on_budget_failures_and_missing_judgements() {
    let h = home();
    let big = || MockResponse::ok(chat_body(&candidate("Do the task."), Some((4900, 90, 4990))));
    let judged = |gen: &MockServer, judge: &MockServer, extra: &[&str]| {
        let env = [("PROOMPT_BASE_URL", gen.base_url.as_str()), ("PROOMPT_JUDGE_BASE_URL", judge.base_url.as_str())];
        let args = ["generate", "--input", "parse rows", "--judge", "--max-iterations", "1", "--format", "json"];
        run(h.path(), &[&args[..], extra].concat(), &env, None)
    };
    let budget = ["--total-token-budget", "5000"];

    // The first candidate spends the shared budget: no further candidates or rounds are attempted.
    for (extra, warning) in [
        (&["--candidates", "3"][..], "token budget exhausted; stopped after 1 candidate(s)"),
        (&["--strategy", "reflect", "--rounds", "2"][..], "judge findings were not addressed"),
    ] {
        let (gen, judge) = (MockServer::start(vec![big()]), MockServer::start(vec![jev(0.3, 0.2, "natural", 1.0)]));
        let o = judged(&gen, &judge, &[extra, &budget[..]].concat());
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let v = json(&o);
        assert!(v["warnings"].to_string().contains(warning), "{extra:?}: {}", v["warnings"]);
        assert_eq!(gen.requests().len(), 1);
    }

    // An invalid first candidate is replaced; a later, lower-quality candidate does not displace the best.
    let gen = MockServer::start(vec![ok_candidate(""), ok_candidate("First valid."), ok_candidate("Second.")]);
    let judge = MockServer::start(vec![jev(0.8, 0.1, "natural", 2.0), jev(0.4, 0.2, "natural", 1.0)]);
    let o = judged(&gen, &judge, &["--candidates", "3"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json(&o)["artifacts"][0]["content"], "First valid.");

    // A failing judge leaves nothing to improve on.
    let (gen, judge) = (MockServer::start(vec![ok_candidate("Do the task.")]), MockServer::start(vec![]));
    let o = judged(&gen, &judge, &["--strategy", "reflect", "--rounds", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let w = json(&o)["warnings"].to_string();
    assert!(w.contains("judge failed") && w.contains("improvement rounds skipped"), "{w}");

    // Provider failures are not retried as further candidates.
    let (gen, judge) = (MockServer::start(vec![]), MockServer::start(vec![]));
    let o = judged(&gen, &judge, &["--candidates", "2"]);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
    assert_eq!(gen.requests().len(), 1);
}
