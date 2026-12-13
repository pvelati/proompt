# Architecture

Proompt is a single Rust crate: a library (`src/lib.rs`) holding all business logic and a thin binary
(`src/main.rs` plus `src/cli.rs`) that parses arguments and wires commands together. The library does
not depend on clap. The whole crate uses `#![forbid(unsafe_code)]`.

## Invariants

These hold for every command. Tests protect them; do not weaken them.

1. **Instructions are never executed.** The generator writes and rewrites instructions. Jev scores the
   instruction *text*. No code path sends a generated instruction to a target model as a system or user
   prompt.
2. **Local first.** Endpoints must be loopback unless `allow_remote = true` is set in a config file.
   Proxies are ignored, redirects are not followed, response bodies are capped at 4 MiB, and an API key is
   never sent over plain `http` to a non-loopback host.
3. **Validation is local and authoritative.** Every primary instruction passes through
   `validation::validate_prompt`. An invalid result is never reported as success (exit 6).
4. **Bounded cost.** `max_iterations` limits each optimization run. `total_token_budget` is shared by all
   runs of one command. `bench --max-total-tokens` caps a whole benchmark. `--dry-run` sends nothing.
5. **Safe output.** Nothing is overwritten without `--force`. All targets are checked before anything is
   written. Writes are atomic through a temp file with mode `0600` on Unix. Only file names, never paths
   or contents, of context documents reach history.
6. **Stable machine interface.** JSON schema "1" (docs/JSON_SCHEMA.md) and exit codes 0 to 8 are a
   compatibility surface.

## Module map

```
            main.rs ─▶ cli.rs (clap, dispatch, rendering choices, exit codes)
                          │
   ┌──────────────┬───────┼──────────┬──────────┬───────────┬──────────┐
 bench.rs     bundle.rs  search.rs  calibrate  history.rs  input.rs  output.rs
   │  │          │        │    │       │
 suite.rs        │        │  judge.rs ─┘        (output renders reports;
   │             ▼        ▼    │                 bench/judge/search types)
   └────────▶ optimizer.rs ◀───┘
                │      │
        provider.rs  validation.rs  tokens.rs  model.rs  config.rs  hash.rs  error.rs
```

| module          | responsibility |
|-----------------|----------------|
| `config`        | Loads TOML, YAML or JSON config, the environment, and CLI overrides (precedence CLI > env > file > defaults). Holds `Preset` and the control enums. |
| `model`         | Built-in and external `models/<family>/<variant>/profile.toml` profiles with inheritance, capability provenance (`unknown`, `configured`, `verified`), quantization and adapter metadata. Capabilities only since v2: prompt style lives in `tier`. |
| `tier`          | Parameter-size tiers (`local-small`/`local-medium`/`local-high`/`frontier`): the single `TIER_TABLE` of prompt-style and budget differences, `--params` size mapping, and the legacy profile-to-tier mapping. |
| `provider`      | Blocking OpenAI-compatible client with the endpoint policy, `seed`, the reported model, and the optional verbatim request/response cache. |
| `tokens`        | Reported versus estimated token accounting (one token per three bytes). |
| `validation`    | Character limit, `/goal` rules and NUL checks. Pure functions. |
| `optimizer`     | One optimization run: meta-prompt, correction loop, `refine` self-review, budget enforcement, `Estimate`, style `VARIANTS`. |
| `judge`         | Jev client: rubric checks (`evaluate`), findings, and pairwise `compare` in both orders. |
| `search`        | Judge-guided search over optimizer runs: candidates, then `refine`/`reflect` rounds. Keeps the best valid result. |
| `bundle`        | Multi-document hand-off (GOAL.md, ARCHITECTURE.md, extra documents, then a `/goal` PROMPT.txt). |
| `suite`         | Benchmark suite parsing, assertions and the built-in suite (`benchmarks/default.jsonl`). |
| `bench`         | Runs a suite through `optimizer` or `search`, then handles summaries, baseline comparison, drift, gates, JUnit and rendering. |
| `calibrate`     | Label parsing, confusion matrix, F1, kappa, AUC and best threshold. Pure. |
| `history`       | Append-only `index.jsonl` plus one directory per run. |
| `input`         | Explicit input sources only: `--input`, stdin, and `--file`. It never walks directories. |
| `output`        | The `Report` type, text/Markdown/JSON rendering, and safe artifact writes. |
| `hash`          | Stable FNV-1a 64 hashes (`fnv1a64:...`) for reports, the cache and suites. |
| `error`         | `Error` and its exit-code mapping. |

## Data flow

- **generate / optimize.** `cli` builds the `Config` and the `OptimizeRequest`. Without `--judge`, it
  calls `optimizer::run`. With `--judge`, it calls `search::run`, which repeats optimizer runs and Jev
  judgements. Then `cli` fills the `Report` (hash, models, seed), writes artifacts if requested, records
  history, and renders the report.
- **bench.** `suite::parse` (or the built-in suite) produces cases, `bench::run` produces an `Execution`
  (runs, warnings, `incomplete`), and `BenchReport::new` summarizes it. `bench::finalize` then does the
  baseline comparison (over shared cases only), the warnings and the gates. `cli` only does I/O and
  rendering. Repeats after the first use their own cache scope, so a cache never collapses repeats.
  Optional `--report` and `--junit` files follow.
- **compare / calibrate.** These only read files and call Jev. They never call the generator.
- **batch.** It re-runs the `proompt` executable once per item, with `--format json` and null stdin. It
  never runs other programs. Items are parsed with the real argument parser, so `batch` cannot hide behind
  global flags, and children get `PROOMPT_IN_BATCH=1`, which makes a nested `batch` refuse to start.

## Testing strategy

- Unit tests next to the code cover pure logic: validation, assertions, metrics, hashing, rendering and
  config.
- `tests/cli.rs` runs the real binary against `tests/common/mod.rs::MockServer`. That is a loopback HTTP
  mock with scripted responses that returns 500 once its queue runs out, so every request is accounted
  for.
- `tests/live.rs` holds `#[ignore]`d tests against real endpoints. They are manual and local only, never
  run in CI.
- Coverage uses `cargo llvm-cov`, with a CI gate of 95% of lines. The test runner keeps
  `LLVM_PROFILE_FILE` so child processes are counted. Paths left uncovered are I/O failures that safe Rust
  cannot trigger deterministically.

## Known debt

- `src/cli.rs` (about 1,500 lines) contains the argument structs and all command handlers. The handlers
  mostly glue library calls together, but report assembly and rendering choices live there too. Planned
  fix (ROADMAP M4.5): move them to `src/commands/<name>.rs` with no change in behaviour.
- `batch` starts one process per item, which is simple and isolated but not fast. It is capped at 1,000
  items.
- Bench runs are sequential (ROADMAP M4.6).
