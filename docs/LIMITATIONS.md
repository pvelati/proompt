# Known limitations

Honest limits of the current v0.1 release. Some of these are deliberate
trade-offs for a local-first, dependency-light tool; others are open work tracked
in the [roadmap](ROADMAP.md).

- **Live verification is manual and not part of CI.** The ignored `tests/live.rs`
  suite has been run against a local Qwen4-35B-A3B endpoint, but CI uses a mocked
  HTTP endpoint. Profile capabilities come from public model documentation and
  are reported as `configured`, never `verified`. Your serving stack or
  quantization may impose smaller limits; use `[target]` overrides to match the
  deployment. Quantization is never inferred from model names.
- **Profile guidance has not been systematically evaluated for output quality.**
  Qwen4 and Inkling 2 Mini use different heuristics, but `bench` measures
  instruction properties, not how well the target model follows them. Proompt
  makes no claims of measured improvement.
- **Reasoning control is applied only as prompt guidance** and is always reported
  as `enforced: false`. No provider-specific reasoning parameters are sent.
- **Reasoning models may exhaust `max_output_tokens` before producing content.**
  If a model spends the whole completion budget on hidden reasoning, Proompt
  retries and then exits with validation code 6. Raise `--max-output-tokens`
  (for example, to `8192`) for reasoning-heavy models.
- **Token counts are estimates** unless the provider reports them. The heuristic
  is one token per three UTF-8 bytes, so budget enforcement is conservative but
  not exact. If the provider does not report completion usage, the full
  `max_tokens` is charged.
- **Only non-streaming chat completions are supported.** Cancellation is by
  interrupting the process (Ctrl-C). Nothing is written until generation
  succeeds.
- **TLS uses rustls with the `ring` provider.** That rustls version marks `ring`
  as deprecated, and the `ring` provider has no post-quantum key exchange. For
  the default loopback HTTP endpoint this has no effect.
- **File modes apply on Unix only.** Written files get `0600` (directories
  `0700`) on Unix; other platforms keep their default ACLs.
- **The Jev judge has not been tested against the live TypeSafe API.** The
  request and response shapes follow the public documentation and are tested with
  a mock. Its rubric and the 0.7 default threshold are starting points, not
  calibrated for your prompts. See [Jev judge](JUDGE.md).
- **Built-in profiles are a catalog, not a guarantee.** They are cataloged in
  [Model profiles](MODELS.md). Other OpenAI-compatible models can be targeted by
  adding a profile under `PROOMPT_MODELS_DIR`; a custom profile is only as
  accurate as the capabilities and guidance you put in it.