# Usage

How to run Proompt: the commands, their controls, input and output rules, exit
codes, run history, bundles, and how to drive it from another program. The full
flag list for any command is `proompt <command> --help`; this page is the guided
tour. For the JSON output format see [JSON output schema](JSON_SCHEMA.md), and
for continuous integration see [CI integration](CI.md).

## Commands

| Command | Purpose |
|---------|---------|
| `generate` | turn a natural-language request into an instruction |
| `optimize` | improve an existing instruction while keeping its intent |
| `validate` | offline check of an instruction (length, `/goal` prefix, NUL bytes) |
| `evaluate` | `validate` plus an optional [Jev judge](JUDGE.md) quality gate |
| `bundle` | generate a complete agent hand-off (GOAL, ARCHITECTURE, extra docs, PROMPT) |
| `bench` | benchmark the optimizer on a suite of synthetic tasks; never executes them |
| `compare` | ask the judge which of two instructions is better, in both orders |
| `calibrate` | measure how well judge scores agree with your own good/bad labels |
| `batch` | run many commands from JSON Lines, one JSON result per line |
| `models` | show the selected tier and [target model profile](MODELS.md); `--list`, `--check` |
| `history` | list/show runs recorded in the file-based history |
| `config` | `show`, `path`, `init` — inspect or create configuration |

## Instruction types

`--type` selects what you are writing and which artifact is primary:

| `--type`  | primary artifact | notes                                                     |
|-----------|------------------|-----------------------------------------------------------|
| `natural` | `PROMPT.txt`     | default                                                   |
| `system`  | `SYSTEM.md`      |                                                           |
| `user`    | `USER.md`        |                                                           |
| `project` | `PROJECT.md`     |                                                           |
| `goal`    | `PROMPT.txt`     | always starts with `/goal `, plus an auxiliary `GOAL.md`  |

`CONTEXT.md` is emitted only when context documents were supplied.

## Quick start

```sh
# Generate a natural-language prompt (printed to stdout)
proompt generate --input "Write a prompt that summarises a changelog for end users"

# Read the request from stdin and write artifacts to a directory
echo "Plan a refactor of the parser module" | proompt generate --type goal --output ./out

# Optimize an existing system prompt using an explicit context document
proompt optimize --type system --input - --file notes.md < SYSTEM.md

# Offline validation (no network)
proompt validate --type goal --input "/goal Ship the parser rewrite"
```

## Input sources

