#!/usr/bin/env bash
# Record ids are scope-checked.  A command scoped to a
# project or principal errors on an id from another scope (same error as an
# unknown id) instead of reading or changing it.  At promotion an unknown or
# out-of-scope predecessor/dependency is never linked: the bad link is
# dropped with an audit note and the record is promoted without it (no
# review waits for a person).
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-scope-ids.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset MEMTHENA_STRICT_PRINCIPAL
fail() { printf 'scope check self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; mkdir -p "$fixture/wa" "$fixture/wb"
b project ensure "$fixture/wa" --id proj_a >/dev/null
b project ensure "$fixture/wb" --id proj_b >/dev/null
claim() { # project id title body [extra]
  printf '%s\n' '---' 'type: Claim' "title: \"$3\"" 'status: stable' 'generated: {by: "agent:x", at: "2026-11-01T00:00:00Z"}' 'sources: [{resource: "fixture"}]' "brain_project_id: $1" "brain_claim_id: $2" 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal' ${5:+"$5"} 'brain_schema_version: 3' '---' "# $3" '' "$4" >"$vault/projects/$1/okf/claims/$2.md"
}
claim proj_a bob-note 'Bob deploy note' 'Bob deploys on Fridays.' 'brain_principal: bob'
claim proj_a shared 'Team deploy note' 'The team deploys on Mondays.'
claim proj_b other 'Other project note' 'Project B deploys on Sundays.'
try() { set +e; out="$("$@" 2>&1)"; rc=$?; set -e; }
checks=()

# 1. Retract scoped to a principal: out-of-scope == unknown, nothing changes.
before="$(sha256sum "$vault/projects/proj_a/okf/claims/bob-note.md")"
try b retract proj_a bob-note --reason x --preview --principal alice
[ "$rc" = 66 ] && grep -Fq 'canonical item missing in this scope: bob-note' <<<"$out" || fail "out-of-scope retract preview (rc=$rc): $out"
! grep -Fq 'canonical_hash=' <<<"$out" || fail 'out-of-scope retract leaked the record hash'
scoped_msg="$(tail -n 1 <<<"$out" | sed 's/bob-note/ID/')"
try b retract proj_a no-such --reason x --preview --principal alice
[ "$rc" = 66 ] && [ "$(tail -n 1 <<<"$out" | sed 's/no-such/ID/')" = "$scoped_msg" ] || fail "unknown and out-of-scope ids differ (rc=$rc): $out / $scoped_msg"
[ "$before" = "$(sha256sum "$vault/projects/proj_a/okf/claims/bob-note.md")" ] || fail 'record changed'
try b retract proj_a bob-note --reason x --preview --principal bob
[ "$rc" = 0 ] || fail "owner could not preview their own record (rc=$rc): $out"
checks+=(retract_principal_scoped=ok same_error_as_unknown=ok owner_allowed=ok)

# 2. Project scope: an id from another project is unknown here.
try b retract proj_a other --reason x --preview
[ "$rc" = 66 ] || fail "id from proj_b resolved in proj_a (rc=$rc): $out"
try b retract proj_a ../proj_b/okf/claims/other --reason x --preview
[ "$rc" != 0 ] || fail 'path escape accepted'
checks+=(project_scoped=ok)

# 3. Read commands error instead of reading an out-of-scope id.
try b lineage show proj_a --ref bob-note --principal alice
[ "$rc" = 66 ] || fail "lineage show read an out-of-scope id (rc=$rc): $out"
try b stability show proj_a bob-note --principal alice
[ "$rc" = 66 ] || fail "stability show read an out-of-scope id (rc=$rc): $out"
try b state open proj_a bob-note --principal alice
[ "$rc" = 66 ] || fail "state open read an out-of-scope id (rc=$rc): $out"
try b lineage show proj_a --ref shared --principal alice
[ "$rc" = 0 ] || fail "in-scope lineage show failed (rc=$rc): $out"
checks+=(reads_scoped=ok)

# 4. Promotion: an unknown or out-of-scope predecessor/dependency link is
# dropped (audited, recorded on the record), never followed, never held.
pdir="$vault/projects/proj_a"
mkreview() { printf '%s\n' '---' 'type: ReviewItem' "title: \"$2\"" 'brain_project_id: proj_a' "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: user' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "episode://fixture"' "$4" ${5:+"$5"} 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$pdir/review/$1.md"; }
c="$pdir/okf/claims"
mkreview r-unknown 'Deploy day' 'Deploys happen on Tuesdays.' 'brain_supersedes: ["okf/claims/no-such.md"]'
try b review decide proj_a r-unknown approved --actor agent:x --reason t
[ "$rc" = 0 ] && grep -Fq 'link=dropped review_id=r-unknown reason=unknown-reference ref=brain_supersedes=okf/claims/no-such.md' <<<"$out" || fail "unknown predecessor not dropped (rc=$rc): $out"
[ -f "$c/r-unknown.md" ] && ! grep -q '^brain_supersedes:' "$c/r-unknown.md" || fail 'unknown predecessor kept as a link'
grep -q '^brain_dropped_refs: .*unknown-reference' "$c/r-unknown.md" || fail 'dropped link not recorded on the record'
mkreview r-dep 'Deploy check' 'Run the deploy check first.' 'brain_depends_on: ["okf/claims/shared.md", "okf/claims/missing-dep.md"]'
try b review decide proj_a r-dep approved --actor agent:x --reason t
[ "$rc" = 0 ] && grep -Fq 'reason=unknown-reference ref=brain_depends_on=okf/claims/missing-dep.md' <<<"$out" || fail "unknown dependency not dropped (rc=$rc): $out"
grep -q '^brain_depends_on: .*okf/claims/shared.md' "$c/r-dep.md" && ! grep -q '^brain_depends_on: .*missing-dep' "$c/r-dep.md" || fail 'known dependency lost or unknown one kept'
before="$(sha256sum "$c/bob-note.md")"
mkreview r-cross 'Deploy day for Alice' 'Alice deploys on Thursdays.' 'brain_supersedes: ["okf/claims/bob-note.md"]' 'brain_principal: alice'
try b review decide proj_a r-cross approved --actor agent:x --reason t
[ "$rc" = 0 ] && grep -Fq 'reason=out-of-scope-reference' <<<"$out" || fail "cross-owner supersession not dropped (rc=$rc): $out"
! grep -q '^brain_supersedes:' "$c/r-cross.md" || fail 'cross-owner supersession linked'
[ "$before" = "$(sha256sum "$c/bob-note.md")" ] || fail "Bob's record changed"
p="$(b pack build proj_a --task 'Bob deploy day' --principal bob | sed -n 's/.*file=\([^ ]*\).*/\1/p')"
grep -Fq 'Bob deploys on Fridays.' "$p" || fail "Bob's record was replaced for Bob"
grep -Fq $'\tscope-link-dropped\t' "$pdir/audit.v2.tsv" || fail 'dropped link not audited'
! grep -Fq $'\tscope-hold\t' "$pdir/audit.v2.tsv" || fail 'a scope hold was raised'
mkreview r-ok 'Team deploy day' 'The team deploys on Wednesdays now.' 'brain_supersedes: ["okf/claims/shared.md"]'
try b review decide proj_a r-ok approved --actor human:test --reason t --overrule-belief
[ "$rc" = 0 ] && grep -q '^brain_supersedes: .*shared' "$c/r-ok.md" || fail "known in-scope predecessor refused (rc=$rc): $out"
checks+=(unknown_predecessor_dropped=ok unknown_dependency_dropped=ok cross_owner_dropped=ok in_scope_ok=ok)
printf 'scope check self-check passed: %s\n' ${checks[*]+"${checks[*]}"}
