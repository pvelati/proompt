# JSON output schema (version "1")

`--format json` writes exactly one JSON object to stdout. Diagnostics always go to stderr. Within schema
version `"1"`, fields are only ever added, never removed or renamed. Unless noted otherwise, every field
listed here is always present, and absent values are `null`.

## Common types

**TokenCount**

```json
{ "value": 123, "kind": "reported" }
```

`kind` is one of:

- `reported`: reported by the provider.
- `estimated`: a heuristic of one token per three UTF-8 bytes; not exact.
- `mixed`: combines reported and estimated values.
- `partial`: reported for only some requests, so `value` is a lower bound.
- `unavailable`: `value` is `null`.

**Capability**

```json
{ "value": true, "source": "configured" }
```

`source` is one of `verified`, `configured`, `unknown`. When `source` is `unknown`, `value` is `null`.

**Error**

```json
{ "code": "timeout", "message": "...", "exit_code": 5 }
```

| `code`               | exit |
|----------------------|------|
| `config`             | 3    |
| `input`              | 4    |
| `provider`           | 5    |
| `timeout`            | 5    |
| `malformed_response` | 5    |
| `validation`         | 6    |
| `budget_exhausted`   | 7    |
| `file_exists`        | 8    |
| `output`             | 8    |

## `generate`, `optimize`, `bundle`, `validate`, `evaluate`

| field                     | type                       | notes                                                         |
|---------------------------|----------------------------|---------------------------------------------------------------|
| `schema_version`          | string                     | `"1"`                                                         |
| `proompt_version`         | string                     | e.g. `"0.1.0"`                                                |
| `command`                 | string                     | `generate`, `optimize`, `bundle`, `validate`, `evaluate`      |
| `status`                  | string                     | `ok` or `error`                                               |
| `instruction_type`        | string \| null             | `natural`, `system`, `user`, `project`, `goal`                |
| `target_model`            | string \| null             | target profile id (`qwen4-35b-a3b/base`)                      |
| `generator_model`         | string \| null             | model name sent to the endpoint                               |
| `artifacts`               | Artifact[]                 | empty when no valid instruction was produced                  |
| `validation`              | Validation \| null         | validation of the primary prompt                              |
| `estimated_prompt_tokens` | TokenCount \| null         | estimate for the primary prompt; `null` if none was produced  |
| `controls`                | Controls \| null           | effective optimization controls                               |
| `reasoning`               | Reasoning \| null          | how the reasoning setting was applied                         |
| `usage`                   | Usage \| null              | aggregated token usage                                        |
| `requests`                | RequestRecord[]            | one entry per LLM request                                     |
| `stop_reason`             | string \| null             | see below                                                     |
| `assumptions`             | string[]                   | assumptions reported by the generator                         |
| `warnings`                | string[]                   | also printed to stderr unless `--quiet`                       |
| `written_files`           | string[]                   | paths written with `--output`                                 |
| `files`                   | FileValidation[]           | per-file results of `validate --path` (otherwise empty); each includes its own `prompt_hash` |
| `history_entry`           | string \| null             | history entry directory, when history is enabled             |
| `judgement`               | Judgement \| null          | Jev judgement of the primary prompt (`evaluate`, `--judge`)   |
| `prompt_hash`             | string \| null             | `fnv1a64:<16 hex>` hash of the primary prompt; for `validate`/`evaluate`, the input text (first file for `--path`) |
| `reported_models`         | string[]                   | distinct model names the endpoint reported, in order          |
| `seed`                    | int \| null                | sampling seed sent to the generator (`--seed`)                |
| `search`                  | Attempt[]                  | every candidate and round when the judge drives a search      |
| `estimate`                | Estimate \| null           | worst-case cost (`--dry-run` only)                            |
| `error`                   | Error \| null              | set when `status` is `error`                                  |

**Artifact**: `{ "name": "PROMPT.txt", "role": "primary" | "auxiliary", "content": "..." }`

**Validation**: `{ "valid": bool, "char_count": int, "max_prompt_chars": int, "issues": [{ "code", "message" }] }`

