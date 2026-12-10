<p align="center">
  <img src="assets/logo.svg" alt="Proompt" width="112">
</p>

# Proompt

Proompt is a local-first command-line tool that generates and optimizes AI instructions (prompts) for
OpenAI-compatible models. It uses a model you run locally behind an OpenAI-compatible HTTP API, such as
Ollama, llama.cpp `llama-server`, vLLM, or LM Studio. Each target model is described by a profile that
carries capabilities and model-specific instruction guidance; profiles can be extended or replaced for
other models, variants, and LoRAs.

Proompt is written in safe Rust. It has no telemetry and makes no network requests other than the ones you
configure.

> Status: v0.1.0 released. Licensed under Apache-2.0.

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
  (`single`, `refine`, or judge-driven `reflect`), plus `--preset light|medium|heavy` defaults.
- Search (with `--judge`): `--candidates N` generates up to five stylistic variants and keeps the one the
  judge scores highest. `--strategy reflect --rounds N` feeds the judge findings back for up to N rounds
  and stops as soon as quality stops improving. The report's `search` array lists every attempt.
- Reproducibility and cost: `--dry-run` prints a worst-case request and token estimate without sending
  anything. `--seed N` requests reproducible sampling. `--cache DIR` replays identical requests from disk.
  Reports carry a `prompt_hash` and the `reported_models` the endpoint answered with.
- Token management: limits on input tokens, output tokens per request, and a total budget, plus an
  iteration limit. Every count is labelled `reported` (by the provider), `estimated`, `mixed`, `partial`,
  or `unavailable`.
