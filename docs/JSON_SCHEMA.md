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

## `generate`, `optimize`, `validate`

| field                     | type                       | notes                                                         |
|---------------------------|----------------------------|---------------------------------------------------------------|
| `schema_version`          | string                     | `"1"`                                                         |
| `proompt_version`         | string                     | e.g. `"0.1.0"`                                                |
| `command`                 | string                     | `generate`, `optimize`, `validate`                            |
| `status`                  | string                     | `ok` or `error`                                               |
| `instruction_type`        | string \| null             | `natural`, `system`, `user`, `project`, `goal`                |
| `target_model`            | string \| null             | target profile id (`qwen4-35b-a3b`)                           |
| `generator_model`         | string \| null             | model name sent to the endpoint                               |
| `artifacts`               | Artifact[]                 | empty when no valid instruction was produced                  |
| `validation`              | Validation \| null         | validation of the primary prompt                              |
| `estimated_prompt_tokens` | TokenCount \| null         | always `estimated`                                            |
| `controls`                | Controls \| null           | effective optimization controls                               |
| `reasoning`               | Reasoning \| null          | how the reasoning setting was applied                         |
| `usage`                   | Usage \| null              | aggregated token usage                                        |
| `requests`                | RequestRecord[]            | one entry per LLM request                                     |
| `stop_reason`             | string \| null             | see below                                                     |
| `assumptions`             | string[]                   | assumptions reported by the generator                         |
| `warnings`                | string[]                   | also printed to stderr unless `--quiet`                       |
| `written_files`           | string[]                   | paths written with `--output`                                 |
| `error`                   | Error \| null              | set when `status` is `error`                                  |

**Artifact**: `{ "name": "PROMPT.txt", "role": "primary" | "auxiliary", "content": "..." }`

**Validation**: `{ "valid": bool, "char_count": int, "max_prompt_chars": int, "issues": [{ "code", "message" }] }`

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
  "purpose": "generate" | "correct" | "review",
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

`validate` makes no requests. Its `usage`, `reasoning`, and `stop_reason` are `null`, and `requests` is
empty.

## `models`

```json
{
  "schema_version": "1", "proompt_version": "0.1.0", "command": "models", "status": "ok",
  "endpoint": "http://127.0.0.1:11434",
  "target": {
    "profile": {
      "id": "qwen4-35b-a3b", "display_name": "Qwen4-35B-A3B", "provider_model": "qwen4-35b-a3b",
      "native_reasoning_control": Capability, "context_window": Capability,
      "max_output_tokens": Capability, "structured_output": Capability, "quantization": Capability
    },
    "availability": { "listed": true | false | null, "source": "verified" | "unknown" }
  },
  "generator": { "name": "...", "availability": { "listed": ..., "source": ... } }
}
```

`availability` is `verified` only after `--check` has queried `GET /models`.

## `config show`

This command writes the effective configuration as an object with `config_file`, `provider`, `target`,
`optimization`, and `limits`. The API key is never included; `provider.api_key` is `"set (redacted)"` or
`"not set"`.

## Errors

When a command fails in JSON mode, stdout still contains a report with `status: "error"` and a populated
`error` object. The exceptions are argument-parsing errors (exit 2), which the argument parser prints as
text, and unexpected internal failures (exit 1).
