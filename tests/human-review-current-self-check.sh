#!/usr/bin/env bash
# A human review counts only until the record is edited
# (verified.at >= generated.at), and a governance hold stops non-human
# actors from replacing, retracting or clearing a record.  An agent's change
# to a held record is refused on the spot (review rejected, audited); no
# review waits for a person.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-human-review.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset MEMTHENA_VIA_MCP MEMTHENA_ACTOR
fail() { printf 'human review self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; project_id="proj_review"; mkdir -p "$fixture/ws"
b project ensure "$fixture/ws" --id "$project_id" >/dev/null
pdir="$vault/projects/$project_id"; claims="$pdir/okf/claims"
claim() { # id body generated_at verified_line
  printf '%s\n' '---' 'type: Claim' "title: \"Deploy window $1\"" 'status: stable' "generated: {by: \"agent:fleet\", at: \"$3\"}" ${4:+"$4"} 'sources: [{resource: "fixture"}]' "brain_project_id: $project_id" "brain_claim_id: $1" 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# Deploy window $1" '' "$2" >"$claims/$1.md"
}
core="$repo_root/bin/memthena-core"
[ -x "$core" ] || core="$repo_root/core/target/release/memthena-core"
tier() { "$core" facts "$claims/$1.md" | cut -f4; }
checks=()

# 1. Review after the last edit: human-reviewed.  Review before it: lapsed.
claim fresh 'Deploys run on Tuesdays.' 2026-11-01T00:00:00Z 'verified: {by: "human:ads", at: "2026-11-02T00:00:00Z"}'
claim edited 'Deploys run on Thursdays.' 2026-11-20T00:00:00Z 'verified: {by: "human:ads", at: "2026-11-02T00:00:00Z"}'
claim mixed 'Deploys run on Fridays.' 2026-11-20T00:00:00Z 'verified: [{by: "human:ads", at: "2026-11-02T00:00:00Z"}, {by: "process:ci", at: "2026-11-21T00:00:00Z"}]'
[ "$(tier fresh)" = human-reviewed ] || fail "current review not human-reviewed: $(tier fresh)"
[ "$(tier edited)" = unverified ] || fail "agent edit after review kept the human tier: $(tier edited)"
[ "$(tier mixed)" = machine-confirmed ] || fail "lapsed human + current machine event: $(tier mixed)"
checks+=(current_review_counts=ok lapsed_review_drops=ok)

# 2. Search and packs show the dropped tier; doctor names the lapse.
b index build "$project_id" >/dev/null
b search "$project_id" 'deploys run' | awk -F '\t' '$1 == "okf/claims/edited.md" { print $6 }' | grep -qx unverified || fail "search trust for the edited record: $(b search "$project_id" 'deploys run')"
p="$(b pack build "$project_id" --task 'deploys run thursdays' | sed -n 's/.*file=\([^ ]*\).*/\1/p')"
grep -Fq 'Trust: <code>unverified</code>' "$p" || fail "pack shows the old tier: $(grep -F 'Trust:' "$p")"
b health "$project_id" --json 2>/dev/null | grep -Fq 'human-review-lapsed' || b doctor "$project_id" 2>/dev/null | grep -Fq 'human-review-lapsed' || fail 'no human-review-lapsed finding'
checks+=(search_pack_tier=ok lapse_finding=ok)

# 3. Re-verifying is human-only (not agents, not MCP) and keeps history.
set +e
out="$(b verify "$project_id" edited --reason 'checked' 2>&1)"; rc=$?
set -e
[ "$rc" = 77 ] || fail "agent verify not refused (rc=$rc): $out"
set +e; out="$(MEMTHENA_VIA_MCP=1 b verify "$project_id" edited --reason checked --actor human:ads 2>&1)"; rc=$?; set -e
[ "$rc" = 77 ] && grep -Fq 'not available over MCP' <<<"$out" || fail "MCP verify not refused (rc=$rc): $out"
out="$(b verify "$project_id" edited --reason 'checked with ops' --actor human:ads)"
grep -Fq 'trust=human-reviewed' <<<"$out" || fail "re-verify did not restore the tier: $out"
grep -Fq '2026-11-02T00:00:00Z' "$claims/edited.md" || fail 'older review not kept as history'
grep -Fq 'Deploys run on Thursdays.' "$claims/edited.md" || fail 'body changed by verify'
grep -Fq $'\thuman-verify\t' "$pdir/audit.v2.tsv" || fail 'verify not audited'
checks+=(verify_human_only=ok verify_keeps_history=ok)

# 4. Governance hold: agents cannot replace, retract or clear a held record.
set +e; out="$(b hold set "$project_id" fresh --reason 'legal wording' 2>&1)"; rc=$?; set -e
[ "$rc" = 77 ] || fail "agent could set a hold (rc=$rc): $out"
b hold set "$project_id" fresh --reason 'legal wording' --actor human:ads >/dev/null
grep -q '^brain_governance: hold$' "$claims/fresh.md" || fail 'hold not written'
b hold list "$project_id" | grep -Fq 'okf/claims/fresh.md' || fail 'hold list misses the record'
mkreview() { printf '%s\n' '---' 'type: ReviewItem' "title: \"$2\"" "brain_project_id: $project_id" "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: user' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "episode://fixture"' "$4" 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$pdir/review/$1.md"; }
mkreview over 'Deploy window moved' 'Deploys run on Mondays now.' 'brain_supersedes: ["okf/claims/fresh.md"]'
set +e; out="$(b review decide "$project_id" over approved --actor agent:fleet --reason update 2>&1)"; rc=$?; set -e
[ "$rc" = 0 ] && grep -Fq 'promotion=refused review_id=over reason=governance-hold' <<<"$out" || fail "agent change to a held record not refused (rc=$rc): $out"
[ ! -f "$claims/over.md" ] || fail 'held record replaced'
grep -Fxq 'brain_review_state: rejected' "$pdir/review/over.md" && grep -Fxq 'brain_review_reason: governance-hold-refused' "$pdir/review/over.md" || fail 'refused change left open for a person'
grep -Fq $'\tgovernance-refused\t' "$pdir/audit.v2.tsv" || fail 'refused change not audited'
set +e; out="$(b retract "$project_id" fresh --reason wrong --preview 2>&1)"; rc=$?; set -e
[ "$rc" = 77 ] || fail "agent retract of a held record not refused (rc=$rc): $out"
set +e; out="$(MEMTHENA_VIA_MCP=1 MEMTHENA_ACTOR=human:ads b hold clear "$project_id" fresh --reason x 2>&1)"; rc=$?; set -e
[ "$rc" = 77 ] || fail "hold cleared over MCP (rc=$rc): $out"
grep -Fq $'\tgovernance-hold-refused\t' "$pdir/audit.v2.tsv" || fail 'refusal not audited'
mkreview over2 'Deploy window moved by Ads' 'Deploys run on Mondays now.' 'brain_supersedes: ["okf/claims/fresh.md"]'
out="$(b review decide "$project_id" over2 approved --actor human:ads --overrule-belief --reason 'agreed change')"
grep -Fq 'promotion=ok' <<<"$out" || fail "human could not replace the held record: $out"
b hold clear "$project_id" fresh --reason 'wording settled' --actor human:ads >/dev/null
! grep -q '^brain_governance' "$claims/fresh.md" || fail 'hold not cleared'
checks+=(hold_human_only=ok hold_blocks_agent_replace=ok hold_blocks_agent_retract=ok hold_blocks_mcp_clear=ok human_override=ok)
printf 'human review self-check passed: %s\n' ${checks[*]+"${checks[*]}"}
