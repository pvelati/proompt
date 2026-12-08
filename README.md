# Proompt

Proompt is a local-first command-line tool that generates and optimizes AI instructions (prompts) for the
**Qwen4-35B-A3B** model. It uses a model you run locally behind an OpenAI-compatible HTTP API, such as
Ollama, llama.cpp `llama-server`, vLLM, or LM Studio.

Proompt is written in safe Rust. It has no telemetry and makes no network requests other than the ones you
configure.

> Status: v0.1 MVP. Private development; not yet released. No license has been selected yet.

## MVP capabilities

- `generate`: turn a natural-language request into an instruction.
- `optimize`: improve an existing instruction while keeping its intent.
- Instruction types and their primary artifacts:

  | `--type`  | primary artifact | notes                                                    |
  |-----------|------------------|----------------------------------------------------------|
  | `natural` | `PROMPT.txt`     | default                                                  |
  | `system`  | `SYSTEM.md`      |                                                          |
  | `user`    | `USER.md`        |                                                          |
  | `project` | `PROJECT.md`     |                                                          |
  | `goal`    | `PROMPT.txt`     | always starts with `/goal `, plus an auxiliary `GOAL.md` |

  `CONTEXT.md` is emitted only when context documents were supplied.
- The primary prompt has a hard character limit: 499 Unicode scalar values by default. Proompt validates
  every result. If a candidate is invalid, it requests a correction when the iteration and token budgets
  allow it. Otherwise it fails with exit code 6 and never returns an invalid instruction as if it succeeded.
- Optimization controls: reasoning, verbosity, investigation depth, objective, and strategy
  (`single` or `refine`).
- Token management: limits on input tokens, output tokens per request, and a total budget, plus an
  iteration limit. Every count is labelled `reported` (by the provider), `estimated`, `mixed`, `partial`,
  or `unavailable`.
- `validate`: an offline check of an instruction (length, `/goal` prefix, NUL characters).
- `models`: shows the built-in Qwen4-35B-A3B profile, including where each capability value came from.
  `--check` asks the endpoint which models it serves.
- `config show|path|init`: inspect configuration or create a safe initial file.
- Text, Markdown, and stable JSON output (see [docs/JSON_SCHEMA.md](docs/JSON_SCHEMA.md)).

## Supported platforms

| OS      | architectures      | CI (native runner)                         |
|---------|--------------------|--------------------------------------------|
| Linux   | x86_64, aarch64    | `ubuntu-24.04`, `ubuntu-24.04-arm` (+ Nix) |
| macOS   | aarch64            | `macos-15` (+ Nix)                         |
| Windows | x86_64, aarch64    | `windows-2025`, `windows-11-arm`           |

NixOS is the primary development platform. Every CI target runs clippy, the full test suite, a release
build, and a smoke test natively. Manual (`workflow_dispatch`) CI runs also attach the release binaries as
workflow artifacts that are kept for 7 days. Nothing is published as a release or package.

## Installation

With Nix (no global Rust needed):

```sh
nix build            # result/bin/proompt
nix run . -- --help
```

With Cargo (Rust 1.85 or newer):

```sh
cargo install --path . --locked
```

## NixOS development

```sh
nix develop          # cargo, rustc, rustfmt, clippy, cargo-audit, gitleaks
nix-shell            # same toolchain, pinned to the nixpkgs revision in flake.lock
nix flake check      # build + tests, clippy (-D warnings), rustfmt check
nix build
```

`flake.lock` and `Cargo.lock` are committed. TLS uses rustls (pure Rust) with the `ring` crypto provider,
so OpenSSL is not needed. Proompt makes no assumptions about `/bin/bash` or `/usr/bin/env`.

## CLI usage

