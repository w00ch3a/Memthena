#!/usr/bin/env bash
# Every promotion the safety screens stop resolves
# on the spot (exit 0, audited), never as a hold for a person: title clashes
# and canonical-id collisions here; the other screens have their own tests.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-auto-outcomes.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
fail() { printf 'automatic outcomes self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"

vault="$fixture/vault"; workspace="$fixture/workspace"; project_id="proj_auto"
mkdir -p "$workspace"
"$cli" --root "$vault" project ensure "$workspace" --id "$project_id" >/dev/null
project_dir="$vault/projects/$project_id"; claims="$project_dir/okf/claims"
claim() {
  local id="$1" title="$2" body="$3" at="$4"; shift 4
  {
    printf '%s\n' '---' 'type: Claim' "title: \"$title\"" 'status: stable'
    printf '%s\n' "generated: {by: \"human:test\", at: \"$at\"}" 'sources: [{resource: "self-check fixture"}]'
    printf '%s\n' "brain_project_id: $project_id" "brain_claim_id: $id" 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal'
    while [ $# -gt 0 ]; do printf '%s\n' "$1"; shift; done
    printf '%s\n' 'brain_schema_version: 3' '---' "# $title" '' "$body"
  } >"$claims/$id.md"
}
mkreview() { # id title body [extra frontmatter lines]
  local id="$1" title="$2" body="$3"; shift 3
  {
    printf '%s\n' '---' 'type: ReviewItem' "title: \"$title\"" "brain_project_id: $project_id" "brain_candidate_id: $id" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: user' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "episode://fixture"'
    while [ $# -gt 0 ]; do printf '%s\n' "$1"; shift; done
    printf '%s\n' 'brain_schema_version: 3' '---' "# $title" '' "$body"
  } >"$project_dir/review/$id.md"
}
decide() { set +e; out="$(b review decide "$project_id" "$1" approved --actor human:test --reason fixture "${@:2}" 2>&1)"; rc=$?; set -e; }
checks=()


claim pump 'Pump schedule' 'The pool pump runs from 8 am to 2 pm.' 2026-01-01T00:00:00Z

# 1. Same title, same text: a duplicate, rejected (the record is untouched).
before="$(sha256sum "$claims/pump.md")"
mkreview claim_pump_dup 'Pump schedule' 'The pool pump runs from 8 am to 2 pm.'
decide claim_pump_dup
[ "$rc" = 0 ] && grep -Fq 'promotion=rejected review_id=claim_pump_dup reason=title-duplicate' <<<"$out" || fail "duplicate not rejected on the spot (rc=$rc): $out"
[ ! -f "$claims/claim_pump_dup.md" ] || fail 'duplicate promoted'
grep -Fq 'brain_review_state: rejected' "$project_dir/review/claim_pump_dup.md" && grep -Fq 'brain_duplicate_of: "okf/claims/pump.md"' "$project_dir/review/claim_pump_dup.md" || fail 'duplicate review not marked'
grep -Fq 'title-duplicate-rejected' "$project_dir/audit.v2.tsv" || fail 'duplicate rejection not audited'
[ "$before" = "$(sha256sum "$claims/pump.md")" ] || fail 'existing record changed'
checks+=(title_duplicate_rejected=ok)

# 2. Same title, different text: its own record, both labelled as conflicting.
mkreview claim_pump_new 'Pump schedule' 'The pool pump runs from 10 am to 4 pm in summer.'
decide claim_pump_new
[ "$rc" = 0 ] && grep -Fq 'promotion=conflicted review_id=claim_pump_new reason=title-clash conflicts=okf/claims/pump.md' <<<"$out" || fail "title clash not resolved on the spot (rc=$rc): $out"
[ -f "$claims/claim_pump_new.md" ] || fail 'clashing record not promoted'
grep -Fq 'okf/claims/pump.md' <(sed -n '/^brain_conflicts:/p' "$claims/claim_pump_new.md") || fail 'brain_conflicts not carried to the record'
grep -Fq 'title-clash-conflicted' "$project_dir/audit.v2.tsv" || fail 'title clash not audited'
[ "$before" = "$(sha256sum "$claims/pump.md")" ] || fail 'existing record changed'
s="$(b search "$project_id" 'pool pump schedule')"
# The new record carries the conflict label (it names the other record).
awk -F '\t' '$1 == "okf/claims/claim_pump_new.md" && $4 ~ /conflicted$/ { b=1 } $1 == "okf/claims/pump.md" { a=1 } END { exit !(a && b) }' <<<"$s" || fail "search does not show both, the new one labelled as conflicting: $s"
ls "$project_dir"/review/conflict_*.md >/dev/null 2>&1 && fail 'a conflict review item was raised for a person'
checks+=(title_clash_conflicted=ok)

# 3. A record this review replaces is not a clash (the other same-title one is).
mkreview claim_pump_v2 'Pump schedule' 'The pool pump runs from 9 am to 3 pm.' 'brain_supersedes: ["okf/claims/pump.md"]'
decide claim_pump_v2
[ "$rc" = 0 ] && [ -f "$claims/claim_pump_v2.md" ] || fail "replacement not promoted (rc=$rc): $out"
c="$(sed -n '/^brain_conflicts:/p' "$claims/claim_pump_v2.md")"
grep -Fq 'okf/claims/pump.md' <<<"$c" && fail "replaced record treated as a clash: $c"
grep -Fq 'claim_pump_new' <<<"$c" || fail "other same-title record not named: $c"
checks+=(replacement_not_a_clash=ok)

# 4. Canonical id already taken by another record: rejected, nothing overwritten.
claim claim_taken 'Gate code' 'The side gate code is on the fridge.' 2026-01-01T00:00:00Z
taken="$(sha256sum "$claims/claim_taken.md")"
mkreview claim_taken 'Gate code (new)' 'The side gate has no code any more.'
decide claim_taken
[ "$rc" = 0 ] && grep -Fq 'promotion=rejected review_id=claim_taken reason=canonical-id-taken' <<<"$out" || fail "id collision not resolved on the spot (rc=$rc): $out"
[ "$taken" = "$(sha256sum "$claims/claim_taken.md")" ] || fail 'id collision overwrote the record'
grep -Fq 'id-collision-rejected' "$project_dir/audit.v2.tsv" || fail 'id collision not audited'
checks+=(id_collision_rejected=ok)

# 5. No promotion path prints a hold or exits 73/75 any more.
grep -q 'promotion=held' "$project_dir/audit.v2.tsv" && fail 'hold recorded'
printf 'automatic outcomes self-check passed: %s\n' ${checks[*]+"${checks[*]}"}
