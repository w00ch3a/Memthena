#!/usr/bin/env bash
# 0.17: the default local reflector is Memthena's own extractor (`--provider
# memthena`, also `local`): sentence segmentation, then the extractor model,
# then System One.  It never uses an outside model or the network, and it fails
# closed (exit 69, nothing written, "memthena models install extractor") when
# the model or its runtime is missing.  When a real extractor model and its
# runtime are available (installed, models-optional/, or MEMTHENA_EXTRACTOR_DIR
# plus MEMTHENA_MODEL_PYTHON) it also runs end to end on a handover episode;
# otherwise that part is skipped, as for System One's 32m model.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-extractor.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'extractor-self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
real_extractor_dir="${MEMTHENA_EXTRACTOR_DIR:-}"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 PYTHONPYCACHEPREFIX="${PYTHONPYCACHEPREFIX:-$fixture/pycache}"
unset MEMTHENA_REFLECTOR MEMTHENA_EXTRACTOR_DIR MEMTHENA_EXTRACT_THRESHOLD MEMTHENA_REQUIRE_QUOTE MEMTHENA_REVIEW_POLICY MEMTHENA_LOCAL_LLM_URL MEMTHENA_LOCAL_LLM_MODEL

# (a) Segmentation: speaker turns, verbatim sentences, code spans kept whole, headings skipped.
cat >"$fixture/handover.md" <<'MD'
# Session: payments service handover

User: Quick context before I go on leave. The payments service runs on Postgres 16, not MySQL any more; we migrated in October.
Assistant: Got it. Postgres 16 for payments since the October migration.
User: Deploys to production only happen on Tuesdays and Thursdays, after 10am, and need a second reviewer on the PR.
Assistant: Understood: production deploys Tuesday and Thursday after 10am, with a second reviewer required.
User: If the nightly reconciliation job fails, rerun it with `make reconcile DATE=yesterday` before paging anyone.
Assistant: Noted. First step on a failed nightly reconciliation is `make reconcile DATE=yesterday`.
User: Also, Priya owns the fraud rules engine now. Tom moved to the mobile team.
Assistant: Thanks, Priya is the owner of the fraud rules engine.
MD
python3 - "$repo_root" "$fixture/handover.md" "$fixture" <<'PY' || fail 'segmentation'
import json, os, subprocess, sys
from pathlib import Path
repo, handover, fixture = sys.argv[1], sys.argv[2], sys.argv[3]
core = os.path.join(repo, "bin", "memthena-core")
segs = [json.loads(line) for line in subprocess.check_output([core, "extract", "segment", handover], text=True).splitlines()]
texts = [s["text"] for s in segs]
assert len(segs) == 12, texts
assert texts[0] == "Quick context before I go on leave.", texts[0]
assert "If the nightly reconciliation job fails, rerun it with `make reconcile DATE=yesterday` before paging anyone." in texts
assert all(not t.startswith("#") for t in texts)
assert [s["role"] for s in segs[:3]] == ["user", "user", "assistant"]
sample = Path(fixture) / "sentences.md"
sample.write_text("Use v1.2.3, e.g. the pinned one. See https://example.org/a.b for more.\n", encoding="utf-8")
got = [json.loads(line)["text"] for line in subprocess.check_output([core, "extract", "segment", str(sample)], text=True).splitlines()]
assert got == ["Use v1.2.3, e.g. the pinned one.", "See https://example.org/a.b for more."], got
def conf(p, keep):
    out = subprocess.check_output([core, "extract", "s1-confidence", str(p), "none" if keep is None else str(keep)], text=True).split()
    return float(out[0]), out[1] == "true"
# System One confidence rule: it may only lower confidence, and only when very sure (P(not keep) >= 0.90).
assert conf(0.97, 0.03) == (0.79, True), conf(0.97, 0.03)    # very sure not keep: capped below promotion
assert conf(0.97, 0.0) == (0.79, True)                       # never zeroed
assert conf(0.60, 0.02) == (0.60, False)                     # already below the cap: unchanged
assert conf(0.97, 0.15) == (0.97, False), conf(0.97, 0.15)  # not sure enough: extractor confidence stands
assert conf(0.97, 0.50) == (0.97, False)                     # no multiplication
assert conf(0.70, 0.99) == (0.70, False)                     # never raised
assert conf(0.97, None) == (0.89, False)                     # no keep opinion: 0.89 cap
os.environ["MEMTHENA_REVIEW_MIN_CONFIDENCE"] = "0.90"
assert conf(0.97, 0.03) == (0.89, True)                      # follows the promotion floor
print("extractor-self-check: segmentation ok")
print("extractor-self-check: system-one confidence rule ok")
PY

vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_extract
b project ensure "$ws" --id "$pid" >/dev/null
b ingest-source "$pid" "$fixture/handover.md" >/dev/null
pdir="$vault/projects/$pid"
count() { find "$pdir/review" -name '*.md' | wc -l | tr -d ' '; }

# (b) Fail closed: no model -> exit 69, the install hint, nothing written.  Both names.
before="$(count)"
for provider in memthena local; do
  set +e; out="$(XDG_DATA_HOME="$fixture/empty" MEMTHENA_EXTRACTOR_DIR="$fixture/none" b reflect run "$pid" --provider "$provider" --force 2>&1)"; rc=$?; set -e
  [ "$rc" = 69 ] || fail "$provider without a model should exit 69 (rc=$rc): $out"
  printf '%s' "$out" | grep -q 'memthena models install extractor' || fail "no install hint: $out"
  [ "$(count)" = "$before" ] || fail "$provider without a model wrote candidates"
