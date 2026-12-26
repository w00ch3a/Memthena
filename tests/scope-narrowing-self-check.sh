#!/usr/bin/env bash
# A lesson inherits the narrowest audience of its evidence at
# promotion (and merge).  Owner-only / secret / this-owner evidence makes the
# lesson owner-only; principal-scoped evidence limits its audience; restricted
# evidence makes it restricted.  Per-vault `audience-narrowing = off` in
# memthena.conf turns it off.  `share scope-check` reports over-wide records
# and never edits them.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-scope-narrow.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset MEMTHENA_AUDIENCE_NARROWING MEMTHENA_OWNER_PRINCIPAL MEMTHENA_STRICT_PRINCIPAL MEMTHENA_AGENT_IDENTITY MEMTHENA_SHARE_SCOPE_ENFORCE
fail() { printf 'scope narrowing self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; project_id="proj_narrow"
b project ensure "$ws" --id "$project_id" >/dev/null
pdir="$vault/projects/$project_id"; claims="$pdir/okf/claims"
mkdir -p "$pdir/episodes/2026-12-01"
mkepisode() { # id extra-lines...
  local id="$1"; shift
  { printf '%s\n' '---' 'type: Episode' "brain_episode_id: $id"
    while [ $# -gt 0 ]; do printf '%s\n' "$1"; shift; done
    printf '%s\n' '---' 'synthetic episode'; } >"$pdir/episodes/2026-12-01/$id.md"
}
mkreview() { # id title body provenance [extra]
  local id="$1" title="$2" body="$3" prov="$4"; shift 4
  { printf '%s\n' '---' 'type: ReviewItem' "title: \"$title\"" "brain_project_id: $project_id" "brain_candidate_id: $id" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: user' 'brain_provider_id: fixture' 'brain_provider_version: "1"' "brain_provenance: \"$prov\""
    while [ $# -gt 0 ]; do printf '%s\n' "$1"; shift; done
    printf '%s\n' 'brain_schema_version: 3' '---' "# $title" '' "$body"; } >"$pdir/review/$id.md"
}
decide() { set +e; out="$(b review decide "$project_id" "$1" approved --actor human:test --reason fixture 2>&1)"; rc=$?; set -e; }

mkepisode episode_20261201_owner 'brain_owner_only: true'
mkepisode episode_20261201_alice 'brain_principal: alice'
mkepisode episode_20261201_open
mkepisode episode_20261201_restricted 'brain_sensitivity: restricted'

mkreview from_owner 'Shed lesson' 'The shed key lives under the blue pot.' 'episode://episode_20261201_owner'
decide from_owner; [ "$rc" = 0 ] || fail "owner promote: $out"
grep -q '^brain_share_scope: this-owner$' "$claims/from_owner.md" || fail 'owner-only evidence did not make the lesson this-owner'
grep -q '^brain_owner_only: "true"$' "$claims/from_owner.md" || fail 'brain_owner_only not carried to the record'
grep -q 'scope-narrowed' "$pdir/audit.v2.tsv" || fail 'narrowing not audited'

mkreview from_alice 'Kettle lesson' 'Alice descales the kettle monthly.' 'episode://episode_20261201_alice'
decide from_alice; [ "$rc" = 0 ] || fail "alice promote: $out"
grep -q '^brain_audience: "alice"$' "$claims/from_alice.md" || fail 'principal-scoped evidence did not limit the audience'

mkreview from_open 'Ferry lesson' 'The ferry leaves at nine.' 'episode://episode_20261201_open'
decide from_open; [ "$rc" = 0 ] || fail "open promote: $out"
! grep -q '^brain_audience:\|^brain_owner_only:\|^brain_share_scope: this-owner' "$claims/from_open.md" || fail 'unscoped evidence narrowed the lesson'

mkreview from_restricted 'Vault lesson' 'The lock code changes quarterly.' 'episode://episode_20261201_restricted'
decide from_restricted; [ "$rc" = 0 ] || fail "restricted promote: $out"
grep -q '^brain_sensitivity: restricted$' "$claims/from_restricted.md" || fail 'restricted evidence did not make the lesson restricted'

# Merge: inputs scoped [alice, bob] and [alice] -> the merged lesson is alice only.
printf '%s\n' '---' 'type: Claim' 'title: "Pump A"' 'status: stable' "brain_project_id: $project_id" 'brain_review_state: approved' 'brain_sensitivity: internal' 'brain_audience: "alice, bob"' 'brain_schema_version: 3' '---' '# Pump A' '' 'Pump A runs on Tuesdays.' >"$claims/pump_a.md"
printf '%s\n' '---' 'type: Claim' 'title: "Pump B"' 'status: stable' "brain_project_id: $project_id" 'brain_review_state: approved' 'brain_sensitivity: internal' 'brain_audience: "alice"' 'brain_schema_version: 3' '---' '# Pump B' '' 'Pump B runs on Thursdays.' >"$claims/pump_b.md"
mkreview pumps 'Pump schedule' 'Pump A runs on Tuesdays. Pump B runs on Thursdays.' 'episode://episode_20261201_open' 'brain_merge_of: "okf/claims/pump_a.md, okf/claims/pump_b.md"'
decide pumps; [ "$rc" = 0 ] || fail "merge promote: $out"
grep -q '^brain_audience: "alice"$' "$claims/pumps.md" || fail "merge did not take the narrowest audience: $(grep brain_audience "$claims/pumps.md" || true)"

# Per-vault off switch.
printf '%s\n' '# Memthena vault settings' 'audience-narrowing = off' >"$vault/memthena.conf"
mkreview off_alice 'Toaster lesson' 'Alice unplugs the toaster.' 'episode://episode_20261201_alice'
decide off_alice; [ "$rc" = 0 ] || fail "off promote: $out"
! grep -q '^brain_audience:' "$claims/off_alice.md" || fail 'audience-narrowing = off was ignored'
rm -f "$vault/memthena.conf"

# Report-only health check: the over-wide record is listed, nothing changes.
before="$(sha256sum "$claims/off_alice.md")"
report="$(b share scope-check "$project_id")"
printf '%s\n' "$report" | grep -q $'^okf/claims/off_alice.md\taudience=alice' || fail "scope-check missed the over-wide record: $report"
printf '%s\n' "$report" | grep -q 'over_wide=1 .*report only' || fail "scope-check summary: $report"
[ "$before" = "$(sha256sum "$claims/off_alice.md")" ] || fail 'scope-check changed a record'
b lint >/dev/null 2>&1 || fail 'lint failed after narrowing'
printf '%s\n' 'scope-narrowing-self-check=ok'
