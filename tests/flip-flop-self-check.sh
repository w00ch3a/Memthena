#!/usr/bin/env bash
# A value that swaps back and forth on one state key
# (A -> B -> A, reworded so it is not a byte replay) is held for review
# (reason flip-flop, audit flip-flop-held) instead of auto-resolving.  A new
# value (A -> B -> C) still promotes; --restore-superseded promotes on purpose.
# Like a contest, the hold exits 0 (promotion=held); the review stays proposed.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-flip-flop.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset MEMTHENA_BELIEF_MIN_SUPPORT MEMTHENA_REVIEW_POLICY
fail() { printf 'flip-flop self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_flip
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"; claims="$pdir/okf/claims"
review() { # id title body key source
  printf '%s\n' '---' 'type: ReviewItem' "title: \"$2\"" "brain_project_id: $pid" "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: provider' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "human://fixture"' "brain_state_key: $4" "brain_source_ref: \"sources/$5.md\"" 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$pdir/review/$1.md"
}
decide() { set +e; out="$(b review decide "$pid" "$1" approved --actor agent:x --reason fixture "${@:2}" 2>&1)"; rc=$?; set -e; }

review k1 'Kettle colour' 'The office kettle colour is crimson enamel.' kettle.colour s1
decide k1; [ "$rc" = 0 ] || fail "A: $out"; sleep 1
review k2 'Kettle colour' 'The office kettle colour is cobalt steel.' kettle.colour s2
decide k2; [ "$rc" = 0 ] || fail "B: $out"; sleep 1
review k3 'Kettle colour back' 'Office kettle colour: crimson enamel again, per facilities.' kettle.colour s3
decide k3
[ "$rc" = 0 ] || fail "flip-flop hold must not error (rc=$rc): $out"
printf '%s' "$out" | grep -q 'reason=flip-flop' || fail "hold reason: $out"
[ ! -f "$claims/k3.md" ] || fail 'flip-flop candidate was promoted'
grep -q '^brain_review_reason: flip-flop' "$pdir/review/k3.md" || fail 'review not marked flip-flop'
grep -q '^brain_review_state: proposed' "$pdir/review/k3.md" || fail 'flip-flop candidate was auto-resolved'
grep -q 'flip-flop-held' "$pdir/audit.v2.tsv" || fail 'flip-flop not audited'

# A genuinely new value still promotes.
review k4 'Kettle colour' 'The office kettle colour is matte olive.' kettle.colour s4
decide k4; [ "$rc" = 0 ] && [ -f "$claims/k4.md" ] || fail "new value C was held (rc=$rc): $out"
sleep 1
# A person can promote the revert on purpose.
decide k3 --restore-superseded; [ "$rc" = 0 ] && [ -f "$claims/k3.md" ] || fail "--restore-superseded did not promote (rc=$rc): $out"
# A key with only one earlier value never trips the guard.
review p1 'Pump day' 'The pump runs on Tuesday mornings.' pump.day s5
decide p1; [ "$rc" = 0 ] || fail "pump A: $out"; sleep 1
review p2 'Pump day' 'The pump runs on Thursday evenings.' pump.day s6
decide p2; [ "$rc" = 0 ] || fail "pump B (first change) was held: $out"
b lint >/dev/null 2>&1 || fail 'lint failed'
printf '%s\n' 'flip-flop-self-check=ok'
