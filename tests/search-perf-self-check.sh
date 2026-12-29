#!/usr/bin/env bash
# Search must not start one process per record: eligibility, the canonical
# signature and BM25F come from memthena-core, result rows come from one
# `okf facts-list` call, and file hashes are batched. This guard counts
# helper starts and checks that current results match the v0.19.0 oracle.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
# shellcheck source=tests/v019-oracle.sh
. "$repo_root/tests/v019-oracle.sh"
v019_prepare "$repo_root" || { printf 'search perf self-check: v0.19.0 oracle is unavailable\n' >&2; exit 1; }
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-search-perf.XXXXXX")"
trap '[ -n "${KEEP:-}" ] || { rm -rf "$fixture"; v019_cleanup; }' EXIT
fail() { printf 'search perf self-check: %s\n' "$*" >&2; exit 1; }

workspace="$fixture/workspace"; vault="$fixture/vault"; project_id=proj_search_perf_test
mkdir -p "$workspace"
git -C "$workspace" init -q
"$cli" --root "$vault" project ensure "$workspace" --id "$project_id" >/dev/null
project="$vault/projects/$project_id"
mkdir -p "$project/okf/claims" "$project/okf/retractions"

claim() {
  local id="$1" title="$2" extra="${3:-}"
  {
    printf -- '---\ntype: Claim\ntitle: %s\nstatus: stable\nbrain_project_id: %s\nbrain_claim_id: %s\n' "$title" "$project_id" "$id"
    printf 'brain_review_state: approved\nbrain_sensitivity: internal\nbrain_source_authority: repository\nbrain_schema_version: 3\n'
    [ -z "$extra" ] || printf '%b\n' "$extra"
    printf -- '---\n# %s\n\nSynthetic harbour ferry timetable record %s about tides and ferry docking.\n' "$title" "$id"
  } >"$project/okf/claims/$id.md"
}
for n in $(seq -w 1 24); do claim "ferry-$n" "Ferry timetable $n"; done
claim ferry-restricted "Ferry restricted" 'brain_loading_temperature: warm\nsensitivity_note: x' 
sed -i.bak 's/^brain_sensitivity: internal$/brain_sensitivity: restricted/' "$project/okf/claims/ferry-restricted.md"
claim ferry-cold "Ferry cold" 'brain_loading_temperature: cold'
claim ferry-expired "Ferry expired" 'brain_valid_to: 2001-01-01T00:00:00Z'
claim ferry-old "Ferry old timetable"
claim ferry-new "Ferry new timetable" 'brain_supersedes: ferry-old'
claim ferry-retracted "Ferry retracted"
printf -- '---\ntype: Retraction\nstatus: stable\n---\n# Synthetic retraction\n' >"$project/okf/retractions/ferry-retracted.md"
rm -f "$project/okf/claims/"*.bak

embedder="$fixture/embedder"
cat >"$embedder" <<'EMB'
#!/usr/bin/env python3
import sys
text = open(sys.argv[1], encoding="utf-8").read().lower()
vec = [text.count(c) + 1 for c in "aeiou"]
print("model: synthetic-vowels")
print("dimensions: 5")
print("vector: " + " ".join(str(v) for v in vec))
EMB
chmod +x "$embedder"
MEMTHENA_EMBEDDER_VERSION=v1 "$cli" --root "$vault" index build "$project_id" --embedder "$embedder" >/dev/null

real_python="$(command -v python3)"
wrapper="$fixture/python-counter"
cat >"$wrapper" <<'WRAPPER'
#!/bin/bash
# Inline helpers (`python3 - ARGS`) are logged as inline-<argument count>.
if [ "${1:-}" = - ]; then name="inline-$#"; else name="${2:-}"; fi
printf '%s\n' "$name" >>"$SEARCH_PERF_LOG"
case "${SEARCH_PERF_BREAK:-}:$name" in
  prepare:search-prepare|all:search-prepare|all:valid-batch|all:facts-list|all:inline-5|lifecycle:inline-5) exit 1 ;;
