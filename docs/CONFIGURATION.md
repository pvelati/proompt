# Configuration

How Proompt is configured: the configuration file, the precedence rules, the
environment variables, provider endpoints, and where the target model profile is
chosen. The example file lives at
[`config.example.toml`](https://github.com/pvelati/proompt/blob/main/config.example.toml) in the repository root;
`proompt config init` writes it and never overwrites an existing file.

## Precedence

**CLI arguments > environment variables > configuration file > built-in
defaults.**

Every option can be given three ways: command-line flags (`--strategy refine`), a
configuration file, and JSON on stdin for the request itself
(`--input-format json`).

## Configuration file

The configuration file is TOML, YAML, or JSON, chosen by extension (`.toml`,
`.yaml`/`.yml`, `.json`; anything else is read as TOML). All three formats use the
same sections and keys. The default location is `$XDG_CONFIG_HOME/proompt/config.toml`.
If that is not set, Proompt uses `~/.config/proompt/config.toml`. Override the location with `--config PATH`
or `PROOMPT_CONFIG`.

Unknown keys are rejected, and the configuration is validated before any request
is sent. The same settings in TOML, YAML, and JSON:

```toml
[provider]
base_url = "http://127.0.0.1:11434/v1"

[optimization]
strategy = "refine"

[limits]
max_prompt_chars = 400
```

```yaml
provider:
  base_url: http://127.0.0.1:11434/v1
optimization:
  strategy: refine
limits:
  max_prompt_chars: 400
```

```json
{"provider": {"base_url": "http://127.0.0.1:11434/v1"},
 "optimization": {"strategy": "refine"}, "limits": {"max_prompt_chars": 400}}
```

## Environment variables

| environment variable       | meaning                                       |
|----------------------------|-----------------------------------------------|
| `PROOMPT_CONFIG`           | configuration file path                        |
| `PROOMPT_BASE_URL`         | OpenAI-compatible base URL (with `/v1`)        |
| `PROOMPT_GENERATOR_MODEL`  | model name sent in requests                    |
| `PROOMPT_API_KEY`          | optional bearer token (environment only)       |
| `PROOMPT_TIMEOUT_SECS`     | request timeout in seconds (1 to 3600)         |
| `PROOMPT_HISTORY_DIR`      | enable the file-based run history in this dir  |
| `PROOMPT_MODELS_DIR`       | directory with external model profiles         |
| `TYPESAFE_API_KEY`         | Jev judge API key (environment only)           |
| `PROOMPT_JUDGE_BASE_URL`   | Jev judge base URL (default TypeSafe cloud)    |

API keys are accepted **only** from the environment. A configuration file that
contains `api_key` is rejected, and `config show` prints only whether a key is
set. See [Security](https://github.com/pvelati/proompt/blob/main/SECURITY.md) for the full picture.

## Provider and endpoints

Proompt calls `POST {base_url}/chat/completions` (non-streaming) and
`GET {base_url}/models`. The default endpoint is a local Ollama server. Common
local servers:

```sh
# Ollama (default: http://127.0.0.1:11434/v1)
PROOMPT_GENERATOR_MODEL=<your-local-model-tag> proompt generate --input "..."

# llama.cpp llama-server
PROOMPT_BASE_URL=http://127.0.0.1:8080/v1 proompt generate --input "..."

# vLLM
PROOMPT_BASE_URL=http://127.0.0.1:8000/v1 proompt generate --input "..."

# LM Studio
PROOMPT_BASE_URL=http://127.0.0.1:1234/v1 proompt generate --input "..."
```

Non-loopback endpoints are refused unless `allow_remote = true` is set, and an
API key is never sent over plain `http` to a non-loopback host. The generator
model (`--model` / `[provider] generator_model`) and the target model profile
(`[target]`) are separate: a smaller local model can write prompts for a larger
target.

## Target model profile

The `[target]` table selects the prompt-style **tier** and the [model profile](MODELS.md) whose
capabilities instructions are optimized for, and can override the profile's capabilities:

```toml
[target]
tier = "local-medium"                   # prompt-style tier: local-small|local-medium|local-high|frontier
profile = "qwen4-35b-a3b/gguf-q4-k-m"   # <family>/<variant> capabilities; default qwen4-35b-a3b/base
provider_model = "qwen4-35b-a3b"        # optional; defaults to the profile value
# Explicit values override the profile and are reported as "configured".
# context_window = 32768
# max_output_tokens = 8192
# adapter = "house-style-v3"
```

`tier` drives prompt style and the default budgets; the CLI `--tier`/`--params` flags override it.
`profile` is deprecated for prompt style (v2): an old profile-only config still works — its family is
mapped to a tier and a deprecation warning is printed — while the profile keeps providing capabilities
and can be overridden as above.

Run `proompt models --list` to see every available profile and `proompt models`
to inspect the selected one (including the effective tier). The full profile catalog, the
`profile.toml` format, inheritance, and `PROOMPT_MODELS_DIR` are documented in
[Model profiles](MODELS.md).

## Other sections

- `[optimization]` — `reasoning`, `verbosity`, `depth`, `objective`, `strategy`
  (the same controls as the CLI flags; see [Usage](USAGE.md#controls-and-budgets)).
- `[limits]` — `max_prompt_chars`, `max_input_tokens`, `max_output_tokens`,
  `total_token_budget`, `max_iterations`.
- `[history]` — `dir` to enable the file-based run history.
- `[judge]` — opt-in [Jev judge](JUDGE.md) endpoint and `allow_remote`.

Inspect the effective configuration (API keys are never shown) with
`proompt config show`, or print the file path Proompt would use with
`proompt config path`.