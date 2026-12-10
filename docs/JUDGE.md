# Jev judge (optional)

[Jev](https://docs.typesafe.ai) by TypeSafe AI is a non-generative decision
model: it answers typed questions about an input with calibrated probabilities
instead of writing text. That makes it a fast, cheap judge, not a generator, so
Proompt uses it only to **score** instructions. It is entirely opt-in: nothing is
sent to the judge unless you run `evaluate`, `compare`, `calibrate`, or pass
`--judge`.

## What the judge returns

- Seven atomic yes/no ("noul") checks: `clear`, `specific`, `verifiable`,
  `constrained`, `self_contained`, and the inverted `contradictory` and
  `padding`. `quality` is the mean pass probability (0 to 1).
- A `kind` choice over the five instruction types; a confident mismatch with
  `--type` is a finding.
- An `overall` score on five levels, from `unusable` to `excellent`.
- `findings` lists actionable defects. `uncertain` lists answers below
  `--min-confidence` (default 0.6), so you can route them to human review.

## Where it is used

- `proompt evaluate` validates locally and then asks the judge. It exits 6 if
  validation fails or `quality < --min-quality` (default 0.7). It accepts the
  same inputs as `validate` (`--input`, `--path`, `--input-format json`,
  `--github-annotations`). A judge failure exits 5.

  ```sh
  proompt evaluate --type goal --path PROMPT.txt --min-quality 0.75 --github-annotations
  ```

- `--judge` on `generate`/`optimize`/`bundle` adds a `judgement` to the report.
  On `generate`/`optimize` it also enables search: `--candidates N` keeps the
  highest-scoring of N variants, `--strategy refine` passes the findings back for
  one round, and `--strategy reflect` passes the findings back to the generator
  for up to `--rounds` rounds (default 3), keeping the best valid prompt. Each
  run gets its own `--max-iterations`; all of them share one
  `--total-token-budget`. A judge failure there is only a warning.
- `compare` asks the judge which of two instructions is better, in both orders to
  expose position bias; `calibrate` measures how well judge scores agree with
  your own good/bad labels. See
  [Benchmarks — related commands](BENCHMARK.md#related-commands).

  ```sh
  proompt compare --type system old/SYSTEM.md new/SYSTEM.md --fail-on-regression
  proompt calibrate --labels labels.jsonl --min-quality 0.7
  ```

## Setup

The default endpoint is TypeSafe's cloud API (`https://api.typesafe.ai/v1`,
model `jev-latest`). **The instruction text is sent to that service**, so it is
refused unless you opt in:

```toml
[judge]
allow_remote = true          # required for any non-loopback judge endpoint
# base_url = "https://api.typesafe.ai/v1"
# model = "jev-latest"
# timeout_secs = 30
```

and `export TYPESAFE_API_KEY=...` (environment only, never in files). A loopback
`PROOMPT_JUDGE_BASE_URL` needs neither the key nor `allow_remote`, which is how
the test suite exercises the judge against a mock server.

The same TLS, proxy, redirect, and response-size rules that protect the generator
endpoint apply to the judge. See [Security](https://github.com/pvelati/proompt/blob/main/SECURITY.md).

## Calibration caveat

The judge has not been tested against the live TypeSafe API in CI; its request
and response shapes follow the public documentation and are tested with a mock.
Its rubric and the 0.7 default `--min-quality` threshold are starting points, not
calibrated for your prompts. Use `calibrate` against your own labels before
trusting a gate in CI. See [Known limitations](LIMITATIONS.md).