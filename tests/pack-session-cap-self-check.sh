#!/usr/bin/env bash
# A pack holds at most 2 records from one capture session
# (MEMTHENA_PACK_GROUP_CAP, 0 = off), and shows each record's independent
# source count by default (MEMTHENA_PACK_SOURCE_COUNT=0 = off).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"; cli="$root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-pack-cap.XXXXXX")"; trap 'rm -rf "$fixture"' EXIT
fail() { printf 'pack session-cap self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; mkdir -p "$fixture/ws"; project_id="proj_cap"
b project ensure "$fixture/ws" --id "$project_id" >/dev/null
claims="$vault/projects/$project_id/okf/claims"; mkdir -p "$claims"
claim() { # id title session
  printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' 'generated: {by: "human:test", at: "2026-10-01T00:00:00Z"}' \
    "sources: [{resource: \"log $1\"}]" "brain_project_id: $project_id" "brain_claim_id: $1" 'brain_review_state: approved' \
    "brain_provenance: \"episode://$3\"" 'brain_source_authority: human-directive' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# $2" '' "The gateway rotation note $1 says rotate the gateway keys weekly." >"$claims/$1.md"
}
for n in 1 2 3 4 5 6; do claim "chatty$n" "Gateway rotation chatty $n" session-one; done
claim quiet_a 'Gateway rotation quiet A' session-two
claim quiet_b 'Gateway rotation quiet B' session-three
pack_of() { sed -n 's/.*file=\([^ ]*\).*/\1/p'; }
pack="$(b pack build "$project_id" --task 'gateway rotation keys' --budget-tokens 4000 | pack_of)"
[ -f "$pack" ] || fail "no pack: $pack"
chatty="$(grep -oE 'okf/claims/chatty[0-9]\.md' "$pack" | sort -u | wc -l | tr -d ' ')"
[ "$chatty" -le 2 ] && [ "$chatty" -ge 1 ] || fail "session cap not applied: $chatty chatty records"
grep -Fq 'okf/claims/quiet_a.md' "$pack" && grep -Fq 'okf/claims/quiet_b.md' "$pack" || fail 'other sessions crowded out'
grep -Fq 'Session cap: 4 more record(s)' "$pack" || fail "cap not noted in footer: $(grep -i cap "$pack" || true)"
grep -Fq 'Independent sources: <code>' "$pack" || fail 'source count not shown by default'
off="$(MEMTHENA_PACK_GROUP_CAP=0 MEMTHENA_PACK_SOURCE_COUNT=0 b pack build "$project_id" --task 'gateway rotation keys' --budget-tokens 4000 | pack_of)"
[ "$(grep -oE 'okf/claims/chatty[0-9]\.md' "$off" | sort -u | wc -l | tr -d ' ')" -gt 2 ] || fail 'cap off switch ignored'
! grep -Fq 'Independent sources: <code>' "$off" || fail 'source count off switch ignored'
printf 'pack session-cap self-check passed\n'
