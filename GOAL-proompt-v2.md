# GOAL: proompt v2 — size-tier prompts, Linux-only CI, faster builds, aligned README

## Context (verify first, do not assume)

- Repo: `pvelati/proompt`. A Rust project with a Nix flake, GitHub Actions CI, a coverage job (`cargo-llvm-cov`) and about 192 tests.
- A previous pass added `docs/build-perf.md` and cut warm CI from about 13 min to about 4 min. Read that file first and do not redo or undo its kept changes.
- Previously **kept**: `[profile.dev] debug = "line-tables-only"`, `rust-cache` per matrix target, `CARGO_INCREMENTAL=0`, `taiki-e` prebuilt tools, flake `doCheck = false`.
- Previously **reverted (no gain)**: mold, Cranelift, dependency `opt-level=1`. Do not retry them unless the new baseline justifies it.
- Discover the actual module layout, prompt templates, CLI flags and workflows by reading the repo. Do not guess file names.

## Goal

1. Replace **per-model prompts** with **parameter-size tiers**.
2. **Drop Windows and macOS** from builds and CI for now (Linux only).
3. **Align the README** with the real behavior after these changes.
4. Make development builds and CI **faster again**, with measured results.

## 1. Size tiers instead of per-model prompts

Tiers (names fixed by me, boundaries are proposals, confirm them with me before hardcoding):

| Tier | Meaning | Proposed boundary |
|---|---|---|
| `local-small` | small local models | up to about 10B params |
| `local-medium` | mid-size local models | about 10B to 40B |
| `local-high` | large local models | above about 40B |
| `frontier` | hosted frontier models | not size-based |

Requirements:
- Prompt style depends on the **tier**, never on a model name. Remove model-specific templates and branches.
- All tier differences live in **one config table** (code or data file): context/token budget, number and size of snippets, structure strictness, instruction explicitness, verbosity. Do not scatter `if tier == ...` through the code.
- Selection: `--tier <name>` explicitly, or `--params <size>` (e.g. `7b`) that maps to a tier. Default tier: ask me.
- Backward compatibility: if old model-name options exist, map them to a tier and print a deprecation warning. Do not silently drop them.
- Rule of thumb for the tier table: small models get shorter, more explicit, more rigidly structured output; frontier models get richer context and looser structure. Treat this as a hypothesis, do not present it as proven.
- Add tests that assert tier selection, the params-to-tier mapping, the deprecation path, and that each tier's output stays within its budget. Snapshot-test one sample output per tier.
- Do not invent token budgets. Propose values, mark them as tunable, and measure actual output sizes on a sample project.

## 2. Drop Windows and macOS (for now)

- Remove Windows and macOS legs from the CI matrix, the Nix job and any release matrix. This explicitly overrides the earlier "do not touch release workflows" rule, but **only** for removing those platforms.
- Keep the Linux release job and `[profile.release]` unchanged. The Linux release binary must not change. Compare a SHA-256 or a reproducible-build check, not just file size.
- Remove platform-conditional code and docs that only exist for those targets, but do not delete portable code that merely works on them.
- Note in `docs/build-perf.md` that this removes the cache-immune macOS Nix leg that was the CI critical path, and re-measure.
- Cachix becomes optional. Re-evaluate whether it is still worth it once the macOS leg is gone.

## 3. README alignment

- Update the README to match reality: tiers, CLI flags, Linux-only support (state that Windows/macOS are paused, not removed forever), install and usage, build and test instructions.
- Verify every command in the README by running it. Remove claims you cannot verify.
- Add a short "Choosing a tier" section with the table above and the final confirmed boundaries.
- Link `docs/build-perf.md` and keep it consistent.

## 4. Faster builds: baseline, then measure each idea

Re-run the Phase 0 baseline from `docs/build-perf.md` on the current code (cold, incremental, check, `test --no-run`, `--timings`, CI duration). Then try these in order of expected gain versus risk, one at a time, keeping only what measurably helps:

1. **cargo-nextest** for tests (and `nextest archive` to build once and reuse across jobs).
2. **Path filters and job splitting**: docs-only changes skip build and test jobs; fmt, clippy and test run in parallel.
3. **Consistent `RUSTFLAGS`/toolchain across jobs** so `rust-cache` keys do not get invalidated.
4. **`cargo-hakari` (workspace-hack)** if this is a workspace, to unify feature sets and reduce rebuilds.
5. **Shallow checkout** (`fetch-depth: 1`) and avoiding unneeded installs.
6. **Prune dependencies and features** (`cargo machete`, `--timings`, `default-features = false`) and flag proc-macro-heavy crates.
7. **Pre-commit/pre-push inner loop**: `cargo check` plus `clippy` locally via `bacon` or `cargo-watch`, so CI is only a confirmation.
8. **`[profile.test]` / `[profile.dev]` tuning** only where `--timings` shows a gain (do not re-add the reverted `opt-level=1`).
9. **Crate split** of the library (the only real lever for incremental rebuilds from earlier). Propose it with expected gain, effort and risk. Do not start it without my approval.
10. **Optional, needs approval**: nightly-only options (`-Zthreads`, Cranelift retry), Cachix, merge queue to avoid duplicate CI runs.

## Rules

- Baseline first, then one change at a time, re-measuring each.
- Revert anything with no measurable gain and say so.
- Do not invent numbers. Report only what you ran. If CI cannot be run locally, list what to verify after the first PR run.
- Small, commented, revertible commits. Prefer separate commits for: tiers, platform drop, README, build speed.
- Ask me before risky or large changes (crate split, default tier, tier boundaries, removing public CLI options).

## Deliverables

1. A PR (or one PR per area) with the changes above.
2. Updated `docs/build-perf.md`: new before/after table, what changed, how to revert each change, a ranked list of further options.
3. Updated README, verified.
4. A short summary of decisions I still need to make.

## Done when

- No model-specific prompt code remains. Tiers are config-driven and tested.
- CI is Linux-only, green, and measured against the new baseline.
- README commands all run as written.
- Linux release binary and `[profile.release]` unchanged.
- fmt, clippy and all tests pass locally and in CI.
