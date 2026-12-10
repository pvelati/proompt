# Proompt

Proompt is a local-first command-line tool that generates and optimizes AI instructions (prompts) for
OpenAI-compatible models. It uses a model you run locally behind an OpenAI-compatible HTTP API — Ollama,
llama.cpp `llama-server`, vLLM, or LM Studio — and describes each target model with a profile that carries
capabilities and model-specific instruction guidance.

Proompt is written in safe Rust. It has no telemetry and makes no network requests other than the ones you
configure. It is terminal-only: no GUI, no interactive prompts, stable exit codes, and stable JSON output.

## Highlights

- **Generate and optimize** instructions of five types (`natural`, `system`, `user`, `project`, `goal`),
  with reasoning, verbosity, depth, objective, and strategy controls.
- **Model-aware**: built-in profiles for Qwen4-35B-A3B and Inkling 2 Mini (including quantization and
  serving variants), extensible to other models and LoRAs.
- **Reproducible and budgeted**: `--dry-run`, `--seed`, `--cache`, token budgets, and a `prompt_hash` per run.
- **Quality gates**: an offline `validate`, an optional Jev judge `evaluate`, and `bench` with baselines.
- **Local by default**: non-loopback endpoints are refused unless you opt in, and API keys come only from
  the environment.

## Quick start

```sh
proompt generate --input "Write a prompt that summarises a changelog for end users"
```

## Where to go next

- [Usage](USAGE.md) — the full command reference, controls, and exit codes.
- [Configuration](CONFIGURATION.md) — the config file, environment variables, and endpoints.
- [Model profiles](MODELS.md) — the profile catalog and how variants, quants, and LoRAs affect prompts.
- [Benchmarks](BENCHMARK.md) and [CI integration](CI.md) — gating instruction quality in CI.

> This book is generated from the [`docs/`](https://github.com/pvelati/proompt/tree/main/docs) folder of
> the [proompt repository](https://github.com/pvelati/proompt). The project front page is in the
> repository [README](https://github.com/pvelati/proompt#proompt).