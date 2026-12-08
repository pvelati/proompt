# Security Policy

## Supported versions

Proompt is pre-release (v0.1, private development). Only the latest commit on `main` is supported.

## Reporting a vulnerability

Do not open a public issue. Report vulnerabilities privately to the repository owner through GitHub's
private vulnerability reporting, or contact the maintainer directly. Include steps to reproduce, using
synthetic data only.

## Security design

- **No telemetry or analytics.** The only network requests go to the endpoint you configure.
- **Loopback by default.** Non-loopback endpoints need an explicit `allow_remote = true`. An API key is
  never sent over plain HTTP to a non-loopback host. There is no silent fallback to another endpoint.
- **Secrets come from the environment only** (`PROOMPT_API_KEY`). A configuration file containing
  `api_key` is rejected. Keys are redacted in `config show`, debug output, and error messages.
- **HTTP hardening.** Environment proxies are ignored, redirects are not followed, there is a request
  timeout, and response bodies are capped at 4 MiB. TLS uses rustls (pure Rust).
- **Filesystem.** Proompt reads only files passed explicitly with `--file` (regular files, size-limited) and
  never walks directories. Outputs are written atomically with mode `0600` and never overwrite existing
  files without `--force`.
- **No command execution.** Proompt never runs external programs.
- **Prompt injection.** Context documents are wrapped and labelled as untrusted data. This mitigation is
  not a guarantee.
- `unsafe` code is forbidden.

## Supply chain

- `Cargo.lock` and `flake.lock` are committed.
- CI runs `cargo audit` and `gitleaks`, and pins third-party actions to commit SHAs with read-only
  permissions.
- Secret scanning reduces risk but cannot guarantee that all sensitive information is detected.
