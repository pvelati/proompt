#!/usr/bin/env bash
# M3: live validation on local hardware (docs/ROADMAP.md).
#
# Runs what is possible without the Jev judge and saves results under
# benchmarks/live/. Steps that need Jev (bench --judge, calibrate, the live
# judge test) run only when TYPESAFE_API_KEY is set; otherwise they are
# skipped and noted in the summary.
#
# Usage:
#   ./scripts/m3-live.sh                                  # uses config.local.toml if present
#   PROOMPT_LIVE_BASE_URL=http://127.0.0.1:8080/v1 ./scripts/m3-live.sh
#
# Private-data policy (repo will be public):
#   - committed: benchmarks/live/summary.md, benchmarks/baseline.json
#   - everything else under benchmarks/live/ is gitignored
#   - the API key is never written; $HOME paths and the endpoint URL are
#     stripped from committed files
set -euo pipefail
cd "$(dirname "$0")/.."

OUT=benchmarks/live
REPORT=benchmarks/baseline.json
mkdir -p "$OUT"

# --- endpoint config -------------------------------------------------------
# Env wins; otherwise fall back to config.local.toml (gitignored, has the URL).
if [ -z "${PROOMPT_LIVE_BASE_URL:-}" ] && [ -f config.local.toml ]; then
  PROOMPT_LIVE_BASE_URL=$(sed -n 's/^base_url *= *"\(.*\)"/\1/p' config.local.toml | head -1)
fi
if [ -z "${PROOMPT_LIVE_BASE_URL:-}" ]; then
  echo "error: set PROOMPT_LIVE_BASE_URL or create config.local.toml" >&2
  exit 1
fi
export PROOMPT_LIVE_BASE_URL
# Non-loopback endpoints need allow_remote = true; the live tests inherit the
# environment, so point PROOMPT_CONFIG at the local config when we have one.
if [ -z "${PROOMPT_CONFIG:-}" ] && [ -f config.local.toml ]; then
  export PROOMPT_CONFIG=config.local.toml
fi
if [ -z "${PROOMPT_API_KEY:-}" ] && [ -r /run/secrets/llm/local_llm_api_key ]; then
  # OpenCode "llm" provider key (see ~/.config/opencode/opencode.json); never printed.
  export PROOMPT_API_KEY=$(cat /run/secrets/llm/local_llm_api_key)
elif [ -z "${PROOMPT_API_KEY:-}" ]; then
  echo "warning: PROOMPT_API_KEY not set; the endpoint may reject requests" >&2
fi

# Use cargo from nix when not on PATH (this repo builds via nix develop).
if command -v cargo >/dev/null 2>&1; then
  CARGO=(cargo)
else
  CARGO=(nix develop --command cargo)
fi

echo "== M3 live validation =="
echo "judge: ${TYPESAFE_API_KEY:+yes}${TYPESAFE_API_KEY:-no (judge steps skipped)}"

# --- 1. live tests (generator endpoint) ------------------------------------
echo "== 1/4 live tests =="
if "${CARGO[@]}" test --test live -- --ignored --test-threads 1 2>&1 | tee "$OUT/live-tests.log"; then
  LIVE_STATUS=0
else
  LIVE_STATUS=${PIPESTATUS[0]}
fi

# --- 2. bench (no Jev needed; judge-min-quality assertions skip) -----------
echo "== 2/4 bench =="
if ! "${CARGO[@]}" run --quiet -- bench --suite benchmarks/default.jsonl \
    --seed 42 --cache benchmarks/cache --report "$REPORT" \
    --format json --quiet > "$OUT/bench.json" 2>"$OUT/bench.log"; then
  echo "bench failed; see $OUT/bench.log" >&2
  tail -5 "$OUT/bench.log"
  exit 1
fi
PASS_RATE=$(sed -n 's/.*"case_pass_rate": *\([0-9.]*\).*/\1/p' "$OUT/bench.json" | head -1)
CASES=$(sed -n 's/.*"cases": *\([0-9]*\).*/\1/p' "$OUT/bench.json" | head -1)

# --- 3. Jev-dependent steps (skipped without a key) -------------------------
JUDGE_NOTE="skipped (no TYPESAFE_API_KEY)"
if [ -n "${TYPESAFE_API_KEY:-}" ]; then
  echo "== 3/4 judge bench + calibrate =="
  # Judge needs [judge] allow_remote = true for the remote TypeSafe API.
  if "${CARGO[@]}" run --quiet -- bench --suite benchmarks/default.jsonl --judge \
      --seed 42 --cache benchmarks/cache --report "$REPORT" \
      --format json --quiet > "$OUT/bench-judge.json" 2>>"$OUT/bench.log"; then
    if [ -f benchmarks/labels.jsonl ]; then
      if "${CARGO[@]}" run --quiet -- calibrate --labels benchmarks/labels.jsonl \
          --format json > "$OUT/calibrate.json" 2>>"$OUT/bench.log"; then
        JUDGE_NOTE="done (see $OUT/calibrate.json)"
      else
        JUDGE_NOTE="bench judged; calibrate failed (see $OUT/bench.log)"
      fi
    else
      JUDGE_NOTE="bench judged; calibrate skipped (no benchmarks/labels.jsonl — label ~40 prompts first)"
    fi
  else
    JUDGE_NOTE="judge bench failed (see $OUT/bench.log)"
  fi
else
  echo "== 3/4 judge steps: $JUDGE_NOTE =="
fi

# --- 4. summary (the only file meant to be committed) ----------------------
echo "== 4/4 summary =="
{
  echo "# M3 live validation — $(date -u +%F)"
  echo
  echo "- endpoint: local (PROOMPT_LIVE_BASE_URL / config.local.toml; URL not committed)"
  echo "- live tests: $([ "$LIVE_STATUS" -eq 0 ] && echo passed || echo FAILED) (log: $OUT/live-tests.log, gitignored)"
  echo "- bench: ${CASES:-?} cases, case pass rate ${PASS_RATE:-?} (report: $REPORT)"
  echo "- judge steps: $JUDGE_NOTE"
  echo
  echo "Regenerate: \`./scripts/m3-live.sh\`. Cache replay in CI: see docs/CI.md."
} > "$OUT/summary.md"

# Strip personal data from committed files (belt and braces).
sed -i "s|$HOME|~|g; s|$PROOMPT_LIVE_BASE_URL|<endpoint>|g" "$OUT/summary.md" "$REPORT"

cat "$OUT/summary.md"