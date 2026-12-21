#!/usr/bin/env bash
# 0.17 #2: context-window-aware budgets.  `--context-window N` (or
# MEMTHENA_CONTEXT_WINDOW) on pack build, bridge recall and brief sizes the
# default budget to MEMTHENA_MEMORY_SHARE (default 15%) of the window, at
# least 300 tokens; --budget-tokens / --max-bytes still win.  Unset, a pack is
# byte-identical to 0.16 (checked against the v0.16.0 tag when git has it).
set -euo pipefail
# Lexical contract: this check asserts lexical-only retrieval, so it pins the model off
# (Memthena's own embedder is on by default).
export MEMTHENA_EMBED=0
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-context-window.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'context-window self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0
unset MEMTHENA_CONTEXT_WINDOW MEMTHENA_MEMORY_SHARE MEMTHENA_PACK_RENDER MEMTHENA_REVIEW_POLICY
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_window
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
for i in 1 2 3 4 5 6; do
  printf '%s\n' '---' 'type: ReviewItem' "title: \"Release step $i\"" "brain_candidate_id: rs$i" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_source_authority: provider' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "human://fixture"' 'brain_schema_version: 3' '---' "# Release step $i" '' "Release checklist step $i: run the release gate, then confirm the packaging output for step $i before tagging. $(printf 'Detail %.0s' $(seq 1 60))" >"$pdir/review/rs$i.md"
  b review decide "$pid" "rs$i" approved --actor human:fixture --reason fixture >/dev/null
done
pack_file() { sed -n 's/.*file=\([^ ]*\).*/\1/p'; }

f="$(b pack build "$pid" --task 'release checklist step' --context-window 4096 | pack_file)"
grep -q 'Budget: about <=615 tokens (15% share) for an assumed 4096-token context window.' "$f" || fail "footer does not state the window: $(tail -5 "$f")"
grep -q '^brain_budget_tokens_approx: 615$' "$f" || fail 'budget not 15% of 4096'
f="$(MEMTHENA_CONTEXT_WINDOW=2048 b pack build "$pid" --task 'release checklist step' | pack_file)"
grep -q '^brain_budget_tokens_approx: 308$' "$f" || fail 'MEMTHENA_CONTEXT_WINDOW not applied'
f="$(MEMTHENA_CONTEXT_WINDOW=1024 b pack build "$pid" --task 'release checklist step' | pack_file)"
grep -q '^brain_budget_tokens_approx: 300$' "$f" || fail 'floor of 300 tokens not applied'
f="$(MEMTHENA_MEMORY_SHARE=25 b pack build "$pid" --task 'release checklist step' --context-window 8192 | pack_file)"
grep -q '^brain_budget_tokens_approx: 2048$' "$f" || fail 'MEMTHENA_MEMORY_SHARE not applied'
f="$(b pack build "$pid" --task 'release checklist step' --context-window 4096 --budget-tokens 900 | pack_file)"
grep -q '^brain_budget_tokens_approx: 900$' "$f" || fail '--budget-tokens must win'
grep -q 'set by --budget-tokens' "$f" || fail 'explicit budget not stated'
set +e; b pack build "$pid" --task x --context-window 12 >/dev/null 2>&1; rc=$?; set -e
[ "$rc" = 64 ] || fail "tiny window should be refused (rc=$rc)"

# Unset: byte-identical to 0.16 (same content-addressed pack file and bytes).
f="$(b pack build "$pid" --task 'release checklist step' | pack_file)"
! grep -q 'context window' "$f" || fail 'window line printed with nothing set'
if git -C "$repo_root" rev-parse -q --verify 'v0.16.0^{commit}' >/dev/null 2>&1; then
  old="$fixture/old"; mkdir -p "$old"; git -C "$repo_root" archive v0.16.0 | tar -x -C "$old"
  new_sum="$(sha256sum "$f" | cut -d' ' -f1)"; rm -f "$f"
  f2="$("$old/bin/memthena" --root "$vault" pack build "$pid" --task 'release checklist step' | pack_file)"
  [ "$f2" = "$f" ] || fail "0.16 selection hash differs: $f2 vs $f"
  [ "$(sha256sum "$f2" | cut -d' ' -f1)" = "$new_sum" ] || fail 'pack bytes differ from 0.16 with nothing set'
fi

# bridge recall and brief follow the window too.
printf 'release checklist step\n' >"$fixture/q.txt"
ctx_bytes() { python3 -c 'import json,sys; d=json.load(sys.stdin); print(len((d.get("context_markdown") or d.get("context") or "").encode()))'; }
wide="$(b bridge recall --source-root "$ws" --project-id "$pid" --query-file "$fixture/q.txt" | ctx_bytes)"
narrow="$(b bridge recall --source-root "$ws" --project-id "$pid" --query-file "$fixture/q.txt" --context-window 2048 | ctx_bytes)"
[ "$narrow" -le $((308 * 4)) ] && [ "$narrow" -lt "$wide" ] || fail "bridge recall did not size to the window (narrow=$narrow wide=$wide)"
explicit="$(MEMTHENA_CONTEXT_WINDOW=2048 b bridge recall --source-root "$ws" --project-id "$pid" --query-file "$fixture/q.txt" --budget-tokens 4000 | ctx_bytes)"
[ "$explicit" = "$wide" ] || fail "--budget-tokens must win for bridge recall ($explicit vs $wide)"
full="$(b brief "$pid" | wc -c)"; small="$(b brief "$pid" --context-window 2048 | wc -c)"
[ "$small" -le 1300 ] || fail "brief not capped by the window ($small bytes)"
[ "$(b brief "$pid" --context-window 2048 --max-bytes 3000 | wc -c)" -ge "$small" ] || fail '--max-bytes must win for brief'
: "$full"
printf '%s\n' 'context-window-self-check=ok'
