# Contributing to Proompt

Proompt is in private development. `GOAL.md` defines the MVP scope. Planned work is in
[docs/ROADMAP.md](docs/ROADMAP.md), and the module layout and the invariants every change must keep are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Proompt never executes the instructions it generates.

## Environment

Use the pinned Nix toolchain. You do not need a global Rust installation.

```sh
nix develop        # or: nix-shell
```

## Before you open a pull request

Run all of these and make sure they pass:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo llvm-cov --locked --summary-only --fail-under-lines 95   # needs cargo-llvm-cov + llvm-tools-preview
cargo audit
gitleaks dir --redact .
nix flake check
nix build
```

## Rules

- Safe Rust only. `#![forbid(unsafe_code)]` is enforced.
- Keep dependencies to a minimum. Justify every new crate and check its license and advisories.
- Tests use synthetic data and the mocked HTTP server in `tests/common`. They must not need a running LLM,
  network access, or credentials.
- Every behaviour change comes with tests. CI fails when line coverage drops below 95%; the uncovered
  remainder is I/O failure paths that cannot be triggered deterministically from safe Rust.
- Never commit secrets, personal information, company-specific details, or private infrastructure
  references. Use generic placeholders such as `127.0.0.1` and `sk-synthetic-...`.
- Do not claim model capabilities or benchmark improvements without evidence. Unverified capabilities stay
  `unknown`.
- Keep the JSON output schema backward compatible within `schema_version` `"1"`. Update
  `docs/JSON_SCHEMA.md` and `CHANGELOG.md` with any user-visible change.
- Review your Git diff before you commit.