- `bundle`: generate a complete agent hand-off from one request: `GOAL.md` (authoritative specification),
  `ARCHITECTURE.md`, any extra documents (`--doc REPO.md`, `--doc "EXTRA-STUFF.md=Deployment notes"`), and
  a validated `/goal` `PROMPT.txt` that points the agent to them. See [Bundles](#bundles).
- `validate`: an offline check of an instruction (length, `/goal` prefix, NUL characters).
- `evaluate`: `validate` plus a quality score from the optional [Jev judge](#jev-judge-optional), with a
  `--min-quality` gate for CI. `--judge` on `generate`/`optimize`/`bundle` attaches the same judgement.
- `bench`: benchmarks the optimizer on a suite of synthetic tasks, with offline assertions, optional judge
  scores, baselines, drift detection, JUnit output, and CI gates. It never executes the generated
  instructions. See [docs/BENCHMARK.md](docs/BENCHMARK.md).
- `compare`: asks the judge which of two instructions is better, in both orders to expose position bias.
- `calibrate`: measures how well judge scores agree with your own good/bad labels.
- `batch`: runs many commands from JSON Lines and prints one JSON result per line.
- `models`: shows the selected target model profile, its capabilities and guidance, including where each
  capability value came from. `--list` lists built-in and external profiles; `--check` asks the endpoint
  which models it serves.
- `config show|path|init`: inspect configuration or create a safe initial file.
- Text, Markdown, and stable JSON output (see [docs/JSON_SCHEMA.md](docs/JSON_SCHEMA.md)).

## Supported platforms

| OS      | architectures      | CI (native runner)                         |
|---------|--------------------|--------------------------------------------|
| Linux   | x86_64, aarch64    | `ubuntu-24.04`, `ubuntu-24.04-arm` (+ Nix) |
| macOS   | aarch64            | `macos-15` (+ Nix)                         |
| Windows | x86_64, aarch64    | `windows-2025`, `windows-11-arm`           |

NixOS is the primary development platform. Every CI target runs clippy, the full test suite, a release
build, and a smoke test natively. A separate job fails if line coverage drops below 95%. Manual (`workflow_dispatch`) CI runs also attach the release binaries as
workflow artifacts that are kept for 7 days. Nothing is published as a release or package.

## Installation

Standalone binaries — a single file with no runtime dependencies (Linux: statically linked against
musl; Windows: static CRT; macOS: needs nothing beyond the macOS system libraries):

| Platform      | Artifact                            |
|---------------|-------------------------------------|
| Linux x86_64  | `proompt-x86_64-unknown-linux-musl` |
| Linux aarch64 | `proompt-aarch64-unknown-linux-musl`|
| Windows x86_64  | `proompt-x86_64-pc-windows-msvc.exe` |
| Windows aarch64 | `proompt-aarch64-pc-windows-msvc.exe` |
| macOS aarch64 | `proompt-aarch64-apple-darwin`      |

The `standalone` CI job builds them: manual workflow runs upload them as workflow artifacts
(30-day retention); pushing a `v*` tag additionally publishes them in a GitHub Release.

Container image (OCI) — `v*` tags also publish `ghcr.io/pvelati/proompt` for `linux/amd64` and
`linux/arm64`. The image is `FROM scratch` and packages the same verified static Linux binary, so it
has no shell, libc, or other runtime dependencies:

```sh
docker run --rm ghcr.io/pvelati/proompt:v0.1.0 --version
# generate/optimize/evaluate need a reachable OpenAI-compatible endpoint. For a model on the Docker
# host, add --network host (Linux); otherwise pass --base-url or PROOMPT_BASE_URL pointing at it.
docker run --rm -i --network host ghcr.io/pvelati/proompt:v0.1.0 generate --input "..."
```

With Nix (no global Rust needed):

```sh
nix build            # result/bin/proompt
nix run . -- --help
```

With Cargo (Rust 1.89 or newer):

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

# Hand-off bundle: GOAL.md, ARCHITECTURE.md, REPO.md, EXTRA-STUFF.md and PROMPT.txt
proompt bundle --input "Build a Rust CLI that ..." --doc REPO.md \
  --doc "EXTRA-STUFF.md=Deployment and operations notes" --output ./handoff

# Quality gate with the Jev judge (needs the [judge] setup below)
proompt evaluate --type goal --path PROMPT.txt --min-quality 0.75 --github-annotations

# Search: three candidates, then up to three judge-driven improvement rounds
proompt generate --input "..." --judge --candidates 3 --strategy reflect --rounds 3

# Estimate the worst-case cost first; record and replay requests for reproducible reruns
proompt generate --input "..." --preset heavy --dry-run
proompt generate --input "..." --seed 42 --cache .proompt/cache

# Benchmark the optimizer and gate on a stored baseline (instructions are never executed)
proompt bench --judge --report bench.json
proompt bench --baseline bench.json --max-drop 0.05 --junit bench.xml

# Judge tooling: A/B two instructions, and check the judge against your own labels
proompt compare --type system old/SYSTEM.md new/SYSTEM.md --fail-on-regression
proompt calibrate --labels labels.jsonl --min-quality 0.7

# Many requests in one process call (JSON Lines in, JSON Lines out)
printf '%s\n' '{"id":"a","args":["validate","--input","Do it."]}' | proompt batch

# The same options from a YAML or JSON file instead of flags
proompt generate --config run.yaml --input "..."

proompt models --check
proompt config show
```

Every option can be given three ways: command-line flags (`--strategy refine`), a configuration file in
TOML, YAML, or JSON (`--config FILE`), and JSON on stdin for the request itself (`--input-format json`).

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

The configuration file is TOML, YAML, or JSON, chosen by extension (`.toml`, `.yaml`/`.yml`, `.json`;
anything else is read as TOML). All three formats use the same sections and keys. The default location is
`$XDG_CONFIG_HOME/proompt/config.toml`. If that is not set,
Proompt uses `%APPDATA%\proompt\config.toml` on Windows and `~/.config/proompt/config.toml` elsewhere. You can override the location with `--config PATH` or `PROOMPT_CONFIG`.
Unknown keys are rejected, and the configuration is validated before any request is sent. See
[config.example.toml](config.example.toml). `proompt config init` writes that example and never overwrites
an existing file. The same settings in YAML and JSON:

```yaml
provider:
  base_url: http://127.0.0.1:11434/v1
optimization:
  strategy: refine
limits:
  max_prompt_chars: 400
```

```json
{"provider": {"base_url": "http://127.0.0.1:11434/v1"},
 "optimization": {"strategy": "refine"}, "limits": {"max_prompt_chars": 400}}
```

| environment variable       | meaning                                       |
|----------------------------|-----------------------------------------------|
| `PROOMPT_CONFIG`           | configuration file path                       |
| `PROOMPT_BASE_URL`         | OpenAI-compatible base URL (with `/v1`)       |
| `PROOMPT_GENERATOR_MODEL`  | model name sent in requests                   |
| `PROOMPT_API_KEY`          | optional bearer token (environment only)      |
| `PROOMPT_TIMEOUT_SECS`     | request timeout in seconds (1 to 3600)        |
| `PROOMPT_HISTORY_DIR`      | enable the file-based run history in this dir |
| `PROOMPT_MODELS_DIR`       | directory with external model profiles        |
| `TYPESAFE_API_KEY`         | Jev judge API key (environment only)          |
| `PROOMPT_JUDGE_BASE_URL`   | Jev judge base URL (default TypeSafe cloud)   |

API keys are accepted **only** from the environment. A configuration file that contains `api_key` is
rejected, and `config show` prints only whether a key is set.

## Model profiles

| Family | Profiles | Context window | Max output | Prompt-engineering emphasis |
|--------|----------|----------------|------------|-----------------------------|
| Qwen4-35B-A3B (`qwen4-35b-a3b`) | 9: base, bf16, fp8, gguf-q4-k-m, gguf-q6-k, gguf-q8-0, nvfp4, ud-q4-k-xl, ud-iq4-xs | 1,048,576 | 131,072 | verbose model: explicit length limits and compact structure |
| Inkling 2 Mini (`inkling-2-mini`) | 9: base, native-mixed, bf16, gguf-q4-k-m, gguf-q6-k, gguf-q8-0, nvfp4, ud-q4-k-xl, ud-iq4-xs | 1,048,576 | 65,536 | looped transformer: few simultaneous constraints, explicit stop conditions |

The full catalog, per-variant notes and quantizations, and a practical answer to "do variants/quants/LoRAs
change prompt engineering?" are in [docs/MODELS.md](docs/MODELS.md).

A target profile describes one model *and* one serving variant. Profiles live at
`models/<family>/<variant>/profile.toml`:

```text
models/
  qwen4-35b-a3b/
    base/profile.toml
    gguf-q4-k-m/profile.toml
    fp8/profile.toml
  inkling-2-mini/
    base/profile.toml
    native-mixed/profile.toml
```

Built-in profiles are compiled into the binary, so no models directory is required. The default is
`qwen4-35b-a3b/base`. Select a profile in the configuration file:

```toml
[target]
profile = "qwen4-35b-a3b/gguf-q4-k-m"
provider_model = "qwen4-35b-a3b"  # optional; defaults to the profile value
# Explicit values override the profile and are reported as "configured".
# context_window = 32768
# max_output_tokens = 8192
# adapter = "house-style-v3"
```

List what is available with `proompt models --list`, and inspect the selected profile with
`proompt models` (or `--format json`). `target_model` in reports is the profile id, so changing the variant
is visible in reports, history, and benchmark drift checks.

Profile files use schema version 1. A family `base` profile normally defines the capabilities and guidance;
variant files are short and inherit the rest:

```toml
schema_version = 1
id = "qwen4-35b-a3b/house-lora"
extends = "qwen4-35b-a3b/base"
display_name = "House Qwen LoRA"
provider_model = "house-qwen-q4"
quantization = "GGUF Q5_K_M"
adapter = "house-style-v3"
guidance = ["Follow the house style guide. Keep answers under 150 words."]
notes = "Internal fine-tune; lower factual recall than the base model."
sources = ["internal model card"]
```

`profile.toml` fields are `schema_version`, `id`, `extends`, `family`, `variant`, `display_name`,
`provider_model`, `native_reasoning_control`, `context_window`, `max_output_tokens`, `structured_output`,
`quantization`, `adapter`, `guidance`, `notes`, and `sources`. `adapter` is descriptive metadata only:
Proompt never loads or applies LoRA adapters. To add a profile without rebuilding, set
`PROOMPT_MODELS_DIR` to a directory with the same layout; an external profile overrides a built-in profile
with the same id. Capabilities from profiles are documented defaults reported as `configured`, not values
verified against your endpoint. Use the `[target]` overrides when your runtime exposes a smaller context or
output limit.

## Run history

History is opt-in and stored only in files, never in a database or a remote service. Enable it with
`--history DIR`, `PROOMPT_HISTORY_DIR`, or `[history] dir` (precedence CLI > env > file); `--no-history`
skips one run. Every `generate`/`optimize`/`bundle` and completed `bench` run, including failed ones,
creates:

```text
DIR/index.jsonl                 one JSON line per run (id, timestamp, command, type, status, validity, preview)
DIR/<id>/request.json           input, instruction type, controls, models, context file names
DIR/<id>/report.json            the full JSON report
DIR/<id>/artifacts/<name>       every generated artifact
```

A `bench` entry stores suite metadata (name, hash, case count) in `request.json` and the full benchmark
report in `report.json`; it has no artifacts. Dry runs are not recorded, and a failed gate is still a
completed run.

Ids look like `20260101T120000Z-0000` (UTC). Context file *contents* are not stored, only their names, but
the input text is. Treat the history directory as sensitive if your inputs are. Files are created with mode
`0600` and directories with `0700` on Unix. A history write failure is reported as a warning and does not
change the exit code.

## Bundles

`proompt bundle` turns one request into the files an autonomous coding agent needs, like the
`GOAL.md` + `ARCHITECTURE.md` + `PROMPT.txt` hand-off this project itself started from:

1. `GOAL.md`: objective, scope, numbered testable requirements, constraints, acceptance criteria, out of
   scope, deliverables, and assumptions.
2. `ARCHITECTURE.md` (skip with `--no-architecture`): components, data flow, interfaces, technology choices
   with rationale, layout, error handling, testing, and risks.
3. Extra documents, in the order given, with `--doc NAME` or `--doc NAME=PURPOSE` (at most 8 documents in
   total). `REPO.md`/`REPO.txt`, `TESTING.md`, `SECURITY.md`, `CONTRIBUTING.md`, and `ROADMAP.md` have
   built-in purposes. Names must be plain `.md` or `.txt` file names; `PROMPT.txt` is reserved.
4. `PROMPT.txt`: a `/goal` prompt within `--max-prompt-chars` that tells the agent to read the files and
   treat `GOAL.md` as authoritative. It is validated like any `goal` prompt.

Each document is one request that sees the request, the `--file` context, and every earlier document.
An unusable response (empty, or an unclosed reasoning block) is retried once. All requests share one
`--total-token-budget`. Nothing is written unless every file succeeds, and existing files are not
overwritten without `--force`.

## Jev judge (optional)

[Jev](https://docs.typesafe.ai) by TypeSafe AI is a non-generative decision model: it answers typed
questions about an input with calibrated probabilities instead of writing text. That makes it a fast,
cheap judge, not a generator, so Proompt uses it only to **score** instructions:

- Seven atomic yes/no ("noul") checks: `clear`, `specific`, `verifiable`, `constrained`, `self_contained`,
  and the inverted `contradictory` and `padding`. `quality` is the mean pass probability (0 to 1).
- A `kind` choice over the five instruction types; a confident mismatch with `--type` is a finding.
- An `overall` score on five levels, from `unusable` to `excellent`.
- `findings` lists actionable defects. `uncertain` lists answers below `--min-confidence` (default 0.6),
  so you can route them to human review.

Uses:

- `proompt evaluate` validates locally and then asks the judge. It exits 6 if validation fails or
  `quality < --min-quality` (default 0.7). It accepts the same inputs as `validate` (`--input`, `--path`,
  `--input-format json`, `--github-annotations`). A judge failure exits 5.
- `--judge` on `generate`/`optimize`/`bundle` adds a `judgement` to the report. On `generate`/`optimize`
  it also enables search: `--candidates N` keeps the highest-scoring of N variants, `--strategy refine`
  passes the findings back for one round, and `--strategy reflect` passes the findings back to the generator for up to `--rounds` rounds (default 3),
  keeping the best valid prompt. Each run gets its own `--max-iterations`; all of them share one
  `--total-token-budget`. A judge failure there is only a warning.
- `compare` and `calibrate` use the judge to A/B two instructions and to check it against your labels;
  see [docs/BENCHMARK.md](docs/BENCHMARK.md#related-commands).

Setup: the default endpoint is TypeSafe's cloud API (`https://api.typesafe.ai/v1`, model `jev-latest`).
**The instruction text is sent to that service**, so it is refused unless you opt in:

```toml
[judge]
allow_remote = true          # required for any non-loopback judge endpoint
# base_url = "https://api.typesafe.ai/v1"
# model = "jev-latest"
# timeout_secs = 30
```

and `export TYPESAFE_API_KEY=...` (environment only, never in files). A loopback `PROOMPT_JUDGE_BASE_URL`
needs neither, which the tests use with a mock server.

## CI integration

`validate` is fully offline and suitable for CI. `evaluate` adds an opt-in quality gate that needs the
TypeSafe API key as a CI secret. `bench` can run in CI from a `--cache` recorded locally, with JUnit output
and gates. See [docs/CI.md](docs/CI.md). Tests against a real LLM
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
model can write prompts for a larger target, and the target profile can describe another model or a
different variant of the same model. Built-in profiles are cataloged in [docs/MODELS.md](docs/MODELS.md);
additional models can be added under `PROOMPT_MODELS_DIR`.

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
- Proompt never runs external tools or commands. (`batch` only re-runs the `proompt` executable itself.)
- `batch` reads `{"id", "args"}` lines and prints `{"id", "line", "exit_code", "report", "stderr"}` per item,
  where `report` is that command's JSON report. It exits with the code of the first failing item.

## Security considerations

- **Local by default.** Non-loopback endpoints are refused unless `allow_remote = true` is set in the
  configuration file. Sending an API key over plain `http` to a non-loopback host is always refused.
  Proompt never silently falls back to another endpoint.
- HTTP proxies from the environment are ignored, redirects are not followed, and response bodies are capped
  at 4 MiB.
- Secrets are redacted in debug output, error messages, and `config show`. Error snippets from the provider
  are truncated and stripped of control characters.
- The Jev judge is opt-in: it runs only with `evaluate` or `--judge`, and a remote judge endpoint requires
  `[judge] allow_remote = true` plus `TYPESAFE_API_KEY`. The same TLS, proxy, redirect, and size rules apply.
- Context documents are wrapped and marked as untrusted data in the meta-prompt. This reduces, but cannot
  eliminate, the risk of prompt injection.
- There is no telemetry or analytics, and the code forbids `unsafe` (`#![forbid(unsafe_code)]`).

See [SECURITY.md](SECURITY.md).

## Known limitations

- **Live verification is manual and not part of CI.** The ignored `tests/live.rs` suite has been run against
  a local Qwen4-35B-A3B endpoint, but CI uses a mocked HTTP endpoint. Profile capabilities come from public
  model documentation and are reported as `configured`, never `verified`. Your serving stack or quantization
  may impose smaller limits; use `[target]` overrides to match the deployment. Quantization is never inferred
  from model names.
- **Profile guidance has not been systematically evaluated for output quality.** Qwen4 and Inkling 2 Mini
  use different heuristics, but `bench` measures instruction properties, not how well the target model
  follows them. Proompt makes no claims of measured improvement.
- **Reasoning control is applied only as prompt guidance** and is always reported as `enforced: false`.
  No provider-specific reasoning parameters are sent.
- **Reasoning models may exhaust `max_output_tokens` before producing content.** If a model spends the whole
  completion budget on hidden reasoning, Proompt retries and then exits with validation code 6. Raise
  `--max-output-tokens` (for example, to `8192`) for reasoning-heavy models.
- **Token counts are estimates** unless the provider reports them. The heuristic is one token per three
  UTF-8 bytes, so budget enforcement is conservative but not exact. If the provider does not report
  completion usage, the full `max_tokens` is charged.
- Only non-streaming chat completions are supported. Cancellation is by interrupting the process (Ctrl-C).
  Nothing is written until generation succeeds.
- TLS uses rustls with the `ring` provider. That rustls version marks `ring` as deprecated, and the `ring`
  provider has no post-quantum key exchange. For the default loopback HTTP endpoint this has no effect.
- On Windows, written files keep the default ACLs. The `0600` mode applies only on Unix.
- **The Jev judge has not been tested against the live TypeSafe API.** The request and response shapes
  follow the public documentation and are tested with a mock. Its rubric and the 0.7 default threshold are
  starting points, not calibrated for your prompts.
- Built-in profiles are cataloged in [docs/MODELS.md](docs/MODELS.md). Other OpenAI-compatible models can
  be targeted by adding a profile under `PROOMPT_MODELS_DIR`; a custom profile is only as accurate as the
  capabilities and guidance you put in it.

## Documentation

| Document | Contents |
|----------|----------|
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Design, module map, and invariants |
| [docs/MODELS.md](docs/MODELS.md) | Model profile catalog; how variants, quants, and LoRAs affect prompts |
| [docs/BENCHMARK.md](docs/BENCHMARK.md) | Benchmark suite, gates, and baselines |
| [docs/CI.md](docs/CI.md) | CI integration examples |
| [docs/JSON_SCHEMA.md](docs/JSON_SCHEMA.md) | Stable JSON output schema |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Milestones and planned work |

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md); changes are tracked in [CHANGELOG.md](CHANGELOG.md) and planned
work in [docs/ROADMAP.md](docs/ROADMAP.md).

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
