# Using Proompt in CI

Proompt is non-interactive, has stable exit codes, and can emit JSON, so it fits into CI pipelines. Use
it in two ways:

1. **Offline validation (recommended for every CI run).** `proompt validate` never contacts an endpoint.
   It checks prompt files against the instruction rules (the character limit, the `/goal ` prefix, and
   so on) and fails the job with exit code 6 if any file is invalid.
2. **Generation or optimization (opt-in, self-hosted only).** `generate` and `optimize` need an
   OpenAI-compatible endpoint. Run them only on a runner that can reach your **own** local endpoint (for
   example a self-hosted runner with llama.cpp, vLLM, or Ollama). Never put model endpoints or keys in a
   public workflow.

3. **Quality gate with the Jev judge (opt-in, needs a secret).** `proompt evaluate` validates offline and
   then scores each prompt with Jev (TypeSafe AI). The prompt text is sent to TypeSafe's API, so use it
   only for prompts you are allowed to share with that service.

Tests against a real LLM endpoint are **manual and local only**. They are not part of this repository's
GitHub CI (see [Manual live tests](#manual-live-tests)).

## Offline validation

```sh
proompt validate --type system --path prompts/review.md --path prompts/triage.md
proompt validate --type goal --path goals/release.txt --format json > proompt-report.json
```

- `--path FILE` is repeatable. Pass explicit paths; Proompt never walks directories, but your shell can
  expand globs (`--path` must precede each file, for example
  `for f in prompts/*.md; do args+=(--path "$f"); done`).
- `--github-annotations` writes `::error file=...` lines to **stderr**, so GitHub shows the issues inline
  on the pull request while stdout stays a clean report (text or JSON).
- `--max-prompt-chars N` or `[limits] max_prompt_chars` changes the limit (default 499).
- Exit codes: `0` all valid, `6` at least one invalid, `4` unreadable or non-UTF-8 file, `3` invalid
  configuration.

### GitHub Actions example

```yaml
name: prompts
on:
  pull_request:
    paths: ["prompts/**"]
permissions:
  contents: read
jobs:
  validate:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@<pinned-sha>
        with:
          persist-credentials: false
      # Install proompt from your own release artifact or build it:
      - run: cargo install --locked --git https://github.com/pvelati/proompt --tag v0.1.0
      - name: Validate prompts
        shell: bash
        run: |
          args=()
          for f in prompts/*.md; do args+=(--path "$f"); done
          proompt validate --type system --github-annotations --format json "${args[@]}" > proompt-report.json
```

### Generic CI (GitLab, Jenkins, and others)

```sh
proompt validate --type natural --path prompt.txt --format json --quiet > report.json
status=$?
jq -r '.files[] | select(.validation.valid | not) | .path' report.json
exit "$status"
```

## Quality gate with `evaluate` (opt-in)

```yaml
      - name: Judge prompts
        shell: bash
        env:
          TYPESAFE_API_KEY: ${{ secrets.TYPESAFE_API_KEY }}
        run: |
          printf 'judge:\n  allow_remote: true\n' > proompt-ci.yaml
          args=()
          for f in prompts/*.md; do args+=(--path "$f"); done
          proompt evaluate --config proompt-ci.yaml --type system --min-quality 0.75 \
            --github-annotations --format json "${args[@]}" > proompt-eval.json
```

- Exit `6` when any file fails validation or scores below `--min-quality` (default 0.7); exit `5` if the
  judge cannot be reached or answers malformed data; exit `3` if the remote judge was not allowed or
  `TYPESAFE_API_KEY` is missing.
- Findings become `::error` annotations when the quality gate fails, and `::warning` annotations
  otherwise. Answers below `--min-confidence` are flagged as uncertain for human review.
- Do not run it on `pull_request` workflows from forks: secrets are not available there, by design.
- This repository's own CI never calls Jev or any LLM endpoint.

## Benchmarks in CI

`proompt bench` checks the optimizer on a suite (see [BENCHMARK.md](BENCHMARK.md)). It needs a generator
endpoint, so the hosted runner cannot run it live. Record locally and replay in CI instead:

```sh
# Locally, against your own endpoint: record every request and response, and store a baseline.
proompt bench --suite benchmarks/default.jsonl --seed 42 --cache benchmarks/cache --report benchmarks/baseline.json
```

```yaml
      - name: Benchmark (replayed from the committed cache; no endpoint is contacted)
        run: |
          proompt bench --suite benchmarks/default.jsonl --seed 42 --cache benchmarks/cache \
            --baseline benchmarks/baseline.json --max-drop 0.05 --fail-under 0.8 \
            --junit bench.xml --github-annotations --format json > bench.json
```

- A replay matches requests byte for byte, including the endpoint URL and model. Use the same
  configuration and suite. Any change to the meta-prompt or suite produces new requests, which then need
  a live endpoint: run it locally, then commit the updated cache and baseline.
- Exit `6` only when a gate (`--fail-under`, `--max-drop`) fails; failed runs become `::warning`
  annotations, gate failures become `::error` annotations.
- `--dry-run` prints the worst-case request and token count without sending anything.
- The cache holds request and response bodies, never credentials. Review it before committing.

## Generation and optimization in CI (self-hosted only)

Use this only on infrastructure you control, with an endpoint on the runner's loopback interface (Proompt
refuses non-loopback endpoints unless `allow_remote = true`).

```sh
export PROOMPT_BASE_URL=http://127.0.0.1:8080/v1
proompt optimize --type system --input - --strategy refine --max-iterations 3 \
  --total-token-budget 20000 --output build/prompts --history build/proompt-history \
  --format json --quiet < prompts/review.md > build/optimize-report.json
```

- `--total-token-budget` and `--max-iterations` bound the cost of every job.
- `--history DIR` keeps a reviewable file trail of each run (see the README); archive it as a build
  artifact if you want to compare runs over time.
- Commit the optimized prompt only after a human has reviewed it.

## Manual live tests

`tests/live.rs` contains end-to-end tests against a real endpoint. They are `#[ignore]`d, so `cargo test`
and CI skip them. Run them locally:

```sh
PROOMPT_LIVE_BASE_URL=http://127.0.0.1:8080/v1 PROOMPT_LIVE_MODEL=qwen4-35b-a3b \
  cargo test --test live -- --ignored --test-threads 1
```

Without `PROOMPT_LIVE_BASE_URL`, the ignored tests return immediately without checking anything.

The live Jev judge test sends one synthetic prompt to TypeSafe's API and needs your key:

```sh
TYPESAFE_API_KEY=... cargo test --test live live_jev_judge -- --ignored
```