esac
exec "$SEARCH_PERF_REAL_PYTHON" "$@"
WRAPPER
chmod +x "$wrapper"

run_search() {
  local tag="$1" strategy="$2"; shift 2
  : >"$fixture/$tag.log"
  SEARCH_PERF_LOG="$fixture/$tag.log" SEARCH_PERF_REAL_PYTHON="$real_python" MEMTHENA_OKF_PYTHON="$wrapper" \
    "$cli" --root "$vault" search "$project_id" "ferry timetable tides" --limit 40 --strategy "$strategy" \
    --query-embedder "$embedder" --explain --metadata-file "$fixture/$tag.meta" "$@" >"$fixture/$tag.out"
}

same_results() {
  local base="$1" other="$2" what="$3"
  cmp -s "$fixture/$base.out" "$fixture/$other.out" || fail "$what: results differ"
  cmp -s "$fixture/$base.meta" "$fixture/$other.meta" || fail "$what: metadata differ"
}
count() { grep -c "^$1\$" "$fixture/$2.log" || true; }

# Lexical confidence gate: a margin the top lexical score clears skips the
# embedder and keeps the lexical order; always/an unmet margin fuse as before.
counted_embedder="$fixture/embedder-counted"
printf '#!/bin/bash\nprintf x >>"%s"\nexec "%s" "$@"\n' "$fixture/embedder.calls" "$embedder" >"$counted_embedder"
chmod +x "$counted_embedder"
gate_search() {
  local tag="$1"; shift
  : >"$fixture/embedder.calls"
  "$cli" --root "$vault" search "$project_id" "ferry timetable tides" --limit 40 --strategy hybrid \
    --query-embedder "$counted_embedder" --metadata-file "$fixture/$tag.meta" "$@" >"$fixture/$tag.out"
  wc -c <"$fixture/embedder.calls" | tr -d ' '
}
run_search gate-lexical lexical
[ "$(gate_search gate-always --vector-gate always --fusion rrf)" -gt 0 ] || fail "gate always: embedder not run"
grep -qx 'retrieval_mode=hybrid-rrf' "$fixture/gate-always.meta" || fail "gate always: not fused"
! grep -q '^vector_gate=' "$fixture/gate-always.meta" || fail "gate always: metadata changed"
[ "$(gate_search gate-never --vector-gate never)" = 0 ] || fail "gate never: embedder ran"
grep -qx 'retrieval_mode=hybrid-lexical' "$fixture/gate-never.meta" || fail "gate never: mode not recorded"
grep -qx 'degraded=false' "$fixture/gate-never.meta" || fail "gate never: reported as degraded"
cut -f1 "$fixture/gate-never.out" | cmp -s - <(cut -f1 "$fixture/gate-lexical.out") || fail "gate never: order differs from lexical"
[ "$(MEMTHENA_VECTOR_GATE=0 gate_search gate-zero)" = 0 ] || fail "gate 0: embedder ran"
grep -q '^lexical_margin=0\.' "$fixture/gate-zero.meta" || fail "gate 0: margin not recorded"
[ "$(gate_search gate-one --vector-gate 1)" -gt 0 ] || fail "gate 1: close lexical scores skipped the vector pass"
grep -qx 'retrieval_mode=hybrid-zscore' "$fixture/gate-one.meta" || fail "gate 1: not fused"
if "$cli" --root "$vault" search "$project_id" ferry --strategy hybrid --query-embedder "$embedder" --vector-gate sometimes >/dev/null 2>&1; then fail "an invalid vector gate was accepted"; fi
MEMTHENA_VECTOR_GATE=never MEMTHENA_FUSION=rrf run_search lexical-gate lexical
cmp -s "$fixture/gate-lexical.out" "$fixture/lexical-gate.out" || fail "lexical: vector gate changed lexical results"