done
set +e; out="$(XDG_DATA_HOME="$fixture/empty" MEMTHENA_EXTRACTOR_DIR="$fixture/none" MEMTHENA_REFLECTOR=memthena b reflect run "$pid" --force 2>&1)"; rc=$?; set -e
[ "$rc" = 69 ] || fail "MEMTHENA_REFLECTOR=memthena without a model should exit 69 (rc=$rc)"
# Runtime missing: a model folder exists but onnxruntime cannot be imported -> 69, names the runtime.
mkdir -p "$fixture/fake/memthena-extractor-int8/tokenizer" "$fixture/noort"
printf 'x' >"$fixture/fake/memthena-extractor-int8/memthena-extractor.int8.onnx"
printf '{"kinds": ["fact","decision","preference","constraint","procedure","reference"]}' >"$fixture/fake/memthena-extractor-int8/meta.json"
printf '{}' >"$fixture/fake/memthena-extractor-int8/tokenizer/tokenizer.json"
printf 'raise ImportError("blocked for the test")\n' >"$fixture/noort/onnxruntime.py"
set +e; out="$(PYTHONPATH="$fixture/noort" MEMTHENA_MODEL_PYTHON="$(command -v python3)" MEMTHENA_EXTRACTOR_DIR="$fixture/fake/memthena-extractor-int8" b reflect run "$pid" --provider memthena --force 2>&1)"; rc=$?; set -e
[ "$rc" = 69 ] && printf '%s' "$out" | grep -q 'onnxruntime' || fail "missing runtime must fail closed naming it (rc=$rc): $out"
[ "$(count)" = "$before" ] || fail 'missing runtime wrote candidates'
# No outside model is ever named or contacted: the provider has no URL setting at all.
! grep -Eq 'urllib|http\.client|TcpStream|socket' "$repo_root/core/src/extract.rs" || fail 'extract must not do network I/O'

# (c) End to end with a real extractor, when one is available.
dir="$real_extractor_dir"
if [ -z "$dir" ]; then
  for d in "${XDG_DATA_HOME:-$HOME/.local/share}/llm-brain/models/memthena-extractor-int8" "$repo_root/models-optional/memthena-extractor-int8"; do
    [ -f "$d/memthena-extractor.int8.onnx" ] && { dir="$d"; break; }
  done
fi
py="${MEMTHENA_MODEL_PYTHON:-python3}"
if [ -n "$dir" ] && [ -f "$dir/memthena-extractor.int8.onnx" ] && "$py" -c 'import onnxruntime, tokenizers, numpy' 2>/dev/null; then
  out="$(MEMTHENA_EXTRACTOR_DIR="$dir" MEMTHENA_MODEL_PYTHON="$py" b reflect run "$pid" --provider memthena --force 2>&1)" || fail "extractor run failed: $out"
  printf '%s' "$out" | grep -q 'memthena-extractor=ok' || fail "no extractor summary: $out"
  ! printf '%s' "$out" | grep -q 'quote-not-found' || fail "an extractive quote was rejected: $out"
  files="$(grep -l 'brain_provider_id: memthena-extractor' "$pdir"/review/*.md || true)"
  [ -n "$files" ] || fail "no extractor candidates: $out"
  facts=0
  for f in Postgres 'Tuesdays and Thursdays\|Tuesday and Thursday' 'make reconcile' Priya Tom; do
    grep -l "^brain_evidence_quote: .*\($f\)" $files >/dev/null 2>&1 && facts=$((facts + 1))
  done
  [ "$facts" -ge 3 ] || fail "only $facts of 5 handover facts extracted: $out"
  for f in $files; do
    quote="$(sed -n 's/^brain_evidence_quote: "\(.*\)"$/\1/p' "$f")"
    grep -qF -- "$quote" "$fixture/handover.md" || fail "quote is not verbatim: $quote"
    grep -q '^brain_writer_model: "memthena-extractor-int8"' "$f" || fail 'writer model is not the Memthena extractor'
    ! grep -Eq '^brain_confidence: 0\.[0-4]' "$f" || fail "System One pushed a kept candidate's confidence too low: $(grep '^brain_confidence' "$f")"
  done
  # Autonomous decisions (default): every candidate is decided, none waits in a queue.
  ! grep -lE '^brain_review_state: (proposed|needs-validation)$' "$pdir"/review/*.md >/dev/null 2>&1 || fail "candidates left in the review queue: $out"
  committed=0
  for f in Postgres 'Tuesdays and Thursdays\|Tuesday and Thursday' 'make reconcile' Priya Tom; do
    grep -rl "\($f\)" "$pdir/okf/claims" "$pdir/okf/procedures" "$pdir/okf/references" 2>/dev/null | xargs -r grep -lE '^brain_commitment_action: (persist|reverify)$' >/dev/null 2>&1 && committed=$((committed + 1))
  done
  [ "$committed" = "$facts" ] || fail "only $committed of $facts extracted facts were committed: $out"
  printf 'extractor-self-check: end-to-end ok (%s of 5 facts, %s committed, review queue empty)\n' "$facts" "$committed"
else
  printf 'extractor-self-check: end-to-end skipped (no extractor model or runtime here)\n'
fi
printf '%s\n' 'extractor-self-check=ok'