```sh
# Generate a natural-language prompt (printed to stdout)
proompt generate --input "Write a prompt that summarises a changelog for end users"

# Read the request from stdin and write artifacts to a directory
echo "Plan a refactor of the parser module" | proompt generate --type goal --output ./out

# Optimize an existing system prompt using an explicit context document
proompt optimize --type system --input - --file notes.md < SYSTEM.md

# Controls and budgets
proompt generate --input "..." --reasoning high --verbosity minimal --depth deep \
  --optimization tokens --strategy refine --max-prompt-chars 400 \
  --max-output-tokens 1024 --total-token-budget 8000 --max-iterations 3

# Offline validation (no network)
proompt validate --type goal --input "/goal Ship the parser rewrite"
proompt validate --type system --path prompts/a.md --path prompts/b.md --github-annotations

# Keep a file-based history of every run, then browse it
proompt generate --type goal --input "ship the parser" --history .proompt/history
proompt history --history .proompt/history list --type goal
proompt history --history .proompt/history show 20260101T120000Z-0000

proompt models --check
proompt config show
```

Input sources: `--input TEXT`, `--input -` (stdin), or stdin when it is not a terminal. Proompt never prompts
interactively. Context comes only from files you pass explicitly with `--file` (regular UTF-8 files, at most
1 MiB each and 16 in total). Proompt never walks directories. Only the file name, not the path, is sent to
the model.

Diagnostics and warnings go to stderr (`--quiet` suppresses warnings and `--verbose` adds detail). Stdout
carries only the result.

### Exit codes

| code | meaning                                                   |
|------|-----------------------------------------------------------|
| 0    | success                                                   |
| 1    | internal error                                            |
| 2    | usage error (invalid arguments)                           |
| 3    | configuration error (including refused remote endpoints)  |
| 4    | input error                                               |
| 5    | provider error, timeout, or malformed response            |
| 6    | validation failed                                         |
| 7    | token budget exhausted                                    |
| 8    | output error, including refusal to overwrite files        |

Existing files are never overwritten unless you pass `--force`. Without it, Proompt checks every target
before writing anything. Files are written atomically through a temporary file with mode `0600`.

## Configuration

Precedence: **CLI arguments > environment variables > configuration file > built-in defaults.**

The configuration file is TOML, located at `$XDG_CONFIG_HOME/proompt/config.toml`. If that is not set,
Proompt uses `%APPDATA%\proompt\config.toml` on Windows and `~/.config/proompt/config.toml` elsewhere. You can override the location with `--config PATH` or `PROOMPT_CONFIG`.
Unknown keys are rejected, and the configuration is validated before any request is sent. See
[config.example.toml](config.example.toml). `proompt config init` writes that example and never overwrites
an existing file.

| environment variable       | meaning                                       |
|----------------------------|-----------------------------------------------|
| `PROOMPT_CONFIG`           | configuration file path                       |
| `PROOMPT_BASE_URL`         | OpenAI-compatible base URL (with `/v1`)       |
| `PROOMPT_GENERATOR_MODEL`  | model name sent in requests                   |
| `PROOMPT_API_KEY`          | optional bearer token (environment only)      |
| `PROOMPT_TIMEOUT_SECS`     | request timeout in seconds (1 to 3600)        |
| `PROOMPT_HISTORY_DIR`      | enable the file-based run history in this dir |

API keys are accepted **only** from the environment. A configuration file that contains `api_key` is
rejected, and `config show` prints only whether a key is set.

## Run history

History is opt-in and stored only in files, never in a database or a remote service. Enable it with
`--history DIR`, `PROOMPT_HISTORY_DIR`, or `[history] dir` (precedence CLI > env > file); `--no-history`
skips one run. Every `generate`/`optimize` run, including failed ones, creates:

```text
DIR/index.jsonl                 one JSON line per run (id, timestamp, command, type, status, validity, preview)
DIR/<id>/request.json           input, instruction type, controls, models, context file names
DIR/<id>/report.json            the full JSON report
DIR/<id>/artifacts/<name>       every generated artifact
```

Ids look like `20260101T120000Z-0000` (UTC). Context file *contents* are not stored, only their names, but
the input text is. Treat the history directory as sensitive if your inputs are. Files are created with mode
`0600` and directories with `0700` on Unix. A history write failure is reported as a warning and does not
change the exit code.

