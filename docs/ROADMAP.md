# Roadmap

Proompt generates, optimizes, validates and judges instructions. **It never executes them.** Every
milestone keeps these rules: 100% safe Rust (`#![forbid(unsafe_code)]`), local-first endpoints, no
telemetry, at least 95% line coverage, and tests that never contact a real model. Live endpoint checks are
manual and local only.

Status legend: **done**, **next**, **planned**, **needs approval** (needs an explicit decision from the
owner before any work starts).

## M0: v0.1 MVP (done)

Covers GOAL.md sections 1 to 27.

- `generate`, `optimize`, `validate`, `models`, `config`, with the `single` and `refine` strategies.
- Five instruction types, the 499-character limit and the `/goal` rules.
- Token budgets, with every count labelled by its source.
- Text, Markdown and JSON output (schema "1"). Safe file writes.
- Nix flake, a native CI matrix on five targets, and docs.

## M1: v0.2 "Measure" (done, unreleased)

See CHANGELOG `[Unreleased]`.

- File history (`--history`), multi-file `validate`, and GitHub annotations.
- `bundle` (GOAL.md, ARCHITECTURE.md, extra documents and `/goal` PROMPT.txt), and YAML/JSON config.
- The Jev judge: `evaluate`, `--judge`, `compare` and `calibrate`.
- Search: `--candidates` and `--strategy reflect --rounds`. Presets, `--dry-run`, `--seed` and `--cache`.
- `bench`, with a built-in suite, baselines, drift detection, gates and JUnit output, plus `batch`.
- Line coverage of 96%, enforced at 95% in CI.

## M2: Private repository and first green CI (done)

| step | acceptance |
|------|------------|
| Create the private repository `pvelati/proompt` with personal credentials (REPO.txt) | it exists and is private |
| First push of `main`, with history already reviewed (no secrets, personal data or build artefacts) | `gitleaks git` is clean |
| Every `ci.yml` job is green: lint, five native targets, coverage, secrets, nix | all checks pass |
| Apply the REPO.txt settings (topics, security features such as secret scanning) | the settings are visible in the repository |

All steps are complete: the repository is private, `gitleaks git` is clean, every `ci.yml` job is green,
and the REPO.txt settings are applied. There are no webhooks, releases or collaborators unless the owner
asks for them.

## M3: Live validation on local hardware (next, manual)

None of this runs in GitHub CI.

1. Run `tests/live.rs` against the local Qwen4-35B-A3B endpoint:
   `PROOMPT_LIVE_BASE_URL=... cargo test --test live -- --ignored --test-threads 1`.
2. Record the model capabilities you can verify (context window, maximum output, structured output) in
   your own config, using the `configured` source.
3. `proompt bench --judge --seed 42 --cache benchmarks/cache --report benchmarks/baseline.json`. Review the
   cache, then commit the cache and the baseline so CI can replay them (docs/CI.md).
4. Label at least 40 real prompts as good or bad (20 or more of each). Run `proompt calibrate`, then set
   `--min-quality` and the suite's `judge-min-quality` values from `best_threshold`.
5. Run the live Jev test with your `TYPESAFE_API_KEY`. Fix any differences in the request or response shape.

Exit criteria: live tests pass, a committed baseline is replayed in CI, and the documented thresholds come
from calibration data.

## M4: v0.3 "Robustness" (planned)

Ordered by value:

1. **Flake-resistant gates (done).** With `--repeats N`, a case fails only when most of its repeats fail
   (ties pass). `summary.case_pass_rate` is the gate metric and has a 95% Wilson interval; suites with fewer
   than 30 cases warn that the estimate is noisy.
2. **More assertion types.** `regex` (needs the linear-time `regex` crate; it needs the owner's approval
   as a new dependency), `equals`, and `max-lines`. Add a `"schema": 1` header to suite files.
3. **Built-in suite coverage (done).** The synthetic suite has a context-injection case
   (`not-contains` on a unique canary) and at least one `optimize` case for each instruction type.
4. **Report consistency (done).** `validate` and `evaluate` fill `prompt_hash` (also per file for `--path`);
   `bundle` already hashes the generated primary artifact. Bench runs are recorded in the history index,
   with suite metadata in `request.json` and the full report in `report.json`.
5. **CLI module split.** Move the command handlers out of `src/cli.rs` into `src/commands/*.rs` with no
   change in behaviour. This keeps the rule in GOAL.md section 5 that business logic does not depend on
   CLI parsing. See docs/ARCHITECTURE.md, "Known debt".
6. **Bounded parallel bench.** `--jobs N` with `std::thread::scope`, results ordered by case ID, and the
   shared budget enforced with atomics.
7. **Model profile library (done).** `models/<family>/<variant>/profile.toml` with built-in Qwen4-35B-A3B and
   Inkling 2 Mini variants, `extends` inheritance, capability provenance, model-specific guidance,
   quantization/LoRA metadata, `PROOMPT_MODELS_DIR` for external profiles, and `models --list`.

## M5: v1.0 public release (needs approval)

These are the REPO.txt public release criteria:

- The MVP acceptance criteria pass, CI is green, a security review is done, and the history has been
  reviewed.
- There is no personal information and there are no secrets. The licence (Apache-2.0) is confirmed. The
  docs are accurate.
- Visibility is changed to public only after explicit approval.

Release engineering, which is also gated on approval:

- A tag-triggered workflow builds the five targets, attaches SHA-256 checksums and adds build provenance
  (`actions/attest-build-provenance`). It never publishes automatically to crates.io or package managers.
- JSON schema "1" is declared stable, and breaking changes require schema "2".
- A `cargo semver-checks` job for the library API.

## Not planned

- Executing generated prompts against a target model, or scoring model answers. Proompt only judges the
  instruction text.
- A GUI, a web UI, an MCP server, streaming responses, or plugins that run external commands.
- Bayesian or MIPRO-style optimization, embedding DSPy, few-shot selection from model outputs, and
  train/held-out splits over model answers. These all need prompt execution.
- Languages other than Rust, and `unsafe` code.

## Open questions for the owner

1. M2: approve creating the repository and the first push?
2. M4.2: accept `regex` as a dependency, or keep string-only assertions?
3. M5: is a public release a goal at all, and when?
