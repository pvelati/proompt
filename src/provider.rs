//! Generic OpenAI-compatible chat-completions provider.
//!
//! Security properties:
//! - Non-loopback endpoints are refused unless `allow_remote` is set.
//! - API keys are never sent over plain HTTP to non-loopback hosts.
//! - Environment proxies and redirects are disabled, so data is only sent
//!   to the configured endpoint.
//! - Response bodies are size-limited.
//! - The optional response cache stores request and response bodies (never credentials) and is
//!   only used on an exact request-body match.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::config::{is_loopback, ProviderConfig, ENV_API_KEY};
use crate::error::{Error, Result};
use crate::hash::fnv1a64;

const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ERROR_SNIPPET: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self { role: "system", content: content.into() }
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self { role: "user", content: content.into() }
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self { role: "assistant", content: content.into() }
    }
}

/// Provider-reported token usage. Every field is optional because
/// OpenAI-compatible servers differ in what they report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatResponse {
    pub content: String,
    pub usage: Option<Usage>,
    /// Model name reported by the endpoint, which may differ from the requested name.
    pub model: Option<String>,
}

#[derive(Serialize)]
struct ChatRequestBody<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    max_tokens: u32,
    temperature: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    stream: bool,
}

#[derive(Deserialize)]
struct RawChatResponse {
    #[serde(default)]
    model: Option<String>,
    choices: Vec<RawChoice>,
    #[serde(default)]
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawChoice {
    message: RawMessage,
}

#[derive(Deserialize)]
struct RawMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct RawUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens_details: Option<RawCompletionDetails>,
}

#[derive(Deserialize)]
struct RawCompletionDetails {
    reasoning_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct RawModelList {
    data: Vec<RawModel>,
}

#[derive(Deserialize)]
struct RawModel {
    id: String,
}

/// Check that the endpoint may be used under the configured policy.
pub fn check_endpoint_policy(cfg: &ProviderConfig) -> Result<()> {
    let local = is_loopback(&cfg.base_url);
    if !local && !cfg.allow_remote {
        return Err(Error::Config(format!(
            "refusing to send data to non-loopback endpoint {}; set provider.allow_remote = true to permit it",
            display_url(&cfg.base_url)
        )));
    }
    if !local && cfg.base_url.scheme() == "http" && cfg.api_key.is_some() {
        return Err(Error::Config(format!(
            "refusing to send {ENV_API_KEY} over unencrypted HTTP to a non-loopback endpoint"
        )));
    }
    Ok(())
}

/// Scheme, host and port only, for diagnostics.
pub fn display_url(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(p) => format!("{}://{}:{}", url.scheme(), host, p),
        None => format!("{}://{}", url.scheme(), host),
    }
}

#[derive(Clone)]
pub struct HttpProvider {
    client: Client,
    cfg: ProviderConfig,
    cache: Option<PathBuf>,
    cache_scope: String,
}

/// One cached exchange; `scope` and `request` are compared verbatim on lookup.
#[derive(Serialize, Deserialize)]
struct CacheEntry {
    version: u32,
    endpoint: String,
    #[serde(default)]
    scope: String,
    request: String,
    response: String,
}

const CACHE_VERSION: u32 = 1;

impl HttpProvider {
    /// Build a provider after validating the endpoint policy.
    pub fn new(cfg: &ProviderConfig) -> Result<Self> {
        check_endpoint_policy(cfg)?;
        Self::without_policy_check(cfg)
    }