**FileValidation**: `{ "path": "...", "validation": Validation, "estimated_prompt_tokens": TokenCount, "prompt_hash": "fnv1a64:...", "judgement": Judgement | null }`

Issue codes are `empty`, `too_long`, `missing_goal_prefix`, `goal_without_objective`, and `nul_character`.
`char_count` counts Unicode scalar values.

**Controls**: `{ "reasoning", "verbosity", "depth", "objective", "strategy" }` (lowercase strings)

**Reasoning**: `{ "requested": "high", "application": "prompt_guidance" | "none", "native_control": Capability, "enforced": false }`

In v0.1, `enforced` is always `false`.

**Usage**:

```json
{
  "requests": 1,
  "input_tokens": TokenCount, "output_tokens": TokenCount,
  "reasoning_tokens": TokenCount, "total_tokens": TokenCount,
  "budget_used": 1234,
  "max_input_tokens": null, "max_output_tokens": 2048, "total_token_budget": null,
  "note": "..."
}
```

**RequestRecord**:

```json
{
  "purpose": "generate" | "correct" | "review" | "document",
  "max_tokens": 2048,
  "input_tokens": TokenCount, "output_tokens": TokenCount,
  "reasoning_tokens": TokenCount, "total_tokens": TokenCount,
  "budget_charged": 1234,
  "valid": true | false | null,
  "issues": [ ... ]
}
```

**stop_reason** is one of `validated`, `iteration_limit`, `budget_exhausted`, `input_limit`, `timeout`,
`provider_error`.

**FileValidation**

```json
{ "path": "prompts/a.md", "validation": Validation, "estimated_prompt_tokens": TokenCount, "judgement": Judgement | null }
```

**Judgement** (from the Jev judge; probabilities and confidences are in [0, 1]):

```json
{
  "model": "jev-1.14.0",
  "quality": 0.86,
  "overall": { "score": 3.2, "levels": 5, "label": "good", "confidence": 0.8 },
  "detected_type": { "instruction_type": "goal", "confidence": 0.9, "matches_declared": true },
  "checks": [
    { "name": "clear", "question": "...", "pass_probability": 0.93, "passed": true, "confidence": 0.93 }
  ],
  "findings": ["Completion is not verifiable; add acceptance criteria or a check the model must pass."],
  "uncertain": ["constrained"],
  "usage": { "input_tokens": 120, "output_tokens": 0 } | null
}
```

`checks` are, in order, `clear`, `specific`, `verifiable`, `constrained`, `self_contained`, `contradictory`,
and `padding`. For the last two, `pass_probability` is already inverted (the probability that the defect is
absent). `quality` is the mean `pass_probability`. `overall.label` is one of `unusable`, `poor`, `adequate`,
`good`, `excellent`. `uncertain` names answers whose confidence is below `--min-confidence`.

**Attempt** (one optimization run in a search):

```json
{ "stage": "candidate" | "round", "index": 1, "variant": "..." | null, "valid": true,
  "quality": 0.82 | null, "findings": 2, "prompt_hash": "fnv1a64:..." | null, "selected": false,
  "error": "..." | null }
```

Exactly one attempt has `selected: true` when a valid instruction is returned.

**Estimate** (`--dry-run`; nothing is sent, `status` is `ok`, `artifacts` and `requests` are empty):

```json
{ "optimization_runs": 1, "max_requests": 3, "first_request_input_tokens": 602,
  "max_output_tokens_per_request": 2048, "worst_case_tokens": 12558, "judge_requests": 0, "note": "..." }
```

**bundle**: `instruction_type` is `goal`; `artifacts` lists `PROMPT.txt` (primary) and then each document
(auxiliary) in generation order; `requests` covers the document requests (`purpose: "document"`) followed by
the prompt requests.

**evaluate**: like `validate`, plus `judgement` (single input) or `files[].judgement` (`--path`). `error`
(exit 6) is set if validation fails or `quality` is below `--min-quality`.

With `--path`, the top-level `validation` and `estimated_prompt_tokens` are `null` and each file is
reported in `files`; `error.message` lists the invalid files.

`validate` and `evaluate` make no generator requests. Its `usage`, `reasoning`, and `stop_reason` are `null`, and `requests` is
empty.

