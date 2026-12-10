mod common;

use std::time::Duration;

use common::{chat_body, closed_port_url, MockResponse, MockServer};
use proompt::config::{resolve_str, CliOverrides, EnvOverrides, ENV_API_KEY, ENV_BASE_URL, ENV_TIMEOUT_SECS};
use proompt::provider::{ChatMessage, HttpProvider};
use proompt::Error;

const SYNTHETIC_KEY: &str = "sk-synthetic-test-key-0000";

fn provider(base_url: &str, timeout: &str, key: bool) -> HttpProvider {
    let env = EnvOverrides::from_lookup(|k| match k {
        ENV_BASE_URL => Some(base_url.to_string()),
        ENV_TIMEOUT_SECS => Some(timeout.to_string()),
        ENV_API_KEY if key => Some(SYNTHETIC_KEY.to_string()),
        _ => None,
    });
    let cfg = resolve_str("", &env, &CliOverrides::default()).expect("config");
    HttpProvider::new(&cfg.provider).expect("provider")
}

fn msgs() -> Vec<ChatMessage> {
    vec![ChatMessage::system("sys"), ChatMessage::user("synthetic input")]
}

#[test]
fn sends_openai_compatible_request_with_bearer_auth() {
    let server = MockServer::start(vec![MockResponse::ok(chat_body("hello", Some((7, 3, 10))))]);
    let p = provider(&server.base_url, "5", true);
    let r = p.chat("gen-model", &msgs(), 256).unwrap();
    assert_eq!(r.content, "hello");
    assert_eq!(r.usage.unwrap().total_tokens, Some(10));

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/v1/chat/completions");
    assert_eq!(reqs[0].header("authorization"), Some(format!("Bearer {SYNTHETIC_KEY}").as_str()));
    let body = reqs[0].json();
    assert_eq!(body["model"], "gen-model");
    assert_eq!(body["max_tokens"], 256);
    assert_eq!(body["stream"], false);
    assert_eq!(body["messages"][1]["content"], "synthetic input");
}

#[test]
fn no_authorization_header_without_key() {
    let server = MockServer::start(vec![MockResponse::ok(chat_body("x", None))]);
    provider(&server.base_url, "5", false).chat("m", &msgs(), 16).unwrap();
    assert!(server.requests()[0].header("authorization").is_none());
}

#[test]
fn http_errors_are_reported_without_secrets() {
    for status in [400u16, 401, 404, 500, 503] {
        let server = MockServer::start(vec![MockResponse::status(status, "{\"error\":\"synthetic failure\"}")]);
        let err = provider(&server.base_url, "5", true).chat("m", &msgs(), 16).unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Error::Provider(_)), "{status}: {msg}");
        assert!(msg.contains(&format!("HTTP {status}")));
        assert!(!msg.contains(SYNTHETIC_KEY));
        assert_eq!(err.exit_code(), 5);
    }
}

#[test]
fn redirects_are_not_followed() {
    let server =
        MockServer::start(vec![MockResponse::status(302, "").header("Location", "http://127.0.0.1:9/elsewhere")]);
    let err = provider(&server.base_url, "5", false).chat("m", &msgs(), 16).unwrap_err();
    assert!(err.to_string().contains("HTTP 302"));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn request_timeout_is_enforced() {
    let server = MockServer::start(vec![MockResponse::ok(chat_body("late", None)).delayed(Duration::from_secs(4))]);
    let started = std::time::Instant::now();
    let err = provider(&server.base_url, "1", false).chat("m", &msgs(), 16).unwrap_err();
    assert!(matches!(err, Error::Timeout(1)), "{err}");
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn malformed_responses_are_rejected() {
    for body in ["not json", "{\"choices\": []}", "{\"choices\": [{\"message\": {\"content\": null}}]}", "[]"] {
        let server = MockServer::start(vec![MockResponse::ok(body)]);
        let err = provider(&server.base_url, "5", false).chat("m", &msgs(), 16).unwrap_err();
        assert!(matches!(err, Error::MalformedResponse(_)), "{body}: {err}");
    }
}

#[test]
fn oversized_responses_are_rejected() {
    let body = chat_body(&"x".repeat(4 * 1024 * 1024 + 1), None);
    let server = MockServer::start(vec![MockResponse::ok(body)]);
    let err = provider(&server.base_url, "5", false).chat("m", &msgs(), 16).unwrap_err();
    assert!(matches!(err, Error::MalformedResponse(ref m) if m.contains("exceeds")), "{err}");
}

#[test]
fn missing_usage_is_tolerated() {
    let server = MockServer::start(vec![MockResponse::ok(chat_body("no usage", None))]);
    let r = provider(&server.base_url, "5", false).chat("m", &msgs(), 16).unwrap();
    assert!(r.usage.is_none());
}

#[test]
fn connection_refused_is_a_provider_error() {
    let err = provider(&closed_port_url(), "5", false).chat("m", &msgs(), 16).unwrap_err();
    // Some Windows runners report a connect timeout instead of a refused connection. Both are
    // provider failures (exit 5); only the refused case can name the connection.
    match &err {
        Error::Provider(message) => assert!(message.contains("cannot connect"), "{err}"),
        Error::Timeout(_) => {}
        other => panic!("expected a provider or timeout error, got {other}"),
    }
}

#[test]
fn lists_models() {
    let server = MockServer::start(vec![MockResponse::ok(
        r#"{"object":"list","data":[{"id":"qwen4-35b-a3b","object":"model"},{"id":"other"}]}"#,
    )]);
    let models = provider(&server.base_url, "5", false).list_models().unwrap();
    assert_eq!(models, vec!["qwen4-35b-a3b", "other"]);
    assert_eq!(server.requests()[0].path, "/v1/models");
    assert_eq!(server.requests()[0].method, "GET");
}

#[test]
fn remote_endpoints_are_refused_by_default() {
    let env = EnvOverrides::from_lookup(|k| (k == ENV_BASE_URL).then(|| "https://llm.example.invalid/v1".to_string()));
    let cfg = resolve_str("", &env, &CliOverrides::default()).unwrap();
    assert!(matches!(HttpProvider::new(&cfg.provider), Err(Error::Config(_))));
}