for strategy in hybrid lexical; do
  # Index build refuses malformed YAML, so add the invalid record (duplicate
  # key) after the hybrid pass; lexical BM25F reads canonical files directly.
  [ "$strategy" != lexical ] || claim ferry-malformed "Ferry malformed" 'brain_sensitivity: internal'
  run_search "$strategy" "$strategy"
  "$V019_ROOT/bin/memthena" --root "$vault" search "$project_id" "ferry timetable tides" --limit 40 --strategy "$strategy" \
    --query-embedder "$embedder" --explain --metadata-file "$fixture/$strategy.old.meta" >"$fixture/$strategy.old.out"
  cmp -s "$fixture/$strategy.out" "$fixture/$strategy.old.out" || fail "$strategy: results differ from v0.19.0"
  [ "$(count search-prepare "$strategy")" = 0 ] || fail "$strategy: Rust core still started search-prepare"
  for helper in valid-batch bm25 field facts; do
    [ "$(count "$helper" "$strategy")" = 0 ] || fail "$strategy: fast path started okf/memory_signals $helper"
  done
  results="$(tail -n +2 "$fixture/$strategy.out" | wc -l | tr -d ' ')"
  starts="$(wc -l <"$fixture/$strategy.log" | tr -d ' ')"
  # search-prepare + facts-list: a fixed count, not one per record or row
  [ "$starts" -le 2 ] || fail "$strategy: $starts Python starts for $results results"
  for excluded in ferry-malformed ferry-restricted ferry-cold ferry-expired ferry-old ferry-retracted; do
    ! grep -q "okf/claims/$excluded.md" "$fixture/$strategy.out" || fail "$strategy: $excluded should be filtered"
  done
  grep -q 'okf/claims/ferry-new.md' "$fixture/$strategy.out" || fail "$strategy: ferry-new missing"
  for n in $(seq -w 1 24); do grep -q "okf/claims/ferry-$n.md" "$fixture/$strategy.out" || fail "$strategy: ferry-$n missing"; done
  # Hybrid defaults to z-score fusion (alpha 0.4) behind the lexical
  # confidence gate (0.2), all recorded; RRF takes the vector weight.
  if [ "$strategy" = hybrid ]; then
    grep -qx 'fusion=zscore' "$fixture/hybrid.meta" || fail "hybrid: default fusion not recorded"
    grep -qx 'fusion_alpha=0.4' "$fixture/hybrid.meta" || fail "hybrid: default fusion alpha not recorded"
    grep -qx 'vector_gate=0.2' "$fixture/hybrid.meta" || fail "hybrid: default vector gate not recorded"
    run_search hybrid-w05 hybrid --fusion rrf --vector-weight 0.5
    grep -qx 'vector_weight=0.5' "$fixture/hybrid-w05.meta" || fail "hybrid: --vector-weight not applied"
    grep -qx 'retrieval_mode=hybrid-rrf' "$fixture/hybrid-w05.meta" || fail "hybrid: --fusion rrf not applied"
    MEMTHENA_FUSION_ALPHA=0.7 run_search hybrid-a07 hybrid
    grep -qx 'fusion_alpha=0.7' "$fixture/hybrid-a07.meta" || fail "hybrid: MEMTHENA_FUSION_ALPHA not applied"
    if run_search hybrid-bad hybrid --fusion mean 2>/dev/null; then fail "an invalid fusion was accepted"; fi
    if run_search hybrid-bad hybrid --fusion-alpha 2 2>/dev/null; then fail "an invalid fusion alpha was accepted"; fi
  else
    MEMTHENA_VECTOR_WEIGHT=0 run_search lexical-w0 lexical
    same_results lexical lexical-w0 "lexical: vector weight changed lexical results"
    ! grep -q '^vector_weight=' "$fixture/lexical.meta" || fail "lexical: metadata names a vector weight"
    if MEMTHENA_VECTOR_WEIGHT=heavy run_search lexical-bad lexical 2>/dev/null; then fail "an invalid vector weight was accepted"; fi
  fi
done

# Header parsing split over forked workers (forced on this small vault)
# returns the same answer as the serial parse.
run_search workers-base lexical
MEMTHENA_SEARCH_WORKERS=3 run_search workers lexical
same_results workers-base workers "lexical: serial and parallel header parsing"

