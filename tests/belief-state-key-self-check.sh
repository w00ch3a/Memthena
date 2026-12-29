#!/usr/bin/env bash
# Belief-check covers state-key changes, with no
# human in the loop.  A newer value that only shares brain_state_key with a
# fact backed by more independent sources is kept as a contested candidate:
# the well-supported value stays current (packs and recall note the dispute),
# no review item is raised for a person and `review decide` does not exit 75.
# The candidate is promoted automatically once its independent support
# reaches the current value's.  Reconfirmations and keys with a
# single-source current value go straight through; --overrule-belief stays
# an optional manual path.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-belief-key.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset MEMTHENA_BELIEF_MIN_SUPPORT MEMTHENA_REVIEW_POLICY
fail() { printf 'belief state-key self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; mkdir -p "$fixture/ws"
b project ensure "$fixture/ws" --id proj_k >/dev/null
pdir="$vault/projects/proj_k"; claims="$pdir/okf/claims"
claim() { # id body key source at [extra]
  printf '%s\n' '---' 'type: Claim' "title: \"$1\"" 'status: stable' "generated: {by: \"agent:x\", at: \"$5\"}" 'sources: [{resource: "fixture"}]' 'brain_project_id: proj_k' "brain_claim_id: $1" 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal' "brain_state_key: $3" "brain_source_ref: \"sources/$4.md\"" ${6:+"$6"} 'brain_schema_version: 3' '---' "# $1" '' "$2" >"$claims/$1.md"
}
review() { # id body key source
  printf '%s\n' '---' 'type: ReviewItem' "title: \"$1\"" 'brain_project_id: proj_k' "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: provider' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "human://fixture"' "brain_state_key: $3" "brain_source_ref: \"sources/$4.md\"" 'brain_schema_version: 3' '---' "# $1" '' "$2" >"$pdir/review/$1.md"
}
try() { set +e; out="$("$@" 2>&1)"; rc=$?; set -e; }
checks=()
# Three independent sources agree on the DNS provider.
claim dns-a 'The production DNS provider is Bunyip DNS.' prod.dns a 2026-11-01T00:00:00Z
claim dns-b 'Bunyip DNS serves production DNS.' prod.dns b 2026-11-02T00:00:00Z 'brain_supports: ["okf/claims/dns-a.md"]'
claim dns-c 'Production DNS is on Bunyip.' prod.dns c 2026-11-03T00:00:00Z 'brain_supports: ["okf/claims/dns-a.md"]'
# One source backs the current CDN value.
claim cdn 'The CDN is Platypus CDN.' prod.cdn one 2026-11-01T00:00:00Z

recall() { printf '%s\n' "$1" >"$fixture/q.txt"; b bridge recall --source-root "$fixture/ws" --project-id proj_k --query-file "$fixture/q.txt" --intent current_state --strategy lexical --budget-tokens 600; }
pack() { b pack build proj_k --task "$1" | sed -n 's/.*file=\([^ ]*\).*/\1/p'; }

# 1. Not contested: a reconfirmation of the same value, and a key whose current value has one source.
review r-same 'Production DNS is on Bunyip.' prod.dns d
try b review decide proj_k r-same approved --actor agent:x --reason t
[ "$rc" = 0 ] && [ -f "$claims/r-same.md" ] || fail "reconfirmation not promoted (rc=$rc): $out"
review r-cdn 'The CDN is Wombat CDN.' prod.cdn two
try b review decide proj_k r-cdn approved --actor agent:x --reason t
[ "$rc" = 0 ] && [ -f "$claims/r-cdn.md" ] || fail "single-source key change not promoted (rc=$rc): $out"
checks+=(reconfirm_ok=ok equal_support_ok=ok)

# 2. A single-source newer value for the well-supported key is contested, not
# held: rc 0, no person needed, the supported value stays current.  The
# reconfirmation above is the newest record and carries the support it restates.
review r-out 'The production DNS provider is Drop Bear DNS.' prod.dns blog
try b review decide proj_k r-out approved --actor agent:x --reason t
[ "$rc" = 0 ] || fail "state-key outlier needs a person (rc=$rc): $out"
[ ! -f "$claims/r-out.md" ] || fail 'outlier became canonical'
grep -Fq 'promotion=contested' <<<"$out" && grep -Fq 'reason=belief-outlier-state-key' <<<"$out" || fail "contest not shown: $out"
grep -Fxq 'brain_review_reason: contested-state-key' "$pdir/review/r-out.md" || fail 'contest not recorded'
grep -Fxq 'brain_review_state: proposed' "$pdir/review/r-out.md" || fail 'contested candidate left the candidate state'
! ls "$pdir/review"/belief_*.md >/dev/null 2>&1 || fail 'a review item was raised for a person'
grep -Fq $'\tbelief-contested\t' "$pdir/audit.v2.tsv" || fail 'contest not audited'
p="$(pack 'production DNS provider')"
grep -Fq 'Bunyip' "$p" && ! grep -Fq 'Drop Bear' "$p" || fail 'pack switched to the outlier'
grep -Fq 'disputed by a newer, less-supported value (1 vs 4 independent sources)' "$p" || fail "pack lacks the dispute note: $(grep -n disput "$p" || true)"
r="$(recall 'production DNS provider')"
grep -Fq 'disputed by a newer, less-supported value' <<<"$r" && ! grep -Fq 'Drop Bear' <<<"$r" || fail 'recall lacks the dispute note or shows the outlier'
checks+=(outlier_contested=ok no_human_item=ok pack_keeps_supported=ok dispute_noted=ok)

# 3. Auto-promotion: once as many independent sources agree, the newest
# agreeing candidate is promoted with no person involved; the agreeing
# candidates are closed as corroboration and their sources count as support.
review r-out2 'The production DNS provider is Drop Bear DNS.' prod.dns blog2
try b review decide proj_k r-out2 approved --actor agent:x --reason t
[ "$rc" = 0 ] && [ ! -f "$claims/r-out2.md" ] || fail "two of four sources replaced the value (rc=$rc): $out"
review r-out3 'The production DNS provider is Drop Bear DNS.' prod.dns blog3
review r-out4 'The production DNS provider is Drop Bear DNS.' prod.dns blog4
try b review decide proj_k r-out4 approved --actor agent:x --reason t
[ "$rc" = 0 ] && [ -f "$claims/r-out4.md" ] || fail "corroborated value not promoted (rc=$rc): $out"
for id in r-out r-out2 r-out3; do
  grep -Fxq 'brain_review_reason: state-key-corroborated' "$pdir/review/$id.md" || fail "$id not closed as corroboration"
done
grep -q '^brain_corroborating_sources: .*sources/blog.md' "$claims/r-out4.md" || fail 'corroborating sources not kept as support'
p="$(pack 'production DNS provider')"
grep -Fq 'Drop Bear' "$p" && ! grep -Fq 'disputed by' "$p" || fail 'pack did not switch to the corroborated value'
checks+=(auto_promote=ok corroboration_closed=ok)

# 4. --overrule-belief stays optional: a person can still overrule a contest.
review r-ovr 'The production DNS provider is Echidna DNS.' prod.dns forum
try b review decide proj_k r-ovr approved --actor agent:x --reason t
[ "$rc" = 0 ] && [ ! -f "$claims/r-ovr.md" ] || fail "new outlier not contested (rc=$rc): $out"
try b review decide proj_k r-ovr approved --actor human:test --reason 'confirmed migration' --overrule-belief
[ "$rc" = 0 ] && [ -f "$claims/r-ovr.md" ] || fail "overrule did not promote (rc=$rc): $out"
checks+=(overrule_optional=ok)
printf 'belief state-key self-check passed: %s\n' ${checks[*]+"${checks[*]}"}