    /// Build the client only. Callers must enforce their own endpoint policy first.
    pub(crate) fn without_policy_check(cfg: &ProviderConfig) -> Result<Self> {
        // ring is used instead of aws-lc-rs to avoid a C/CMake toolchain. It
        // lacks post-quantum key exchange; see README "Known limitations".
        // Installing fails harmlessly when a provider is already installed.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut builder = Client::builder()
            .timeout(Duration::from_secs(cfg.timeout_secs))
            .connect_timeout(Duration::from_secs(cfg.timeout_secs.min(30)))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("proompt/", env!("CARGO_PKG_VERSION")));
        if cfg.base_url.scheme() == "http" {
            // Plain-HTTP endpoints never use TLS (redirects are disabled), so do
            // not require an OS trust store; minimal systems may lack one.
            builder = builder.tls_certs_only(std::iter::empty());
        }
        let client = builder
            .build()
            .map_err(|e| Error::Provider(format!("cannot initialise HTTP client: {}", cause_chain(&e))))?;
        Ok(Self { client, cfg: cfg.clone(), cache: None, cache_scope: String::new() })
    }

    /// Replay successful responses from, and record them into, `dir`. The directory is created on
    /// first write. Entries hold request and response bodies, which contain the prompt text.
    #[must_use]
    pub fn with_cache(mut self, dir: Option<PathBuf>) -> Self {
        self.cache = dir;
        self
    }

    /// Separate cache entries for otherwise identical requests, such as benchmark repeats that must
    /// be sampled independently. The default scope is empty.
    #[must_use]
    pub fn with_cache_scope(mut self, scope: String) -> Self {
        self.cache_scope = scope;
        self
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.cfg.base_url.as_str().trim_end_matches('/'), path)
    }

    fn map_send_error(&self, e: reqwest::Error) -> Error {
        let url = display_url(&self.cfg.base_url);
        if e.is_timeout() {
            Error::Timeout(self.cfg.timeout_secs)
        } else if e.is_connect() {
            Error::Provider(format!("cannot connect to {url}: {}", cause_chain(&e.without_url())))
        } else {
            Error::Provider(format!("request to {url} failed: {}", cause_chain(&e.without_url())))
        }
    }

    fn read_body(&self, resp: Response) -> Result<Vec<u8>> {
        let status = resp.status();
        let mut body = Vec::new();
        resp.take(MAX_RESPONSE_BYTES + 1).read_to_end(&mut body).map_err(|e| {
            if is_timeout_io(&e) {
                Error::Timeout(self.cfg.timeout_secs)
            } else {
                Error::Provider(format!("failed to read response body: {}", cause_chain(&e)))
            }
        })?;
        if body.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(Error::MalformedResponse(format!("response exceeds {MAX_RESPONSE_BYTES} bytes")));
        }
        if !status.is_success() {
            return Err(Error::Provider(format!("HTTP {}: {}", status.as_u16(), snippet(&body))));
        }
        Ok(body)
    }

    fn authorize(&self, req: RequestBuilder) -> RequestBuilder {
        match &self.cfg.api_key {
            Some(key) => req.bearer_auth(key.expose()),
            None => req,
        }
    }

    /// Send one non-streaming chat completion request.
    pub fn chat(&self, model: &str, messages: &[ChatMessage], max_tokens: u32) -> Result<ChatResponse> {
        let body = ChatRequestBody {
            model,
            messages,
            max_tokens,
            temperature: self.cfg.temperature,
            seed: self.cfg.seed,
            stream: false,
        };
        self.post_json("chat/completions", &body, parse_chat_response)
    }

    /// POST a JSON body to `{base_url}/{path}` and parse the (size-limited) response body. Only
    /// responses that parse are cached, so a malformed answer is never replayed.
    pub(crate) fn post_json<T>(
        &self,
        path: &str,
        body: &impl Serialize,
        parse: impl Fn(&[u8]) -> Result<T>,
    ) -> Result<T> {
        let payload =
            serde_json::to_string(body).map_err(|e| Error::Provider(format!("cannot encode request: {e}")))?;
        let endpoint = self.endpoint(path);
        let key = CacheKey { endpoint: &endpoint, scope: &self.cache_scope, payload: &payload };
        let cached = self.cache.as_deref().map(|dir| cache_file(dir, &key));
        if let Some(hit) = cached.as_deref().and_then(|f| cache_lookup(f, &key)) {
            if let Ok(v) = parse(&hit) {
                return Ok(v);
            }
        }
        let req = self.client.post(&endpoint).header("content-type", "application/json").body(payload.clone());
        let resp = self.authorize(req).send().map_err(|e| self.map_send_error(e))?;
        let bytes = self.read_body(resp)?;
        let value = parse(&bytes)?;
        if let Some(file) = cached {
            cache_store(&file, &key, &bytes)?;
        }
        Ok(value)
    }

    /// List model identifiers reported by `GET /models`.
    pub fn list_models(&self) -> Result<Vec<String>> {
        let req = self.client.get(self.endpoint("models"));
        let resp = self.authorize(req).send().map_err(|e| self.map_send_error(e))?;
        let bytes = self.read_body(resp)?;
        let list: RawModelList =
            serde_json::from_slice(&bytes).map_err(|e| Error::MalformedResponse(format!("invalid model list: {e}")))?;
        Ok(list.data.into_iter().map(|m| m.id).collect())
    }
}

fn is_timeout_io(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::TimedOut {
        return true;
    }
    let mut src: Option<&(dyn std::error::Error + 'static)> = e.get_ref().map(|r| r as _);
    while let Some(s) = src {
        if s.downcast_ref::<reqwest::Error>().is_some_and(|re| re.is_timeout()) {
            return true;
        }
        src = s.source();
    }
    false
}

struct CacheKey<'a> {
    endpoint: &'a str,
    scope: &'a str,
    payload: &'a str,
}

fn cache_file(dir: &Path, k: &CacheKey<'_>) -> PathBuf {
    let text = if k.scope.is_empty() {
        format!("{}\n{}", k.endpoint, k.payload)
    } else {
        format!("{}\n{}\n{}", k.endpoint, k.scope, k.payload)
    };
    dir.join(format!("{:016x}.json", fnv1a64(text.as_bytes())))
}

