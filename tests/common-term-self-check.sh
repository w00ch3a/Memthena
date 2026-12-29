#!/usr/bin/env bash
# A query word in most records (here "deploy") must not outrank the
# rare word that names the record you want; MEMTHENA_COMMON_TERM_SHARE=0 is
# the off switch.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"; cli="$root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-common-term.XXXXXX")"; trap 'rm -rf "$fixture"' EXIT
fail() { printf 'common-term self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; mkdir -p "$fixture/ws"; project_id="proj_common"
b project ensure "$fixture/ws" --id "$project_id" >/dev/null
claims="$vault/projects/$project_id/okf/claims"; mkdir -p "$claims"
claim() {
  printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' 'generated: {by: "human:test", at: "2026-10-01T00:00:00Z"}' \
    'sources: [{resource: "fixture"}]' "brain_project_id: $project_id" "brain_claim_id: $1" 'brain_review_state: approved' \
    'brain_source_authority: human-directive' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$claims/$1.md"
}
claim loud 'Deploy runner deploy runner' 'Deploy runner: deploy with the runner, deploy runner again.'
for n in 1 2 3 4 5 6; do claim "filler$n" "Deploy runner note $n" "Service $n deploy runner logs."; done
for n in 1 2 3; do claim "other$n" "Other $n" "Unrelated text about cats number $n."; done
claim target 'Pipeline notes' "$(printf 'The pipeline for the kestrel service has many steps, health checks, waits for traffic, rollouts, approvals, %.0s' 1 2 3 4) deploy runner done."
scores() { b search "$project_id" 'deploy runner kestrel' --limit 3 | awk -F'\t' 'NR>1{s[$1]=$2} END{print s["okf/claims/target.md"], s["okf/claims/loud.md"]}'; }
read -r t_on l_on <<<"$(scores)"; read -r t_off l_off <<<"$(MEMTHENA_COMMON_TERM_SHARE=0 scores)"
[ -n "$t_on" ] && [ -n "$l_on" ] && [ -n "$l_off" ] || fail "fixture rows missing: $t_on $l_on $t_off $l_off"
python3 - "$t_on" "$l_on" "$t_off" "$l_off" <<'PY' || fail "common words not down-weighted: on=$t_on/$l_on off=$t_off/$l_off"
import sys
t_on, l_on, t_off, l_off = map(float, sys.argv[1:])
assert t_on > l_on and t_off > l_off
assert (l_on / t_on) < 0.5 * (l_off / t_off)
PY
printf 'common-term self-check passed\n'
