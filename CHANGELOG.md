# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

Pushing a `v*` tag builds the standalone binaries and publishes a GitHub Release;
the released version then gets a dated section in this file.

## [Unreleased]

### Added

- Size tiers: prompt style and default budgets now follow the parameter-size tier (`local-small`,
  `local-medium`, `local-high`, `frontier`) instead of the model profile. Select with `--tier`,
  `--params <size>` (e.g. `7b`), or `[target] tier`; `proompt models` shows the effective tier. All
  tier differences live in one tunable table (`src/tier.rs`); one sample system prompt per tier is
  snapshotted under `tests/snapshots/` (refresh: `PROOMPT_REFRESH_SNAPSHOTS=1 cargo test`).

### Changed

- Windows and macOS are paused for v2: the CI build+test and Nix matrices are Linux-only (the code
  stays portable), and the release/standalone jobs were already Linux-only. The Windows `%APPDATA%`
  config fallback is removed; re-add it if Windows returns.
- Profile `guidance` no longer feeds the generator prompt (tier guidance does); it remains profile
  metadata shown by `proompt models`.

### Deprecated

- `[target] profile` for prompt style: a profile-only config maps its family to a tier and prints a
  deprecation warning instead of failing. The profile still provides capabilities.

## [0.1.0] - 2026-12-10

### Added

- Standalone release binaries: statically linked musl builds for Linux x86_64/aarch64, static CRT for
  Windows x86_64/aarch64, and macOS binaries (system libraries only). The `standalone` CI job builds
  them on manual runs (workflow artifacts) and on `v*` tags, where they are published in a GitHub
  Release. The Nix package is unchanged.
- Container image (OCI): `v*` tags also publish `ghcr.io/pvelati/proompt` for `linux/amd64` and
  `linux/arm64`, built `FROM scratch` from the same verified static Linux binary (`docker/Dockerfile`).
- Model profiles under `models/<family>/<variant>/profile.toml`, with built-in Qwen4-35B-A3B and Inkling 2
  Mini variants, inheritance via `extends`, capability provenance, model-specific guidance, quantization and
  descriptive LoRA adapter metadata. Select with `[target] profile`; add or override profiles with
  `PROOMPT_MODELS_DIR`. New `models --list`; `models` now shows family/variant, adapter, notes and guidance.
  Reports use the profile id as `target_model`. The full catalog and guidance on how variants, quants, and
  LoRAs affect prompt engineering are in `docs/MODELS.md`.
- The built-in benchmark suite now includes an injection-resistance case and an `optimize` case for each
  instruction type. `validate` and `evaluate` reports include stable hashes for prompt text, including
  per-file hashes for `--path`.
- `validate --path FILE` (repeatable) validates several prompt files in one offline run, reports per-file
  results in a new `files` array, and exits 6 if any file is invalid.
- `validate --github-annotations` emits GitHub Actions `::error` annotations on stderr.
- `validate --input-format json` accepts `{"input": "..."}`.
- Opt-in, file-based run history (`--history DIR`, `PROOMPT_HISTORY_DIR`, or `[history] dir`), with
  `--no-history` and the `history list|show` command. Reports gain a `history_entry` field.
- `docs/CI.md` with CI integration examples, and manual-only live endpoint tests (`tests/live.rs`).
- `bundle` command: generates `GOAL.md`, `ARCHITECTURE.md`, extra documents (`--doc NAME[=PURPOSE]`), and a
  validated `/goal` `PROMPT.txt` that points to them, sharing one token budget; nothing is written unless
  every file succeeds.
- Optional Jev (TypeSafe AI) judge: `evaluate` command with `--min-quality` and `--min-confidence` gates,
  `--judge` on `generate`/`optimize`/`bundle`, and a judge-driven refinement round with `--strategy refine`.
  New `[judge]` configuration, `TYPESAFE_API_KEY` and `PROOMPT_JUDGE_BASE_URL`; remote judge endpoints
  require `allow_remote = true`. Reports gain a `judgement` field.