## `bench`

```json
{
  "schema_version": "1", "proompt_version": "0.1.0", "command": "bench",
  "status": "passed" | "failed" | "dry-run",
  "suite": { "name": "builtin:default" | "path/to/suite.jsonl", "hash": "fnv1a64:...", "cases": 11 },
  "generator_model": "...", "target_model": "qwen4-35b-a3b", "reported_models": ["..."],
  "controls": Controls, "judge": false,
  "summary": { "cases": 11, "runs": 11, "passed": 9, "pass_rate": 0.818,
               "case_passes": 9, "case_pass_rate": 0.818,
               "pass_rate_ci_low": 0.482 | null, "pass_rate_ci_high": 0.971 | null,
               "valid_rate": 1.0, "mean_quality": 0.81 | null, "mean_chars": 312.4 | null,
               "requests": 14, "budget_used": 23000 },
  "runs": [ CaseRun ],
  "baseline": Comparison | null,
  "gate_failures": ["pass rate 0.800 is below --fail-under 0.900"],
  "incomplete": false,
  "estimate": Estimate | null,
  "warnings": [],
  "history_entry": "/path/to/history/20260101T120000Z-0000" | null
}
```

`pass_rate` counts every run, so repeats count separately. `case_pass_rate` counts cases: a case passes when
at least half of its repeats pass, so it fails only when most repeats fail. The gates use the case-level
rate. `pass_rate_ci_low` and `pass_rate_ci_high` are the 95% Wilson score interval for `case_pass_rate`;
both are `null` when no case ran. A suite with fewer than 30 cases adds a warning because its rate estimate
is noisy.

`status` is `failed` only when a gate failed (exit 6). `history_entry` is set when `--history` recorded the
run. `incomplete` is true when `--max-total-tokens`
stopped the run early; any gate then fails. A `judge-min-quality` assertion is `skipped` without `--judge`
and `failed` (detail `"the judge returned no score"`) when the judge was enabled but returned nothing. With `--dry-run`, `summary` is zeroed, `runs` is
empty, and `estimate` is set.

**CaseRun**:

```json
{ "case": "goal-cli-flag", "type": "goal", "mode": "generate" | "optimize", "repeat": 1,
  "valid": true, "passed": true, "quality": 0.84 | null, "chars": 210 | null,
  "prompt_hash": "fnv1a64:..." | null, "requests": 1, "budget_used": 1500,
  "assertions": [{ "assertion": "contains \"dry-run\"", "status": "passed" | "failed" | "skipped", "detail": null }],
  "error": "..." | null, "reported_models": ["..."] }
```

**Comparison** (`--baseline`):

```json
{ "compared_cases": 10, "baseline_pass_rate": 0.9, "pass_rate_delta": -0.1, "quality_delta": -0.02 | null,
  "missing_cases": [], "regressed_cases": ["..."], "improved_cases": [], "suite_changed": false,
  "model_drift": "..." | null }
```

Rates and deltas cover only the cases present in both runs and use the case-level majority rule.
`missing_cases` lists baseline cases that did not run this time.

`--junit FILE` writes one `<testcase>` per run; a failed run gets a `<failure>` naming the failed assertions or the error.

## `compare`

```json
{
  "schema_version": "1", "proompt_version": "0.1.0", "command": "compare", "status": "ok" | "failed",
  "instruction_type": "system",
  "baseline": { "path": "old.md", "validation": Validation },
  "candidate": { "path": "new.md", "validation": Validation },
  "verdict": "baseline" | "candidate" | "tie" | "inconsistent",
  "regression": false,
  "pairwise": {
    "model": "jev-...",
    "a_first": { "preferred": "a" | "b" | "tie", "confidence": 0.9 },
    "b_first": { "preferred": "a" | "b" | "tie", "confidence": 0.8 },
    "consistent": true, "winner": "a" | "b" | "tie" | null, "confidence": 0.85
  }
}
```

`a` is the baseline and `b` the candidate in both orders. `status` is `failed` (exit 6) only with
`--fail-on-regression`.

## `calibrate`