Input comes from `--input TEXT`, `--input -` (stdin), or stdin when it is not a
terminal. Proompt never prompts interactively. Context comes only from files you
pass explicitly with `--file` (regular UTF-8 files, at most 1 MiB each and 16 in
total). Proompt never walks directories, and only the file *name*, not the path,
is sent to the model. With `--input-format json` the request itself is JSON on
stdin (see [Agent integration](#agent-integration)).

## Controls and budgets

### Size tiers

Prompt style and the default budgets follow the target's parameter-size tier,
never the model name: `local-small` (up to about 10B), `local-medium` (about
10B–40B, the default), `local-high` (above about 40B), and `frontier` (hosted,
not size-based). Select with `--tier <name>`, `--params <size>` (e.g. `7b`), or
`[target] tier` in the config file. Old `[target] profile` names still work:
they map to a tier with a deprecation warning. The tier table (budgets,
structure strictness, explicitness, verbosity) is one tunable table in
`src/tier.rs`; the README has the "Choosing a tier" table.

### Controls

Optimization controls: `--reasoning off|low|medium|high|auto`, `--verbosity`,
`--depth`, `--objective`, and `--strategy single|refine|reflect`. Presets bundle
sensible defaults:

```sh
proompt generate --input "..." --reasoning high --verbosity minimal --depth deep \
  --optimization tokens --strategy refine --max-prompt-chars 400 \
  --max-output-tokens 1024 --total-token-budget 8000 --max-iterations 3

# Or let a preset choose:
proompt generate --input "..." --preset light|medium|heavy
```

The primary prompt has a hard character limit (499 Unicode scalar values by
default for the default `local-medium` tier; each tier has its own budget, and
`--max-prompt-chars` overrides it). Proompt validates every result: if a candidate is
invalid it requests a correction when the iteration and token budgets allow,
otherwise it fails with exit code 6 and never returns an invalid instruction as
if it succeeded.

Every count is labelled `reported` (by the provider), `estimated`, `mixed`,
`partial`, or `unavailable`. Token limits (`--max-input-tokens`,
`--max-output-tokens`, `--total-token-budget`) and `--max-iterations` are
enforced; exhaustion exits with code 7.

## Reproducibility and cost

```sh
# Estimate the worst-case request and token cost without sending anything
proompt generate --input "..." --preset heavy --dry-run

# Request reproducible sampling and replay identical requests from disk
proompt generate --input "..." --seed 42 --cache .proompt/cache
```

`--dry-run` prints the worst-case request and token estimate. `--seed N` asks the
provider for reproducible sampling (not every server honours it). `--cache DIR`
records and replays exact request/response pairs. Reports carry a `prompt_hash`
and the `reported_models` the endpoint answered with.

## Search with the judge

With `--judge` (see [Jev judge](JUDGE.md)), Proompt can search over candidates
and improvement rounds:

```sh
# Three candidates, then up to three judge-driven improvement rounds
proompt generate --input "..." --judge --candidates 3 --strategy reflect --rounds 3
```

`--candidates N` generates up to five stylistic variants and keeps the one the
judge scores highest. `--strategy reflect --rounds N` feeds the judge findings
back for up to N rounds and stops as soon as quality stops improving. The
report's `search` array lists every attempt.

## Exit codes

| code | meaning                                                  |
|------|----------------------------------------------------------|
| 0    | success                                                  |
| 1    | internal error                                           |
| 2    | usage error (invalid arguments)                          |
| 3    | configuration error (including refused remote endpoints) |
| 4    | input error                                              |
| 5    | provider error, timeout, or malformed response           |
| 6    | validation failed                                        |
| 7    | token budget exhausted                                   |
| 8    | output error, including refusal to overwrite files       |

## Output and file writing

Diagnostics and warnings go to stderr (`--quiet` suppresses warnings, `--verbose`
adds detail); stdout carries only the result. `--format text|markdown|json`
selects the result format.

Existing files are never overwritten unless you pass `--force`. Without it,
Proompt checks every target before writing anything. Files are written atomically
through a temporary file with mode `0600`.

## Run history

History is opt-in and stored only in files, never in a database or a remote
service. Enable it with `--history DIR`, `PROOMPT_HISTORY_DIR`, or
`[history] dir` (precedence CLI > env > file); `--no-history` skips one run.
Every `generate`/`optimize`/`bundle` and completed `bench` run, including failed
ones, creates:

```text
DIR/index.jsonl                 one JSON line per run (id, timestamp, command, type, status, validity, preview)
DIR/<id>/request.json           input, instruction type, controls, models, context file names
DIR/<id>/report.json            the full JSON report
DIR/<id>/artifacts/<name>       every generated artifact
```

```sh
proompt generate --type goal --input "ship the parser" --history .proompt/history
proompt history --history .proompt/history list --type goal
proompt history --history .proompt/history show 20260101T120000Z-0000
```

A `bench` entry stores suite metadata (name, hash, case count) in `request.json`
and the full benchmark report in `report.json`; it has no artifacts. Dry runs are
not recorded, and a failed gate is still a completed run. Ids look like
`20260101T120000Z-0000` (UTC). Context file *contents* are not stored, only their
names, but the input text is — treat the history directory as sensitive if your
inputs are. Files are created with mode `0600` and directories with `0700` on
Unix. A history write failure is reported as a warning and does not change the
exit code.

## Bundles

`proompt bundle` turns one request into the files an autonomous coding agent
needs, like the `GOAL.md` + `ARCHITECTURE.md` + `PROMPT.txt` hand-off this
project itself started from:

```sh
proompt bundle --input "Build a Rust CLI that ..." --doc REPO.md \
  --doc "EXTRA-STUFF.md=Deployment and operations notes" --output ./handoff
```

1. `GOAL.md`: objective, scope, numbered testable requirements, constraints,
   acceptance criteria, out of scope, deliverables, and assumptions.
2. `ARCHITECTURE.md` (skip with `--no-architecture`): components, data flow,
   interfaces, technology choices with rationale, layout, error handling,
   testing, and risks.
3. Extra documents, in the order given, with `--doc NAME` or
   `--doc NAME=PURPOSE` (at most 8 documents in total). `REPO.md`/`REPO.txt`,
   `TESTING.md`, `SECURITY.md`, `CONTRIBUTING.md`, and `ROADMAP.md` have
   built-in purposes. Names must be plain `.md` or `.txt` file names;
   `PROMPT.txt` is reserved.
4. `PROMPT.txt`: a `/goal` prompt within `--max-prompt-chars` that tells the
   agent to read the files and treat `GOAL.md` as authoritative. It is validated
   like any `goal` prompt.

Each document is one request that sees the request, the `--file` context, and
every earlier document. An unusable response (empty, or an unclosed reasoning
block) is retried once. All requests share one `--total-token-budget`. Nothing is
written unless every file succeeds, and existing files are not overwritten
without `--force`.

## Agent integration

Agents can run Proompt as a subprocess. MCP is not required.

```sh
echo '{"input":"Write a prompt for reviewing a diff","context":[{"name":"rules.md","content":"..."}]}' \
  | proompt generate --input-format json --format json --quiet
```

- The process is fully non-interactive and has stable exit codes and explicit
  timeouts.
- With `--format json`, stdout is always a single JSON document, including on
  errors (`status: "error"` with `error.code`, `error.message`, and
  `error.exit_code`). Usage errors from argument parsing (exit 2) are printed by
  the argument parser as text.
- The schema is versioned (`schema_version: "1"`); see
  [JSON output schema](JSON_SCHEMA.md).
- Proompt never runs external tools or commands. (`batch` only re-runs the
  `proompt` executable itself.)

`batch` reads `{"id", "args"}` lines and prints `{"id", "line", "exit_code",
"report", "stderr"}` per item, where `report` is that command's JSON report. It
exits with the code of the first failing item:

```sh
printf '%s\n' '{"id":"a","args":["validate","--input","Do it."]}' | proompt batch
```