## CI integration

`validate` is fully offline and suitable for CI: see [docs/CI.md](docs/CI.md). Tests against a real LLM
endpoint are manual and local only (`tests/live.rs`, ignored by default).

## Local endpoint examples

```sh
# Ollama (default: http://127.0.0.1:11434/v1)
PROOMPT_GENERATOR_MODEL=<your-local-model-tag> proompt generate --input "..."

# llama.cpp llama-server
PROOMPT_BASE_URL=http://127.0.0.1:8080/v1 proompt generate --input "..."

# vLLM
PROOMPT_BASE_URL=http://127.0.0.1:8000/v1 proompt generate --input "..."

# LM Studio
PROOMPT_BASE_URL=http://127.0.0.1:1234/v1 proompt generate --input "..."
```

Proompt calls `POST {base_url}/chat/completions` (non-streaming) and `GET {base_url}/models`. The generator
model (`--model`) and the target model profile (`[target]`) are separate. For example, a smaller local
model can write prompts that target Qwen4-35B-A3B.

## Direct agent integration

Agents can run Proompt as a subprocess. MCP is not required.

```sh
echo '{"input":"Write a prompt for reviewing a diff","context":[{"name":"rules.md","content":"..."}]}' \
  | proompt generate --input-format json --format json --quiet
```

- The process is fully non-interactive and has stable exit codes and explicit timeouts.
- With `--format json`, stdout is always a single JSON document, including on errors (`status: "error"`
  with `error.code`, `error.message`, and `error.exit_code`). Usage errors from argument parsing (exit 2)
  are printed by the argument parser as text.
- The schema is versioned (`schema_version: "1"`); see [docs/JSON_SCHEMA.md](docs/JSON_SCHEMA.md).
- Proompt never runs external tools or commands.

## Security considerations

- **Local by default.** Non-loopback endpoints are refused unless `allow_remote = true` is set in the
  configuration file. Sending an API key over plain `http` to a non-loopback host is always refused.
  Proompt never silently falls back to another endpoint.
- HTTP proxies from the environment are ignored, redirects are not followed, and response bodies are capped
  at 4 MiB.
- Secrets are redacted in debug output, error messages, and `config show`. Error snippets from the provider
  are truncated and stripped of control characters.
- Context documents are wrapped and marked as untrusted data in the meta-prompt. This reduces, but cannot
  eliminate, the risk of prompt injection.
- There is no telemetry or analytics, and the code forbids `unsafe` (`#![forbid(unsafe_code)]`).

See [SECURITY.md](SECURITY.md).

## Known limitations

- **No live verification against Qwen4-35B-A3B.** All tests use a mocked HTTP endpoint. Every model
  capability (native reasoning control, context window, maximum output, structured output, quantization)
  is reported as `unknown` unless you configure it. Configured values are reported as `configured`, never
  `verified`. Quantization is never inferred from model names.
- **The Qwen-specific guidance consists of general heuristics** and has not been benchmarked. Proompt makes
  no claims of measured improvement.
- **Reasoning control is applied only as prompt guidance** and is always reported as `enforced: false`.
  No provider-specific reasoning parameters are sent.
- **Token counts are estimates** unless the provider reports them. The heuristic is one token per three
  UTF-8 bytes, so budget enforcement is conservative but not exact. If the provider does not report
  completion usage, the full `max_tokens` is charged.
- Only non-streaming chat completions are supported. Cancellation is by interrupting the process (Ctrl-C).
  Nothing is written until generation succeeds.
- TLS uses rustls with the `ring` provider. That rustls version marks `ring` as deprecated, and the `ring`
  provider has no post-quantum key exchange. For the default loopback HTTP endpoint this has no effect.
- On Windows, written files keep the default ACLs. The `0600` mode applies only on Unix.
- One target model profile (Qwen4-35B-A3B) is built in. Other targets are out of scope for v0.1.
- No license has been selected yet.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md). Changes are tracked in [CHANGELOG.md](CHANGELOG.md).
