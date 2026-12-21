#!/usr/bin/env bash
# 0.17 #7: `pack build --render compact` (or MEMTHENA_PACK_RENDER=compact)
# prints one line per record.  It selects the same records as full rendering
# (same refs, same order), uses at most 60% of the bytes on this fixture, and
# keeps every flag ("Check evidence before acting", "re-verify before acting")
# and the footer.  A context window of 8k or less picks compact by itself.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-pack-compact.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'pack-render-compact self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0
unset MEMTHENA_CONTEXT_WINDOW MEMTHENA_PACK_RENDER MEMTHENA_PACK_LAYOUT MEMTHENA_REVIEW_POLICY MEMTHENA_PACK_ACTION_RISK
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_compact
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
add() { printf '%s\n' '---' 'type: ReviewItem' "title: \"$2\"" "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_source_authority: provider' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "human://fixture"' 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$pdir/review/$1.md"
  b review decide "$pid" "$1" approved --actor human:fixture --reason fixture "${@:4}" >/dev/null; }
add c1 'Release gate order' 'Run the release gate before tagging; the gate covers packaging and upgrades.'
add c2 'Release notes owner' 'Release notes for each tag are drafted by the maintainer, then reviewed.'
add c3 'Release rollback' 'A failed release is rolled back with the previous archive, never patched in place.' --source-outcome failure
add c4 'Release signing' 'Release manifests are signed on the maintainer machine before deploy.'
pack_file() { sed -n 's/.*file=\([^ ]*\).*/\1/p'; }
refs() { awk '/^## Selected Memory/{on=1} on' "$1" | grep -o 'okf/claims/[A-Za-z0-9_.-]*\.md' | awk '!s[$0]++'; }
selected_bytes() { awk '/^## Selected Memory/{on=1} /^Returned [0-9]+ of/{on=0} on' "$1" | wc -c | tr -d ' '; }
for risk in '' high; do
  extra=(); [ -z "$risk" ] || extra=(--action-risk high)
  full="$(b pack build "$pid" --task 'release gate rollback notes signing' ${extra[@]+"${extra[@]}"} | pack_file)"
  compact="$(b pack build "$pid" --task 'release gate rollback notes signing' --render compact ${extra[@]+"${extra[@]}"} | pack_file)"
  [ "$full" != "$compact" ] || fail 'compact and full packs share a file'
  [ "$(refs "$full" | sha256sum)" = "$(refs "$compact" | sha256sum)" ] || fail "selected refs differ: $(refs "$full" | tr '\n' ' ') vs $(refs "$compact" | tr '\n' ' ')"
  [ "$(refs "$full" | wc -l)" -ge 3 ] || fail 'fixture selected too few records'
  fb="$(selected_bytes "$full")"; cb="$(selected_bytes "$compact")"
  [ $((cb * 100)) -le $((fb * 60)) ] || fail "compact is not <= 60% of full ($cb vs $fb bytes, risk=${risk:-none})"
  grep -q 'Check evidence before acting' "$compact" || fail 'compact dropped the check-evidence flag'
  grep -q '^Returned [0-9]* of' "$compact" || fail 'compact dropped the footer'
  grep -q '^brain_pack_render: compact$' "$compact" || fail 'compact not recorded in frontmatter'
  if [ -n "$risk" ]; then
    [ "$(grep -c 're-verify before acting' "$full")" = "$(grep -c 're-verify before acting' "$compact")" ] || fail 'compact changed the re-verify flags'
    grep -q 're-verify before acting' "$compact" || fail 'compact dropped the re-verify flag'
  fi
done
grep -q '^- \*\*Release gate order\*\*: Run the release gate before tagging' "$compact" || fail "compact line shape: $(grep -m1 '^- ' "$compact")"
! grep -q '^brain_pack_render' "$full" || fail 'full pack carries the render field'
# Env switch, auto-pick for small windows, explicit full wins.
f="$(MEMTHENA_PACK_RENDER=compact b pack build "$pid" --task 'release gate' | pack_file)"; grep -q '^brain_pack_render: compact$' "$f" || fail 'MEMTHENA_PACK_RENDER ignored'
f="$(b pack build "$pid" --task 'release gate' --context-window 8192 | pack_file)"; grep -q '^brain_pack_render: compact$' "$f" || fail '8k window did not pick compact'
f="$(b pack build "$pid" --task 'release gate' --context-window 16384 | pack_file)"; ! grep -q '^brain_pack_render' "$f" || fail '16k window picked compact'
f="$(b pack build "$pid" --task 'release gate' --context-window 4096 --render full | pack_file)"; ! grep -q '^brain_pack_render' "$f" || fail '--render full did not win'
set +e; b pack build "$pid" --task x --render tiny >/dev/null 2>&1; rc=$?; set -e; [ "$rc" = 64 ] || fail "bad --render accepted (rc=$rc)"
printf '%s\n' 'pack-render-compact-self-check=ok'
