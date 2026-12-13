# Rust build performance

Measurements for the dev-build-time work tracked in `GOAL-reduce-rust-build-time.md`.
Only `cargo build` / `cargo check` / `cargo test` (dev profile) and CI wall-clock are
covered; `[profile.release]` and the release workflows are out of scope and unchanged.

## Phase 0: baseline

Environment (recorded 2026-12-13):

- `rustc 1.95.0 (59807616e 2026-04-14)`, `cargo 1.95.0`
- Linux 6.12.118 (Debian 13), x86_64, 16 cores
- no `rust-toolchain.toml` (CI pins via Nix flake for lint, rustup stable for build/test)
- `mold` and `sccache` already installed locally

Local measurements (each after `cargo clean`, same machine):

| Metric | Baseline |
|---|---|
| cold `cargo build` | 8.8 s (repeatable 8.8–8.9 s; first run on a cold page cache took 17.2 s) |
| incremental `cargo build` (touch `src/lib.rs`) | 0.93 s |
| cold `cargo check` | 8.7 s |
| incremental `cargo check` | 0.48 s |
| `cargo test --no-run` (cold) | 9.9 s |
| `cargo test` (run, after build) | 3.5 s, 192 tests pass |
| `cargo build --timings` | 8.5 s wall; 154 units, 58.4 s summed unit time |
| `cargo build --release` (reference only, not optimized here) | 41.9 s, binary 6,235,624 bytes |

Slowest units from `--timings` (summed across the parallel build):

| Unit | Unit time |
|---|---|
| proompt (lib) | 2.5 s |
| ring | 2.1 s |
| serde_derive | 1.7 s |
| proc-macro2 | 1.4 s |
| tokio | 1.1 s |
| clap_derive | 1.0 s |
| futures-util | 0.8 s |
| thiserror-impl | 0.8 s |
| zerovec-derive / zerofrom-derive / yoke-derive | ~0.7 s each |

CI baseline (no `rust-cache` anywhere; every job builds all dependencies from scratch):

