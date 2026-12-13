<p align="center">
  <img src="assets/logo.svg" alt="Proompt" width="112">
</p>

# Proompt

Proompt is a local-first command-line tool that generates and optimizes AI instructions (prompts) for
OpenAI-compatible models. It uses a model you run locally behind an OpenAI-compatible HTTP API, such as
Ollama, llama.cpp `llama-server`, vLLM, or LM Studio. Prompt style follows the target's parameter-size
tier (`local-small`, `local-medium`, `local-high`, `frontier`); the model profile carries capabilities
(provider model, context window, output limits) and can be extended or replaced for other models,
variants, and LoRAs.

Proompt is written in safe Rust. It has no telemetry and makes no network requests other than the ones you
configure.

> Status: v0.1.0 released. Licensed under Apache-2.0.

## What it does

- `generate`, turn a natural-language request into an instruction.
- `optimize`, improve an existing instruction while keeping its intent.
- `bundle`, generate a complete agent hand-off (`GOAL.md`, `ARCHITECTURE.md`, `PROMPT.txt`, and extras).
- `validate` / `evaluate`, an offline instruction check, plus an optional quality gate with the Jev judge.
- `bench`, benchmark the optimizer on synthetic tasks with baselines and CI gates (instructions are never run).
- `models` / `config`, inspect the target tier and model profile, and the effective configuration.

Five instruction types, reasoning/verbosity/depth/objective/strategy controls, token budgets, reproducible
runs (`--dry-run`, `--seed`, `--cache`), opt-in file-based history, and stable JSON output. The full
command reference, exit codes, and recipes are in [docs/USAGE.md](docs/USAGE.md).

## Quick start

```sh
# Generate a prompt (printed to stdout)
proompt generate --input "Write a prompt that summarises a changelog for end users"

# Pick the prompt-style tier explicitly, or by parameter size (--params 7b -> local-small)
proompt generate --tier local-high --input "Write a prompt that summarises a changelog for end users"

# Write the artifacts for a goal instruction to a directory
echo "Plan a refactor of the parser module" | proompt generate --type goal --output ./out

# Optimize an existing system prompt using a context document
proompt optimize --type system --input - --file notes.md < SYSTEM.md

# Show the target tier and profile, and check the endpoint
proompt models --check
```

## Installation

Standalone binaries, a single file with no runtime dependencies (Linux: statically linked against
musl). Windows and macOS builds are paused for v2 (see Supported platforms):

| Platform        | Artifact                             |
|-----------------|--------------------------------------|
| Linux x86_64    | `proompt-x86_64-unknown-linux-musl`  |
| Linux aarch64   | `proompt-aarch64-unknown-linux-musl` |

They are attached to the GitHub Release for each `v*` tag; the `standalone` CI job also builds them on
manual workflow runs (kept as 30-day artifacts).

Container image (OCI), `v*` tags also publish `ghcr.io/pvelati/proompt` for `linux/amd64` and
`linux/arm64`. The image is `FROM scratch` and packages the same verified static Linux binary, so it has
no shell, libc, or other runtime dependencies:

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

## Supported platforms

| OS      | architectures      | CI (native runner)                         |
|---------|--------------------|--------------------------------------------|
| Linux   | x86_64, aarch64    | `ubuntu-24.04`, `ubuntu-24.04-arm` (+ Nix) |

Windows and macOS are **paused for v2**, not removed forever: the code stays portable, but CI and the
release matrices are Linux-only for now.

NixOS is the primary development platform. Every CI target runs clippy, the full test suite, a release
build, and a smoke test natively; a separate job fails if line coverage drops below 95%.

## Size tiers

Prompt style depends on the target's parameter-size **tier**, never on the model name. All tier
differences, token budgets, snippet sizes, structure strictness, instruction explicitness, verbosity -
live in one table in `src/tier.rs` and are tunable.

### Choosing a tier

