# GOAL: Reduce Rust Build Time (Development Only)

## Objective

Reduce **development** build and feedback-loop time for this Rust project, both **locally** and in **GitHub Actions CI**.

## Out of Scope

- `[profile.release]` and any release/production workflow
- Published artifacts
- Anything that changes runtime behavior of release builds
- Nightly-only features (list them as optional extras instead, unless approved)

## Success Criteria

| Metric | Target |
|---|---|
| Local incremental rebuild | at least 30% faster, or explain why not |
| Warm-cache PR CI wall-clock | at least 40% faster, or explain why not |
| fmt / clippy / tests | all pass locally and in CI |
| Release build output and settings | unchanged |

The targets are estimates. Adjust them after Phase 0 if the baseline shows a different bottleneck.

## Rules

1. Baseline first, change nothing until it is recorded.
2. One change at a time, re-measure after each.
3. If a change gives no measurable gain, revert it and say so.
4. Every change is small, commented with the reason, and revertible.
5. Do not invent numbers. Report only measurements actually run.
6. If CI cannot be run, state what must be verified after the first PR run.
7. Ask before anything risky or large (e.g. splitting crates, big refactors).

## Phase 0: Baseline

1. Record `rustc -V`, `cargo -V`, OS, CPU cores, and whether `rust-toolchain.toml` exists.
2. Measure and save to `docs/build-perf.md`:
   - cold: `cargo clean && cargo build`
   - incremental: touch one file in the main crate, then `cargo build`
   - `cargo check` (cold and incremental)
   - `cargo test --no-run`
   - `cargo build --timings` (note slowest crates and link time)
3. Note total duration per job and cache hit/miss behavior from recent successful CI runs.
4. Summarize the bottleneck (dependencies, own crates, linking, proc-macros, or tests) before proposing changes.

## Phase 1: Local Improvements

Apply only what the baseline justifies:

- **Linker**: `mold` or `lld` via `.cargo/config.toml`, conditional per target. First check whether the installed Rust already uses lld by default on x86_64 Linux.
- **Dev profile**: `debug = "line-tables-only"` (or `0`); `split-debuginfo = "unpacked"` on macOS.
- **Dependencies**: `[profile.dev.package."*"] opt-level = 1` or `2`.
- **Dependency hygiene**: remove unused crates (`cargo machete` / `cargo udeps`), trim features with `default-features = false` where safe.
- **Inner loop**: use `cargo check` / `cargo clippy`; add `cargo-nextest` if the test suite is large.
- **sccache (optional)**: it does not cache incremental compilation, so enable locally only if it measurably helps.
- **Suggestions only**: use `cargo llvm-lines` and `--timings` to flag heavy generics or proc-macros. Do not refactor without approval.

## Phase 2: GitHub Actions CI

Edit existing workflows, do not create duplicates:

- Cache with `Swatinem/rust-cache` (set `shared-key` / `workspaces`).
- Set `CARGO_INCREMENTAL=0`. Optionally add `sccache` via `mozilla-actions/sccache-action` with `RUSTC_WRAPPER=sccache`, measuring whether it overlaps usefully with `rust-cache`.
- Install mold/lld in the job if used locally (e.g. `rui314/setup-mold`).
- Install tools with `taiki-e/install-action` instead of `cargo install`.
- Run fmt, clippy, and test as parallel jobs; avoid rebuilding the same artifacts in each.
- Add `concurrency` with `cancel-in-progress` for PRs; add path filters where safe.
- Pin action versions (SHA or major tag); keep permissions minimal.
- Use dev/test profiles in CI. Leave the release build in its own untouched workflow or job.

## Deliverables

1. A diff / PR containing `.cargo/config.toml`, `Cargo.toml` profile edits, and workflow changes.
2. `docs/build-perf.md` with:
   - before/after table (cold, incremental, check, test, CI duration)
   - what changed and why
   - how to revert each change
   - local setup instructions (e.g. installing mold)
3. A short list of further optional improvements, ranked by expected gain vs. effort and risk (including nightly-only options such as Cranelift or `-Zthreads`).

## Done When

- Success criteria above are met, or each miss is explained with data.
- All changes are documented and revertible.
- CI is green on the PR.