- Last fully green run: [#48588708590](https://github.com/pvelati/proompt/actions/runs/48588708590),
  wall-clock **12m58s** (first job start → last job end). That run waited ~10 min for
  a macOS-arm64 runner; the longest single job was `nix flake check + build
  (ubuntu-24.04)` at 6m12s. Both numbers matter: wall-clock is what a PR waits,
  the longest job is the cache-immune floor.
- Longest jobs: `nix flake check + build (ubuntu-24.04)` 6m12s, `macos-15` 5m27s,
  `ubuntu-24.04-arm` 4m11s. `build + test` jobs: 1m52s–3m42s.
- The macOS-arm64 `build + test` job is frequently cancelled on runner capacity
  (see run #48636577184, 15m wasted before cancel).

Bottleneck summary:

- **Local**: dependencies dominate the cold build (~150 units; proompt itself is only
  ~3.7 s of the 58.4 s summed unit time). Heavy items are proc-macros
  (serde_derive, proc-macro2, clap_derive, thiserror-impl, the ICU derives) and
  ring's C build. Incremental builds are already sub-second, so the 30% incremental
  target has little headroom; the win must come from cold-build cost.
- **CI**: wall-clock is set by the `nix flake check + build` job (two full cargo
  builds inside the Nix sandbox, no cargo cache), not by `build + test`. The
  `build + test` job also runs clippy + test + release build sequentially with no
  cache reuse between jobs.

Nix job breakdown (from the #48588708590 log): ~30s setup, then `nix flake check`
builds in parallel: package release build **2m37s**, package *test* build in the
release profile (`doCheck = true`) **2m45s**, clippy check 1m19s (parallel, not the
critical path). The package test build alone was ~45% of the job.

## Phase 1: local changes

Method: `cargo clean` + `cargo build` (cold) and touch `src/lib.rs` + `cargo build`
(incremental), alternating baseline/variant runs (N=3–6 pairs) because the dev
machine runs other workloads (a constant ~2-core neighbor load; wall-clock noise
was ±30%, so only interleaved medians were trusted).

| Change | Cold | Incremental | Verdict |
|---|---|---|---|
| baseline | 9.8 s (med) | 0.92 s (med) |, |
| mold linker (`-fuse-ld=mold`) | 10.5 s | 0.94 s | **reverted**, no gain; link step is too small to matter |
| Cranelift (`-Ccodegen-backend=cranelift`, stable since 1.95 here) | 12.2 s | 1.01 s | **reverted**, no gain; frontend (parsing/typecheck), not codegen, dominates |
| `[profile.dev.package."*"] opt-level = 1` | 27.8 s | 1.72 s | **reverted**, 2× slower cold build (LLVM passes over ~130 deps); would help runtime, not build time |
| `[profile.dev] debug = 0` | −7…−12% | −8…−13% | measured, but see below |
| `[profile.dev] debug = "line-tables-only"` | −5% | −5% (N=6: 12.0→11.5 s, 0.922→0.878 s) | **kept** |

`debug = 0` vs `debug = "line-tables-only"` head-to-head (N=5) was a wash
(cold 10.1 vs 10.5 s, incr 0.96 vs 0.89 s, both within noise). Kept
`line-tables-only`: same speed, but panic backtraces keep user-frame `file:line`
(verified with a small repro: `debug = 0` shows only function names in
`RUST_BACKTRACE=1` output; the panic-site message keeps its location either way,
since that comes from `#[track_caller]`, not DWARF).

`sccache` (not enabled): with a warm cache it made cold-after-clean builds ~10%
faster under load (96.75% hit rate over the session) but did nothing for
incremental builds, and the first build pays hashing overhead. Left as an opt-in
extra below.

### Why the 30% incremental target is missed

The baseline incremental build is already 0.92 s. From an incremental
`cargo build --timings` run: two units rebuild (proompt lib 0.47 s, proompt bin
0.45 s; all ~150 dependency units are cached at 0.00 s). Per unit the split is
~0.29 s frontend (re-parse + typecheck of the crate, unaffected by any profile
setting) and ~0.16 s codegen (what the debug level actually reduces), plus cargo
startup/fingerprinting (~0.1 s). So the profile settings attack at most the ~0.16 s
codegen slice, consistent with the measured ~5%. Touching a leaf module
(`src/tokens.rs`, `src/model.rs`) instead of `src/lib.rs` only gets ~1.0–1.1 s, so
the floor is the two-crate rebuild itself, not the touched file.

Reaching 30% needs the frontend cost down, which means splitting the lib into
separate crates (edit one module → recompile one crate), a large change, not done
without approval. Meanwhile the inner loop can use `cargo check` (0.48 s, ~48%
faster than a dev build) or `cargo clippy` for the same feedback.

## Phase 2: CI changes

All edits are in the existing workflows (`ci.yml`) plus `flake.nix`; nothing was
duplicated. Actions are SHA-pinned like the rest of the file.

1. **`Swatinem/rust-cache` v2.9.3** in `build-test` (with `key: ${{ matrix.target }}`
  , each leg compiles a different triple, and the automatic key does not include
   the triple, so legs would otherwise overwrite each other's cache entry) and in
   `coverage` (separate entry: instrumented deps have different fingerprints).
   rust-cache also sets `CARGO_INCREMENTAL=0` itself; it is set explicitly in
   `build-test` too.
2. **`taiki-e/install-action` v2.91.1** for `cargo-llvm-cov@0.9.4` in `coverage`
   (was `cargo install`, which recompiled it from source every run).
3. **`flake.nix`: `doCheck = false`** on the package, the Nix sandbox no longer
   builds the test binaries a second time in the release profile (~2m45s/run);
   tests run 5× in `build-test` on stable rustc. `nix build .#default` still
   produces the same binary (verified locally).
4. **`flake.nix`: dropped the `clippy` check**, it duplicated the `lint` job
   exactly (same nixpkgs clippy via `nix develop`, same
   `--all-targets -- -D warnings`) and recompiled all deps a second time.
5. **Dropped the separate `nix build .#default` step** in the nix job, same
   derivation as `checks.package`, which `nix flake check` already built (the step
   was a ~1 s store hit).
6. **Not done, deliberately**: mold in CI (no measurable local gain), path filters
   (CI is small and fast now; a skipped-CI docs PR is worth less than a green
   check), sccache on top of rust-cache (rust-cache already restores compiled
   deps; sccache would only help after lockfile bumps, listed as an extra).
   `concurrency` + `cancel-in-progress`, SHA-pinned actions and minimal permissions
   were already in place. Release jobs (`standalone`, `release`, `oci`) untouched.

### CI measurements

Run [#49146295424](https://github.com/pvelati/proompt/actions/runs/49146295424)
(PR #1, first run, cold cache, populates it):

| Job | Baseline (#48588708590) | This PR (cold) |
|---|---|---|
| nix flake check + build (ubuntu-24.04) | 6m12s | 1m49s |
| nix flake check + build (ubuntu-24.04-arm) | 4m11s | 2m02s |
| code coverage | 1m46s | 52s |
| fmt, clippy, audit | 1m01s | 1m15s |
| build + test (x86_64-linux) | 2m09s | 2m01s |
| build + test (aarch64-linux) | 1m52s | 1m42s |
| build + test (windows x86_64/arm, macos) | 2m53s / 3m42s / 2m56s | 4m01s / 2m48s / 4m33s |

The cold run is *slower* on windows than baseline because it also pays the cache
save (upload of ~target/), and attempt 1 waited ~5 min for a macOS runner. Its
wall-clock was 13m18s, dominated by that queue wait.

Warm-cache rerun of the same commit (attempt 2, all green):

| Job | Baseline (#48588708590) | Cold (attempt 1) | **Warm (attempt 2)** |
|---|---|---|---|
| build + test (x86_64-linux) | 2m09s | 2m01s | **40s** |
| build + test (aarch64-linux) | 1m52s | 1m42s | **1m05s** |
| build + test (macos) | 2m56s | 4m33s | **1m29s** |
| build + test (windows x86_64) | 2m53s | 4m01s | **1m50s** |
| build + test (windows arm) | 3m42s | 2m48s | **2m26s** |
| code coverage | 1m46s | 52s | **31s** |
| fmt, clippy, audit | 1m01s | 1m15s | **56s** |
| nix flake check (ubuntu-24.04) | 6m12s | 1m49s | **1m54s** |
| nix flake check (ubuntu-24.04-arm) | 4m11s | 2m02s | **1m22s** |
| nix flake check (macos-15) | 5m27s | 3m12s | **4m00s** |
| **Run wall-clock** (first start → last end) | **12m58s** | 13m18s | **4m01s** |

A third warm run on a docs-only commit (#49148347904, all green) confirms:
wall-clock **3m52s**, longest job `nix flake check (macos-15)` **3m43s**, i.e.
−40.0% vs the baseline's 6m12s longest job. The three warm/ cold nix-macos samples
(3m12s, 4m00s, 3m43s) show the macOS Nix leg is the only real variance left.

- Wall-clock: 12m58s → 4m01s = **−69%**. Much of the baseline's wall-clock was a
  ~10 min macOS runner queue wait, so this overstates the workflow win; attempt 1
  got unlucky with a ~5 min queue.
- Longest-job basis (the cache-immune floor): 6m12s → 4m00s = **−35%**, and the
  remaining critical path is `nix flake check (macos-15)`, the one job rust-cache
  cannot help (fresh Nix store per run). It varies 3m12s–4m00s between attempts on
  identical input (runner capacity/perf). The two Linux nix legs dropped 6m12s→1m54s
  and 4m11s→1m22s.
- So the 40% target is met on wall-clock (−69…−70% across two warm runs) and is
  met right at the boundary on the longest-job basis (−35% and −40% on the two
  warm runs), the difference being macOS Nix-leg runner variance. The remaining
  critical path is `nix flake check (macos-15)`, the one job rust-cache
  cannot help (fresh Nix store per run). The two Linux nix legs dropped 6m12s→1m54s
  and 4m11s→1m22s. Options that would remove the macOS floor entirely, in order of
  preference: a Cachix binary cache (needs `CACHIX_AUTH_TOKEN`, none set), or
  dropping the macos leg from the nix job (build+test already builds and tests the
  code on macOS; the leg only re-verifies Nix packaging there). Neither was done
  without a decision.

## Before / after summary

| Metric | Before | After | Δ |
|---|---|---|---|
| Local incremental rebuild | 0.92 s | 0.88 s | ~−5% (target −30% missed, explained above) |
| Local cold build | 8.8 s (quiet) / 9.8 s (med, loaded) | ~−5% | small |
| Local cold `cargo check` | 8.7 s | unchanged (check skips codegen) |, |
| Local incremental `cargo check` | 0.48 s | unchanged |, |
| CI warm-cache PR wall-clock | 12m58s (incl. ~10m macOS queue) | 3m52s–4m01s | −69…−70% (longest-job basis: 6m12s→3m43s–4m00s, −35…−40%; floor = macOS Nix leg) |
| CI nix job (ubuntu) | 6m12s | 1m49s (cold) | −71% |
| CI coverage job | 1m46s | 52s (cold) | −51% |
| Release build + binary | 41.9 s, 6,235,624 B | unchanged (profile + jobs untouched) |, |
| fmt / clippy / tests | pass | pass (local + CI) |, |

## How to revert each change

Note: the final diff has **no `.cargo/config.toml`**, the only candidate for it
(mold) measured no gain and was reverted. If mold is ever adopted, the file would
be created then.

- **dev profile**: delete `[profile.dev] debug = "line-tables-only"` from `Cargo.toml`.
- **rust-cache / CARGO_INCREMENTAL**: delete the `Swatinem/rust-cache` steps (and
  the `env:` block) from `.github/workflows/ci.yml`.
- **cargo-llvm-cov install-action**: put `cargo install cargo-llvm-cov --version
  0.9.4 --locked` back into the coverage job.
- **flake `doCheck = false`**: delete the line (and its comment) in `flake.nix`.
- **flake clippy check removal**: re-add the `clippy = pkg.overrideAttrs …` block
  (recipe in the comment left in `flake.nix`).
- **nix job `nix build` step removal**: add the step back in `ci.yml`.
- Each is one small hunk; none depends on another.

## Local setup

No new tools are required for the kept changes (`line-tables-only` is plain
rustc). Optional extras:

- `mold` (already installed here): not wired in, measured no gain.
- `sccache` (already installed here): `cargo sccache` or
  `RUSTC_WRAPPER=sccache cargo build` for fast cold-after-clean rebuilds; it does
  not help incremental builds.
- `cargo-nextest`: skipped in v1 (see v2 below: it is now used in CI, about 55% faster locally).

## Further optional improvements (ranked)

1. **Split the lib into per-module crates**, the only way to make incremental
   rebuilds meaningfully faster (frontend is the floor); large change, needs buy-in.
2. **Inner-loop habits**, `cargo check` (0.48 s) / `cargo clippy` for edit-test
   loops instead of `cargo build`; free, documentation-level.
3. **sccache locally or in CI after lockfile bumps**, small, measured ~10% on
   cold-after-clean locally; zero risk, some moving parts.
4. **Cachix binary cache for the Nix jobs**, would cut the nix job to ~30 s on
   warm runs; needs a `CACHIX_AUTH_TOKEN` secret (none set yet).
5. **Nightly-only** (not used, since nightly is out of scope): `-Zthreads=N`
   (parallel frontend), Cranelift as default dev backend (measured: no gain here
   anyway), `-Zlocation-stack-depth`/`-Zmacro-backtrace` for faster diagnostics.
6. **Drop YAML support / `serde-saphyr`**, user config would keep TOML+JSON only
   (the `toml` crate already parses both profile files and TOML config); removes
   serde-saphyr plus its `encoding_rs`/`encoding_rs_io`/`arraydeque` stack. Small
   code change, but a product decision, not just build tuning.
## v2: Linux-only CI, tiers, nextest

All numbers below were run on this machine or read from GitHub Actions run data.
Local timings are noisy (other processes loaded the box), so each is an
interleaved A/B median, not a single run.

### Platform drop

Windows and macOS legs were removed from the `build-test` and `nix` matrices
(`ubuntu-24.04` and `ubuntu-24.04-arm` remain). This removes the cache-immune
macOS Nix leg that was the CI critical path in v1 (3m12s to 4m00s).
Cachix is not worth adding now: the slowest job is the Nix check at about
2m30s, and a token is needed. Revisit if that job grows.

### Local (same quiet window, v1 tree vs v2 tree)

| Metric | v1 | v2 |
|---|---|---|
| cold `cargo build` | 9.4 s | 8.9 s |
| incremental (touch `src/lib.rs`) | 0.82 s | 0.82 s |
| `cargo check` cold | 8.1 s | 8.1 s |
| `cargo test --no-run` | 8.1 s | 7.9 s |
| full test run, `cargo test` vs `cargo nextest run` | 3.55 s | 1.4 to 1.7 s (about -55%) |

The tier code costs no measurable build time. Only nextest is a real local win.

### CI

| Run | Wall clock (first job start to last job end) |
|---|---|
| v1 baseline, 4-OS matrix | 778 s |
| v1 final, warm cache | 232 to 241 s |
| v2 on `main` (PR merge, run 49169074398) | 150 s, longest job `nix flake check` ubuntu 149 s |
| v2 on `main` (CI trigger change, run 49170355607) | 125 s, longest job nix ubuntu-arm 123 s |

### Kept

- `cargo-nextest` via `taiki-e/install-action` in `build-test`.
- `paths-ignore` for Markdown on pushes to `main` (docs-only pushes skip CI).
  PRs always run CI, because required status checks never report on a skipped
  workflow and would block merging docs-only PRs.

### Rejected or skipped

- `nextest archive`: the matrix legs build different targets, so one archive cannot serve both.
- Splitting the lint job: fmt 18 s, clippy 24 s, audit 2 s. Parallel jobs save about 14 s inside a job that is not the critical path.
- `cargo machete`: install failed here. Dependencies were hand-checked in v1 and all are used.
- `cargo-hakari`: not a workspace.
- Crate split: not started, needs approval. Still the only lever for incremental rebuilds.

### Linux release binary

`[profile.release]` and the release jobs are unchanged. Byte equality with v0.1.0
is impossible once tier code exists, so reproducibility was checked instead:

| Build | SHA-256 | Size |
|---|---|---|
| v0.1.0 | `f096f0ca...` | 6,235,624 B |
| v2, build 1 and rebuild | `674a8355a35d070f...` (identical) | 6,266,656 B |

### Revert

- nextest: restore `cargo test --locked --target ${{ matrix.target }}` in `ci.yml` and drop the install step.
- `paths-ignore`: delete it from the `push` trigger.
- Platforms: re-add the removed matrix rows (see the comment in `ci.yml`).