| Tier | Meaning | Parameter range | Prompt budget (chars) | Example models |
|------|---------|-----------------|----------------------|----------------|
| `local-small` | small local models | up to about 10B | 349 | Llama 3.1 8B, Qwen3 4B, Gemma 3 4B |
| `local-medium` | mid-size local models (**default**) | about 10B to 40B | 499 | Qwen3 32B, Gemma 3 27B, Mistral Small 24B |
| `local-high` | large local models | above about 40B | 799 | Llama 3.3 70B, Qwen3 235B-A22B, gpt-oss-120b |
| `frontier` | hosted frontier models | not size-based | 1199 | Claude, GPT-5, Gemini 2.5 Pro |

Pick a tier explicitly or by size:

```sh
proompt generate --tier local-high --input "..."   # explicit
proompt generate --params 7b --input "..."         # 7b -> local-small
```

or set `[target] tier = "local-medium"` in the config file. The default tier is `local-medium`,
matching the default target profile (`qwen4-35b-a3b/base`, 35B). Old configs that select a model by
`[target] profile` still work: the profile family is mapped to a tier and a deprecation warning is
printed. `proompt models` shows the effective tier.

The rule of thumb behind the table, small models get shorter, more explicit, more rigidly structured
instructions; frontier models get richer context and looser structure, is a hypothesis, not a proven
law. The budgets are tunable starting points; one sample system prompt per tier is snapshotted in
`tests/snapshots/`.

## Model profiles

Profiles carry **capabilities**, not prompt style: provider model name, context window, output limits,
structured-output support, quantization, and LoRA metadata (`adapter`; Proompt never loads or applies
adapters). Built-in profiles exist for two families, Qwen4-35B-A3B (verbose; 1,048,576-token context,
131,072-token max output) and Inkling 2 Mini (looped transformer; 1,048,576-token context, 65,536-token
max output), each with common quantization and serving variants. Add or override profiles under
`PROOMPT_MODELS_DIR`.

The full catalog, the `profile.toml` format, and how variants, quants, and LoRAs are handled are in
[docs/MODELS.md](docs/MODELS.md); the selection mechanics are in
[docs/CONFIGURATION.md](docs/CONFIGURATION.md).

## Documentation

The full documentation is published at **<https://pvelati.github.io/proompt/>**. The same pages live in
[`docs/`](docs/):

| Document | Contents |
|----------|----------|
| [docs/USAGE.md](docs/USAGE.md) | Command reference, controls, exit codes, history, bundles, agent use |
| [docs/CONFIGURATION.md](docs/CONFIGURATION.md) | Config file, environment variables, endpoints, profile selection |
| [docs/MODELS.md](docs/MODELS.md) | Model profile catalog; variants, quants, and LoRAs |
| [docs/JUDGE.md](docs/JUDGE.md) | Optional Jev judge scoring |
| [docs/BENCHMARK.md](docs/BENCHMARK.md) | Benchmark suite, gates, and baselines |
| [docs/CI.md](docs/CI.md) | CI integration examples |
| [docs/JSON_SCHEMA.md](docs/JSON_SCHEMA.md) | Stable JSON output schema |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Design, module map, and invariants |
| [docs/LIMITATIONS.md](docs/LIMITATIONS.md) | Known limitations |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Milestones and planned work |

Build and CI performance notes (baselines, measurements, how to revert each change):
[docs/build-perf.md](docs/build-perf.md).

## Security

**Local by default.** Non-loopback endpoints are refused unless you opt in, API keys are accepted only from
the environment, secrets are redacted, and there is no telemetry. See [SECURITY.md](SECURITY.md) and
[docs/LIMITATIONS.md](docs/LIMITATIONS.md).

## Development

NixOS is the primary development platform:

```sh
nix develop          # cargo, rustc, rustfmt, clippy, cargo-audit, gitleaks, mdbook
nix flake check      # build + tests, clippy (-D warnings), rustfmt check
```

See [CONTRIBUTING.md](CONTRIBUTING.md); changes are tracked in [CHANGELOG.md](CHANGELOG.md) and planned
work in [docs/ROADMAP.md](docs/ROADMAP.md).

## License

Licensed under the [Apache License, Version 2.0](LICENSE).