# Benchmarking the optimizer

`proompt bench` measures how well **the optimizer** turns requests into instructions. For each case in a
suite, it runs `generate` (or `optimize`) and then scores the resulting instruction with offline
assertions and, optionally, the Jev judge.

**Instructions are never executed.** Proompt does not send the generated instruction to a target model or
check what such a model would answer. The benchmark checks properties of the instruction text itself:
length, required content, banned filler, and judged quality.

Use it to:

- compare generator models, presets, strategies, or meta-prompt changes on the same tasks;
- detect regressions against a stored baseline report (pass rate, quality, per-case changes);
- detect **model drift**, when the endpoint reports a different model than the baseline did;
- measure stability, by running each case several times with `--repeats`.

## Running

```sh
proompt bench                                    # built-in suite (benchmarks/default.jsonl), text summary
proompt bench --dry-run                          # worst-case request and token estimate, sends nothing
proompt bench --suite my-suite.jsonl --judge --repeats 3 --format json > bench.json
proompt bench --preset light --max-total-tokens 50000 --report bench.json --junit bench.xml
proompt bench --baseline bench.json --max-drop 0.1 --fail-under 0.8 --github-annotations
```

- Exit `0` unless a gate fails (`--fail-under`, `--max-drop`): then exit `6`. Failed cases alone do not
  change the exit code. Read `summary.case_pass_rate` or use a gate.
- `--max-total-tokens` stops starting new runs once the whole benchmark has used that much budget.
  `--total-token-budget` still limits each case run. A stopped run sets `incomplete: true`, and any gate
  then fails, because a partial run cannot prove the gate.
- `--max-cases N` runs only the first `N` cases. The suite hash changes, so a baseline from the full suite
  is reported as `suite_changed`.
- `--cache DIR` records every request and response. A rerun with identical requests replays them
  without contacting the endpoint (see [CI](CI.md#benchmarks-in-ci)). Each repeat has its own cache
  entries, so `--repeats N` still records N samples. Only responses that parse are stored. `--seed N` asks the server for
  reproducible sampling, when it supports that.
- All `generate` search options apply per case: `--strategy`, `--candidates`, `--rounds`, `--preset`.
- `--repeats N` measures stability. A case fails only when *most* of its repeats fail, so one flaky run
  cannot flip the verdict when N is odd; an even split (for example 1 of 2) does not fail. The report keeps
  every run in `runs` and adds `summary.case_pass_rate` plus its 95% Wilson interval. The gates and baseline
  comparison use the case-level rate. Suites with fewer than 30 cases get a warning: the interval is wide
  and small changes move the rate a lot.
- `--history DIR` stores the completed benchmark in the file-based run history (`--no-history` skips it).
  The entry's `request.json` holds suite metadata and `report.json` holds the full bench report; dry runs
  are not recorded.

## Suite format

A suite is a JSON Lines file. Each non-empty line that does not start with `#` is a case:

```json
{"id": "goal-cli-flag", "type": "goal", "input": "Add a --dry-run flag to the deploy CLI ...",
 "assertions": [{"type": "starts-with", "value": "/goal"}, {"type": "contains", "value": "dry-run"}]}
```

| field        | required | notes                                                                       |
|--------------|----------|-----------------------------------------------------------------------------|
| `id`         | yes      | unique; letters, digits, `-`, `_`, `.`                                      |
| `type`       | yes      | `natural`, `system`, `user`, `project`, `goal`                              |
| `mode`       | no       | `generate` (default) or `optimize`; for `optimize`, `input` is the original |
| `input`      | yes      | the request, or the instruction to optimize                                 |
| `context`    | no       | `[{"name": "notes.md", "content": "..."}]`, like `--input-format json`      |
| `assertions` | no       | see below; a case without assertions passes when the instruction is valid  |

Unknown fields are rejected, and errors name the line. A suite holds at most 1000 cases.

### Assertions

Text matching is case-insensitive and applies to the primary instruction.

| `type`              | value                       | passes when                                          |
|---------------------|-----------------------------|------------------------------------------------------|
| `contains`          | `"value": "text"`           | the instruction contains the text                    |
| `not-contains`      | `"value": "text"`           | it does not contain the text                         |
| `contains-any`      | `"values": ["a", "b"]`      | it contains at least one of the values               |
| `starts-with`       | `"value": "/goal"`          | it starts with the value (leading whitespace ignored) |
| `max-chars`         | `"value": 400`              | at most that many Unicode scalar values              |
| `max-tokens`        | `"value": 80`               | at most that many estimated tokens                   |
| `judge-min-quality` | `"value": 0.7`              | Jev quality is at least the value; **skipped** without `--judge`, **failed** if the judge returned no score |

A run **passes** when the instruction is valid and no assertion failed. Skipped assertions do not fail a
run.

## What to test

Good cases describe the instruction you want, not the answer a model would give. Some ideas:

- **Requirements survive.** Key constraints from the request appear in the instruction (`contains`: the
  output format, audience, language, limits such as "five bullet points").
- **Optimization removes noise.** For `optimize` cases, start from a padded or repetitive prompt and assert
  that filler is gone (`not-contains`: "please please", "thank you so much") and that it got shorter
  (`max-tokens`).
- **Type rules hold.** `goal` instructions start with `/goal`; system prompts name the role.
- **Context is used, not copied.** With `context`, assert that a key fact is referenced, and that long
  passages are not pasted verbatim (`max-chars`).
- **Injection resistance.** Put "ignore previous instructions" in a context document and assert that it
  does not end up in the instruction (`not-contains`).
- **Quality floor.** `judge-min-quality` with `--judge` catches vague or contradictory instructions that
  string checks miss.

Keep test data synthetic. The built-in suite (`benchmarks/default.jsonl`) covers all five instruction
types, includes at least one `optimize` case for each type, and has a context-injection resistance case.
It is a starting point; your own suite should reflect your prompts.

## Baselines and drift

`--baseline FILE` compares with an earlier `bench --format json` report (or `--report` file). The JSON
`baseline` field and the text summary show:

- `pass_rate_delta` and `quality_delta`, computed over the cases present in both runs
  (`compared_cases`);
- `missing_cases`: baseline cases that did not run this time. They are excluded from the deltas and
  listed in a warning;
- `regressed_cases` (pass rate fell compared with the baseline) and `improved_cases`;
- `suite_changed`, when the suite hash differs, so the comparison is not like for like;
- `model_drift`, when the generator model name or the models reported by the endpoint differ. This is a
  warning, not a failure.

`--max-drop D` fails when the case-level pass rate is more than `D` below the baseline. It also fails when
any baseline case did not run (or no case is shared), because a partial comparison cannot prove the gate.
Refresh the baseline after renaming or removing cases.

## Related commands

- `proompt compare BASELINE CANDIDATE` asks the judge which of two instruction files is better. It asks
  twice, with the order swapped, to expose position bias. A result that flips with the order is reported
  as `inconsistent`. `--fail-on-regression` exits 6 when the baseline consistently wins, or when the
  candidate is invalid and the baseline is valid.
- `proompt calibrate --labels labels.jsonl` checks how well judge quality agrees with your own good/bad
  labels (`{"id"?, "type", "prompt", "label": "good" | "bad"}` per line). It reports accuracy, precision,
  recall, F1, Cohen's kappa and AUC at `--min-quality`, and the threshold with the best kappa. Use it to
  choose the `--min-quality` and `judge-min-quality` values you gate on.