# Lifecycle intents batch every row's bundle into one helper start; the
# per-row helper (batch unavailable) returns the same rows and metadata.
for intent in current_state evidence; do
  run_search "$intent" lexical --intent "$intent"
  SEARCH_PERF_BREAK=lifecycle run_search "$intent-per-row" lexical --intent "$intent"
  same_results "$intent" "$intent-per-row" "$intent: batched and per-row lifecycle bundles"
  [ "$(count inline-5 "$intent")" = 1 ] || fail "$intent: lifecycle bundles were not batched"
  [ "$(count inline-4 "$intent")" = 0 ] || fail "$intent: per-row lifecycle helper started"
  [ "$(count inline-4 "$intent-per-row")" -gt 0 ] || fail "$intent: fallback did not resolve per row"
  starts="$(wc -l <"$fixture/$intent.log" | tr -d ' ')"
  # search-prepare + facts-list + lifecycle-bundle + the row batch
  [ "$starts" -le 4 ] || fail "$intent: $starts Python starts"
done

# A whole bridge recall (the Hermes path) starts a fixed number of helpers,
# and matches the output built with every batch helper unavailable.
printf 'ferry timetable tides\n' >"$fixture/recall-query.txt"
run_recall() {
  local tag="$1"; shift
  : >"$fixture/$tag.log"
  SEARCH_PERF_LOG="$fixture/$tag.log" SEARCH_PERF_REAL_PYTHON="$real_python" MEMTHENA_OKF_PYTHON="$wrapper" \
    "$cli" --root "$vault" bridge recall --source-root "$workspace" --project-id "$project_id" \
    --query-file "$fixture/recall-query.txt" --strategy lexical --require-evidence --budget-tokens 600 "$@" >"$fixture/$tag.out"
}
run_recall recall
"$V019_ROOT/bin/memthena" --root "$vault" bridge recall --source-root "$workspace" --project-id "$project_id" \
  --query-file "$fixture/recall-query.txt" --strategy lexical --require-evidence --budget-tokens 600 >"$fixture/recall.old.out"
cmp -s "$fixture/recall.out" "$fixture/recall.old.out" || fail "bridge recall: output differs from v0.19.0"
starts="$(wc -l <"$fixture/recall.log" | tr -d ' ')"
[ "$starts" -le 6 ] || fail "bridge recall: $starts Python starts"
run_recall recall-state --intent current_state
"$V019_ROOT/bin/memthena" --root "$vault" bridge recall --source-root "$workspace" --project-id "$project_id" \
  --query-file "$fixture/recall-query.txt" --strategy lexical --require-evidence --budget-tokens 600 --intent current_state >"$fixture/recall-state.old.out"
cmp -s "$fixture/recall-state.out" "$fixture/recall-state.old.out" || fail "bridge recall (current_state): output differs from v0.19.0"
starts="$(wc -l <"$fixture/recall-state.log" | tr -d ' ')"
[ "$starts" -le 7 ] || fail "bridge recall (current_state): $starts Python starts"

# A non-ASCII temperature must still match the v0.19.0 oracle.
claim ferry-unsure "Ferry unsure timetable" "brain_loading_temperature: caf\\303\\251"
run_search unsure lexical
"$V019_ROOT/bin/memthena" --root "$vault" search "$project_id" "ferry timetable tides" --limit 40 --strategy lexical \
  --query-embedder "$embedder" --explain --metadata-file "$fixture/unsure.old.meta" >"$fixture/unsure.old.out"
cmp -s "$fixture/unsure.out" "$fixture/unsure.old.out" || fail "unsure record: results differ from v0.19.0"
[ "$(count search-prepare unsure)" = 0 ] || fail "unsure record: search-prepare started"
grep -q '^retrieval_mode=hybrid-zscore$' "$fixture/hybrid.meta" || fail "hybrid search degraded"
printf 'search perf self-check passed\n'
