# Model profiles catalog

Proompt generates and optimizes instructions for a **target model profile**. A profile describes one
model *and* one serving variant: capabilities, quantization, and adapter metadata. Profiles live at
`models/<family>/<variant>/profile.toml` in this repository and are compiled into the binary. Selecting
a profile and overriding its capabilities is described in [Configuration](CONFIGURATION.md); this page
is the catalog of everything that ships, with the `profile.toml` format, inheritance, and
`PROOMPT_MODELS_DIR` covered in [Adding a profile](#adding-a-profile-for-another-model-variant-or-lora),
plus practical notes on how model differences affect prompt engineering.

Prompt *style* no longer comes from the profile: since v2 it follows the parameter-size tier
(`local-small`/`local-medium`/`local-high`/`frontier`, see the README's "Choosing a tier"). A profile's
`guidance` entries remain profile metadata, shown by `proompt models`, but they are not appended to the
generator prompt anymore.

Run `proompt models --list` to see every available profile (built-in plus any external ones), and
`proompt models` to inspect the selected profile with the provenance of each capability value.

## Built-in model families

| Family | Variant profiles | Context window | Max output tokens | Native reasoning control | Structured output |
|--------|-----------------|----------------|-------------------|--------------------------|-------------------|
| `qwen4-35b-a3b` — Qwen4-35B-A3B | base, bf16, fp8, gguf-q4-k-m, gguf-q6-k, gguf-q8-0, nvfp4, ud-q4-k-xl, ud-iq4-xs | 1,048,576 | 131,072 | yes | yes |
| `inkling-2-mini` — Inkling 2 Mini | base, native-mixed, bf16, gguf-q4-k-m, gguf-q6-k, gguf-q8-0, nvfp4, ud-q4-k-xl, ud-iq4-xs | 1,048,576 | 65,536 | yes | yes |

Default profile: `qwen4-35b-a3b/base`. Select another with `[target] profile = "..."` in the
configuration file. All capability values come from public model documentation and are reported as
`configured`, never `verified`; your serving stack may expose smaller limits (use `[target]`
overrides to match your deployment).

## Qwen4-35B-A3B (`qwen4-35b-a3b`)

Alibaba Qwen, released December 2026, Apache-2.0. MoE with 35B total parameters (~3B active) plus a
large n-gram embedding and an MTP module; hybrid linear/sparse attention designed for long
sequences. Native multimodality (text and images).

- **Reasoning control**: `reasoning_effort` with `off`, `low`, `high` (default), `xhigh`. Thinking
  mode recommends temperature 1.0 / top_p 0.95 / top_k 20; non-thinking mode temperature 0.7 /
  top_p 0.80.
- **Output limits**: up to 262,144 reasoning tokens and 131,072 final-answer tokens in the documented
  API configuration.
- **Behavior**: notably verbose. Profile guidance enforces a core task in the first sentence, short
  imperative sentences, compact bullet/labelled constraint groups, an explicit output format and
  length limit, no filler, and no contradictory instructions.
- **Variant profiles** (all extend `qwen4-35b-a3b/base` and inherit its guidance):

| Variant | Quantization | Notes |
|---------|--------------|-------|
| `base` | — | nominal model-card capabilities |
| `bf16` | BF16 | full-precision reference weights (~113.6 GB) |
| `fp8` | FP8 | ~60.2 GB; common serving default |
| `gguf-q4-k-m` | GGUF Q4_K_M | 4-bit; expect lower quality than BF16/FP8 on nuanced instructions |
| `gguf-q6-k` | GGUF Q6_K | 6-bit GGUF |
| `gguf-q8-0` | GGUF Q8_0 | 8-bit GGUF, near-lossless |
| `nvfp4` | NVFP4 | 4-bit floating point, TensorRT/NVIDIA stacks |
| `ud-q4-k-xl` | Unsloth UD-Q4_K_XL | dynamic 4-bit GGUF, 32 GB+ unified memory |
| `ud-iq4-xs` | Unsloth UD-IQ4_XS | dynamic 4-bit GGUF, ~24 GB memory |

- **Source**: <https://huggingface.co/Qwen/Qwen4-35B-A3B>

## Inkling 2 Mini (`inkling-2-mini`)

Thinking Machines Lab, released November 2026, Apache-2.0. Looped-transformer MoE: 26.4B total
parameters (~3.4B active, ~5.4B effective with the loop), 24 layers where the middle 12 run three
times per token. Native multimodality (text and images), tool use, and structured outputs.

- **Reasoning control**: `reasoning_effort` presets `none` … `max` (default `high`). The preset is a
  hint; the model's internal loop still runs, and the minimum effort does not fully disable
  reasoning. Some servers accept it via `chat_template_kwargs`.
- **Output limits**: 65,536 completion tokens (documented by serving providers).
- **Behavior and known weaknesses** (from the model card and provider documentation):
  - Weak at many *simultaneous* constraints (ComplexConstraints-style evaluations) and at multi-turn
    chat; instructions should be short, focused, and split into sequential steps.
  - Can get stuck in repetitive reasoning loops, especially when debugging; an explicit stop
    condition and output limit helps.
  - Weaker factual recall than larger models and more likely to state incorrect information with
    confidence; ground factual answers in provided context and ask the model to say when unsure.
  - Stronger in English than in other languages.
- **Variant profiles** (all extend `inkling-2-mini/base` and inherit its guidance):

| Variant | Quantization | Notes |
|---------|--------------|-------|
| `base` | — | nominal model-card capabilities |
| `native-mixed` | NVFP4 (20 layers) + MXFP8 (last 4 layers) | native mixed-precision checkpoint (~20 GB) |
| `bf16` | BF16 | reference weights |
| `gguf-q4-k-m` | GGUF Q4_K_M | 4-bit GGUF |
| `gguf-q6-k` | GGUF Q6_K | 6-bit GGUF |
| `gguf-q8-0` | GGUF Q8_0 | 8-bit GGUF |
| `nvfp4` | NVFP4 | 4-bit floating point |
| `ud-q4-k-xl` | Unsloth UD-Q4_K_XL | dynamic 4-bit GGUF, ~32 GB memory (Unsloth recommendation) |
| `ud-iq4-xs` | Unsloth UD-IQ4_XS | dynamic 4-bit GGUF, ~24 GB memory |

- **Sources**: <https://thinkingmachines.ai/news/inkling-2-mini/>,
  <https://huggingface.co/thinkingmachines/Inkling-2-Mini>

## Do variants, quants, and LoRAs change prompt engineering?

Yes, but at different levels. The anatomy of a good instruction (clear task, explicit requirements,
stated output format) stays model-agnostic; what changes is emphasis, strictness, and budgeting.

1. **Parameter-size tier is the first-order difference.** Prompt style (structure strictness,
   explicitness, verbosity, budgets) follows the tier, not the model name: small models get short,
   explicit, rigidly structured instructions; frontier models get richer context and looser structure
   (a hypothesis, not a proven law — the table in `src/tier.rs` is tunable). The built-in families
   map to tiers by size: Qwen4-35B-A3B (35B) is `local-medium`; Inkling 2 Mini (a "mini" model) is
   `local-small`. Their per-family character still shapes the tier guidance: Qwen4 is verbose, so the
   medium-tier guidance forces length limits and compact structure; looped, constraint-weak models
   like Inkling 2 Mini match the small-tier guidance (short focused steps, few constraints, explicit
   stop conditions, grounding for facts).
2. **Serving/runtime variant changes hard limits, not wording.** The same weights served by
   llama.cpp, vLLM, or Ollama can expose different effective context, max output, reasoning support,
   and structured-output support. Those limits drive budgeting (how much room is left for context
   and output) and whether you may rely on JSON-schema-constrained generation at all. Encode them in
   the profile capabilities or `[target]` overrides so Proompt clamps and warns correctly.
3. **Quantization changes reliability, not prompt syntax.** Lower quants (Q4 and below) weaken
   instruction-following and factual accuracy: prefer more explicit and concrete wording, fewer
   simultaneous constraints, tighter format caps, a verification step, and smaller tasks. Near-lossless
   quants (Q8_0, BF16, FP8) need no prompt changes beyond the tier guidance.
4. **LoRA and fine-tunes shift style, format, and knowledge.** A fine-tune changes the distribution
   the prompt must hit: match the adapter's expected format and trigger phrases, and re-verify
   factual recall if the fine-tune was narrow. Record this with the `adapter` field (descriptive
   metadata only — Proompt never loads or applies adapters) and per-adapter `guidance`/`notes`.

In practice: pick the family profile, adjust for your serving limits, and tighten wording if you are
running a low quant or a narrow fine-tune.

## Adding a profile for another model, variant, or LoRA

Built-in profiles are compiled in, so the binary works without a models directory. To add a profile
without rebuilding, set `PROOMPT_MODELS_DIR` to a directory with the same layout; an external profile
overrides a built-in profile with the same id.

```toml
# $PROOMPT_MODELS_DIR/qwen4-35b-a3b/house-lora/profile.toml
schema_version = 1
id = "qwen4-35b-a3b/house-lora"
extends = "qwen4-35b-a3b/base"
display_name = "House Qwen LoRA"
provider_model = "house-qwen-q4"
quantization = "GGUF Q5_K_M"
adapter = "house-style-v3"
guidance = ["Follow the house style guide. Keep answers under 150 words."]
notes = "Internal fine-tune; lower factual recall than the base model."
sources = ["internal model card"]
```

Fields: `schema_version` (required, currently `1`), `id` (required, `<family>/<variant>`), `extends`
(optional parent profile), `family`, `variant`, `display_name`, `provider_model`,
`native_reasoning_control`, `context_window`, `max_output_tokens`, `structured_output`,
`quantization`, `adapter`, `guidance` (list), `notes`, `sources` (list). A variant file normally sets
only `schema_version`, `id`, `extends`, and the values that differ from the parent. Unknown fields are
rejected; inheritance is cycle-checked and limited to 8 levels.

Capabilities you do not state stay `unknown`. Proompt never invents capabilities and never infers
quantization from a model name. Values you set are reported as `configured`; only a value confirmed
by your endpoint would be `verified`, and Proompt does not mark profile values verified.