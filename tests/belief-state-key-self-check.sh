#!/usr/bin/env bash
# 30 Nov (safety-slice gap): belief-check covers state-key changes.  A newer
# value that only shares brain_state_key with a fact backed by more
# independent sources is held for review instead of becoming current on its
# date alone.  Reconfirmations, better-supported changes and keys with a
# single-source current value still go straight through.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/llm-brain"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-belief-key.XXXXXX")"
trap '[ "${LLM_BRAIN_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export LLM_BRAIN_CACHE_DIR="$fixture/cache"
unset LLM_BRAIN_BELIEF_STATE_KEY LLM_BRAIN_BELIEF_MIN_SUPPORT LLM_BRAIN_REVIEW_POLICY
fail() { printf 'belief state-key self-check: %s\n' "$*" >&2; exit 1; }
vault="$fixture/vault"; mkdir -p "$fixture/ws"
b() { "$cli" --root "$vault" "$@"; }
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

# 1. A single-source newer value for the well-supported key is held, with the reason shown.
review r-out 'The production DNS provider is Drop Bear DNS.' prod.dns blog
try b review decide proj_k r-out approved --actor agent:x --reason t
[ "$rc" = 75 ] || fail "state-key outlier not held (rc=$rc): $out"
[ ! -f "$claims/r-out.md" ] || fail 'outlier became canonical'
grep -Fq 'reason=belief-outlier-state-key' <<<"$out" || fail "hold reason not shown: $out"
grep -Fxq 'brain_review_reason: belief-hold-outlier-state-key' "$pdir/review/r-out.md" || fail 'review reason not recorded'
grep -q '^brain_belief_hold: .*via=state-key' "$pdir/review/r-out.md" || fail 'hold detail lacks via=state-key'
grep -Fq $'\tbelief-hold\t' "$pdir/audit.v2.tsv" || fail 'hold not audited'
ls "$pdir/review"/belief_*.md >/dev/null 2>&1 && grep -Fq 'would replace the current value of state key prod.dns' "$pdir"/review/belief_*.md || fail 'conflict record missing or unclear'
p="$(b pack build proj_k --task 'production DNS provider' | sed -n 's/.*file=\([^ ]*\).*/\1/p')"
grep -Fq 'Bunyip' "$p" && ! grep -Fq 'Drop Bear' "$p" || fail 'pack switched to the outlier'
checks+=(outlier_held=ok reason_shown=ok pack_keeps_supported=ok)

# 2. A person can overrule.
try b review decide proj_k r-out approved --actor human:test --reason 'confirmed migration' --overrule-belief
[ "$rc" = 0 ] && [ -f "$claims/r-out.md" ] || fail "overrule did not promote (rc=$rc): $out"
rm -f "$claims/r-out.md"
checks+=(overrule=ok)

# 3. Not held: a reconfirmation of the same value, and a key whose current value has one source.
review r-same 'Production DNS is on Bunyip.' prod.dns d
try b review decide proj_k r-same approved --actor agent:x --reason t
[ "$rc" = 0 ] || fail "reconfirmation held (rc=$rc): $out"
review r-cdn 'The CDN is Wombat CDN.' prod.cdn two
try b review decide proj_k r-cdn approved --actor agent:x --reason t
[ "$rc" = 0 ] || fail "single-source key change held (rc=$rc): $out"
checks+=(reconfirm_ok=ok equal_support_ok=ok)

# 4. Off switch restores 0.14 (date decides).
review r-off 'The production DNS provider is Echidna DNS.' prod.dns forum
try env LLM_BRAIN_BELIEF_STATE_KEY=0 "$cli" --root "$vault" review decide proj_k r-off approved --actor agent:x --reason t
[ "$rc" = 0 ] && [ -f "$claims/r-off.md" ] || fail "off switch ignored (rc=$rc): $out"
checks+=(off_switch=ok)
printf 'belief state-key self-check passed: %s\n' "${checks[*]}"