- Configuration files may be YAML (`.yaml`/`.yml`) or JSON (`.json`) as well as TOML, with the same schema.
- Licensed under Apache-2.0.
- Search with the judge: `--candidates N` (stylistic variants, best judged wins) and
  `--strategy reflect --rounds N` (judge findings fed back until quality stops improving). Reports gain a
  `search` array.
- `--preset light|medium|heavy`, `--dry-run` cost estimates (`estimate` field), `--seed`, and a
  request/response `--cache DIR` for reproducible replays.
- Reports gain `prompt_hash`, `reported_models` and `seed`; history index entries gain `prompt_hash`.
- `bench` command: benchmarks the optimizer on a JSON Lines suite (built-in synthetic suite included) with
  offline assertions, optional judge scores, `--repeats`, baselines with regression and model-drift
  detection, `--fail-under`/`--max-drop` gates, JUnit XML, and GitHub annotations. Instructions are never
  executed. See `docs/BENCHMARK.md`. Bench runs can be stored in the run history with `--history DIR` (or
  `[history] dir`) and skipped with `--no-history`; reports gain `history_entry`.
- Flake-resistant bench gates: with `--repeats N`, a case fails only when most repeats fail; `summary` gains
  the case-level `case_pass_rate` and a 95% Wilson interval, gates and baseline deltas use the case-level
  rate, and suites below 30 cases warn that their estimates are noisy.
- `compare` (pairwise judge preference in both orders, to expose position bias), `calibrate` (judge
  agreement with human labels: accuracy, F1, kappa, AUC, best threshold), and `batch` (JSON Lines of
  commands in, JSON Lines of results out).
- `generate` and `optimize` commands for natural, system, user, project, and goal instructions, with
  artifacts `PROMPT.txt`, `SYSTEM.md`, `USER.md`, `PROJECT.md`, `GOAL.md`, and `CONTEXT.md`.
- Built-in Qwen4-35B-A3B target profile with capability provenance (`verified`, `configured`, `unknown`).
- OpenAI-compatible provider (non-streaming chat completions, model listing) with a loopback-only default
  policy.
- Primary-prompt character limit (default 499) with a correction loop and explicit failure.
- Optimization controls: reasoning, verbosity, depth, objective, and strategy (`single`, `refine`).
- Token management: input, output, and total budgets plus an iteration limit, with reported or estimated
  labelling.
- `validate`, `models [--check]`, and `config show|path|init` commands.
- Text, Markdown, and versioned JSON output (schema `"1"`) with stable exit codes.
- TOML configuration with XDG paths and precedence CLI > env > file > defaults.
- Nix flake (package, checks, dev shell), `shell.nix`, and GitHub Actions CI.
- Native CI builds and tests for Linux (x86_64, aarch64), macOS (aarch64), and Windows (x86_64, aarch64).
- Windows configuration fallback to `%APPDATA%\proompt\config.toml`.

### Changed

- `--max-iterations` now limits each optimization run; search candidates and rounds are separate runs
  that share `--total-token-budget`.

- CI enforces at least 95% line coverage (`cargo llvm-cov`).
- Minimum supported Rust version is now 1.89 (required by the YAML parser).

### Fixed (pre-release review)

- Long suite paths no longer push the pass rate out of a bench history preview.
- CI uses `nix develop` on macOS (the runner Bash is too old for `nix-shell`) and the provider test
  accepts a Windows connection timeout as well as a refused connection.
- `batch` could recurse when an item put a global flag before `batch` (for example `["-q", "batch"]`).
  Items are now parsed with the real argument parser, and children carry `PROOMPT_IN_BATCH=1`. The
  parent's `--model`, `--quiet` and `--verbose` are forwarded as well as `--config`.
- A judge outage no longer passes `judge-min-quality` assertions: they fail with "the judge returned no
  score" (they are still skipped without `--judge`).
- `--cache` stores a response only after it parses, so a malformed reply is never replayed.
- `--cache` with `--repeats N` keeps N distinct samples (one cache scope per repeat).
- Baseline comparisons cover only cases present in both runs and list `missing_cases`; `--max-drop` fails
  when any baseline case did not run. A run stopped by
  `--max-total-tokens` is `incomplete` and fails any gate. `--max-cases` changes the suite hash.

