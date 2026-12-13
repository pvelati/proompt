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
  wall-clock **6m12s**.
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