```json
{
  "schema_version": "1", "proompt_version": "0.1.0", "command": "calibrate", "status": "ok",
  "labels": "labels.jsonl", "judge_model": "jev-latest",
  "metrics": {
    "samples": 40, "good": 20, "bad": 20, "threshold": 0.7,
    "confusion": { "true_good": 17, "false_good": 4, "true_bad": 16, "false_bad": 3 },
    "accuracy": 0.825, "precision": 0.81, "recall": 0.85, "f1": 0.83, "kappa": 0.65, "auc": 0.9,
    "best_threshold": { "threshold": 0.66, "kappa": 0.7 } | null,
    "mean_quality_good": 0.82, "mean_quality_bad": 0.55
  },
  "samples": [{ "id": "line-1", "label": "good" | "bad", "quality": 0.8 }]
}
```

Metrics that are undefined for the data (for example `kappa` with only one label class) are `null`.

## `batch`

`batch` always prints JSON Lines, one object per input item:

```json
{ "id": "a" | null, "line": 1, "exit_code": 0, "report": { ... } | null, "stderr": "..." }
```

`report` is the item's own JSON report (as if run with `--format json`), or `null` when the item could not
be run or printed no JSON. The process exits with the first non-zero item exit code, or 0. Items cannot
run `batch` (even behind global flags) and cannot set `--format`. The parent's `--config`, `--model`,
`--quiet` and `--verbose` are forwarded unless the item sets its own.

## `models`

```json
{
  "schema_version": "1", "proompt_version": "0.1.0", "command": "models", "status": "ok",
  "endpoint": "http://127.0.0.1:11434",
  "target": {
    "tier": "local-medium",
    "tier_params": "about 10B to 40B parameters",
    "profile": {
      "id": "qwen4-35b-a3b/base", "family": "qwen4-35b-a3b", "variant": "base",
      "display_name": "Qwen4-35B-A3B (base)", "provider_model": "qwen4-35b-a3b",
      "adapter": null, "native_reasoning_control": Capability, "context_window": Capability,
      "max_output_tokens": Capability, "structured_output": Capability, "quantization": Capability,
      "guidance": ["..."], "notes": "...", "sources": ["..."]
    },
    "availability": { "listed": true | false | null, "source": "verified" | "unknown" }
  },
  "generator": { "name": "...", "availability": { "listed": ..., "source": ... } }
}
```

`availability` is `verified` only after `--check` has queried `GET /models`.

`models --list --format json` returns `profiles` (built-in and external ids, sorted) and `models_dir`
(string or null) without loading the configuration or contacting an endpoint.

## `history list` / `history show`

```json
{
  "schema_version": "1", "proompt_version": "0.1.0", "command": "history", "status": "ok",
  "history_dir": "/path/to/history",
  "entries": [
    { "id": "20260101T120000Z-0000", "timestamp": "2026-01-01T12:00:00Z",
      "command": "generate" | "optimize" | "bundle" | "bench",
      "status": "ok" | "error" | "passed" | "failed", "instruction_type": "goal" | null,
      "valid": true | false | null, "char_count": 42 | null, "error_code": "..." | null,
      "preview": "first 120 characters", "prompt_hash": "fnv1a64:..." | null }
  ],
  "skipped_lines": 0
}
```

`history show ID` returns the same header plus `id`, `request` (the stored `request.json`), and `report`
(the stored `report.json`, schema `"1"`). A `bench` entry stores suite metadata in `request.json` and a
complete bench report in `report.json`; its instruction fields are `null`.

## `config show`

This command writes the effective configuration as an object with `config_file`, `provider`, `target`,
`optimization`, `limits`, `history` (`{"dir": string | null}`), and `judge` (`base_url`, `model`, `api_key`,
`timeout_secs`, `allow_remote`). API keys are never included; `provider.api_key` and `judge.api_key` are
`"set (redacted)"` or `"not set"`.

## Errors

When a command fails in JSON mode, stdout still contains a report with `status: "error"` and a populated
`error` object. The exceptions are argument-parsing errors (exit 2), which the argument parser prints as
text, and unexpected internal failures (exit 1).