/// A missing, unreadable, or mismatching entry is a miss.
fn cache_lookup(file: &Path, k: &CacheKey<'_>) -> Option<Vec<u8>> {
    let text = std::fs::read_to_string(file).ok()?;
    let entry: CacheEntry = serde_json::from_str(&text).ok()?;
    (entry.version == CACHE_VERSION
        && entry.endpoint == k.endpoint
        && entry.scope == k.scope
        && entry.request == k.payload)
        .then(|| entry.response.into_bytes())
}

fn cache_store(file: &Path, k: &CacheKey<'_>, response: &[u8]) -> Result<()> {
    let Ok(response) = String::from_utf8(response.to_vec()) else {
        return Ok(());
    };
    let entry = CacheEntry {
        version: CACHE_VERSION,
        endpoint: k.endpoint.to_string(),
        scope: k.scope.to_string(),
        request: k.payload.to_string(),
        response,
    };
    let fail = |e: &dyn std::fmt::Display| Error::Output(format!("cannot write cache entry {}: {e}", file.display()));
    let text = serde_json::to_string(&entry).map_err(|e| fail(&e))?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| fail(&e))?;
    std::fs::rename(&tmp, file).map_err(|e| fail(&e))
}

/// Render an error and its sources as one sanitized line.
fn cause_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![e.to_string()];
    let mut source = e.source();
    while let Some(s) = source {
        let msg = s.to_string();
        if parts.last() != Some(&msg) {
            parts.push(msg);
        }
        source = s.source();
    }
    snippet(parts.join(": ").as_bytes())
}

/// Short, single-line, printable excerpt of an error body.
fn snippet(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let cleaned: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_ERROR_SNIPPET).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "<empty body>".into()
    } else {
        cleaned.to_string()
    }
}

/// Parse an OpenAI-compatible chat completion body.
pub fn parse_chat_response(bytes: &[u8]) -> Result<ChatResponse> {
    let raw: RawChatResponse = serde_json::from_slice(bytes)
        .map_err(|e| Error::MalformedResponse(format!("invalid chat completion JSON: {e}")))?;
    let choice = raw
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| Error::MalformedResponse("response contains no choices".into()))?;
    let content =
        choice.message.content.ok_or_else(|| Error::MalformedResponse("response message has no content".into()))?;
    let usage = raw.usage.map(|u| Usage {
        prompt_tokens: u.prompt_tokens,
        completion_tokens: u.completion_tokens,
        total_tokens: u.total_tokens,
        reasoning_tokens: u.completion_tokens_details.and_then(|d| d.reasoning_tokens),
    });
    Ok(ChatResponse { content, usage, model: raw.model.filter(|m| !m.trim().is_empty()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse_base_url, Secret};

    fn cfg(url: &str, remote: bool, key: bool) -> ProviderConfig {
        ProviderConfig {
            base_url: parse_base_url(url).unwrap(),
            generator_model: "m".into(),
            api_key: key.then(|| Secret::new("k".into())),
            timeout_secs: 5,
            temperature: 0.2,
            seed: None,
            allow_remote: remote,
        }
    }

    #[test]
    fn endpoint_policy() {
        assert!(check_endpoint_policy(&cfg("http://127.0.0.1:1/v1", false, true)).is_ok());
        assert!(check_endpoint_policy(&cfg("https://llm.example.com/v1", false, false)).is_err());
        assert!(check_endpoint_policy(&cfg("https://llm.example.com/v1", true, true)).is_ok());
        assert!(check_endpoint_policy(&cfg("http://llm.example.com/v1", true, true)).is_err());
        assert!(check_endpoint_policy(&cfg("http://llm.example.com/v1", true, false)).is_ok());
    }

    #[test]
    fn parses_full_response() {
        let body = br#"{"choices":[{"message":{"role":"assistant","content":"hi"}}],
            "usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,
            "completion_tokens_details":{"reasoning_tokens":1}}}"#;
        let r = parse_chat_response(body).unwrap();
        assert_eq!(r.content, "hi");
        let u = r.usage.unwrap();
        assert_eq!(u.total_tokens, Some(5));
        assert_eq!(u.reasoning_tokens, Some(1));
    }

    #[test]
    fn missing_usage_is_none() {
        let r = parse_chat_response(br#"{"choices":[{"message":{"content":"x"}}]}"#).unwrap();
        assert!(r.usage.is_none());
    }

    #[test]
    fn malformed_responses_are_errors() {
        for body in [&b"not json"[..], br#"{"choices":[]}"#, br#"{"choices":[{"message":{}}]}"#, b"{}"] {
            assert!(matches!(parse_chat_response(body), Err(Error::MalformedResponse(_))));
        }
    }

    #[test]
    fn snippet_is_bounded_and_single_line() {
        let s = snippet(&[b'a'; 1000]);
        assert_eq!(s.chars().count(), MAX_ERROR_SNIPPET);
        assert_eq!(snippet(b"line1\nline2"), "line1 line2");
    }
}
