#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'source-aware-revocation self-check: %s\n' "$*" >&2; exit 1; }
contains() { grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"; }
not_contains() { ! grep -Fq -- "$2" <<<"$1" || fail "unexpected: $2"; }

vault="$fixture/vault"
work="$fixture/work"
mkdir -p "$vault" "$work"
git -C "$work" init -q
pid="$($cli --root "$vault" project ensure "$work" --id proj_rev | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

# Two-source merged claim (arXiv 2612.28144 consolidation case)
cat >"$pdir/okf/claims/merged-tls.md" <<'EOF'
---
type: Claim
title: TLS minimum version
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources:
  - id: src-a
    resource: sources/a.md
    title: Source A
  - id: src-b
    resource: sources/b.md
    title: Source B
brain_project_id: proj_rev
brain_source_ref: sources/a.md
brain_corroborating_sources: "sources/b.md"
brain_review_state: approved
brain_schema_version: 3
---
# TLS minimum version

Production ingress requires TLS 1.3.[^src-a][^src-b]

[^src-a]: Source A
[^src-b]: Source B
EOF

# Secret-bearing owner-only record must never be altered
cat >"$pdir/okf/claims/secret-keep.md" <<'EOF'
---
type: Claim
title: Owner token
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_rev
brain_owner_only: true
brain_sensitivity: restricted
brain_source_ref: sources/a.md
brain_corroborating_sources: "sources/b.md"
brain_review_state: approved
brain_schema_version: 3
---
# Owner token

api_key: sk-proj-abcdef0123456789abcdef0123456789
EOF
secret_sha="$(shasum -a 256 "$pdir/okf/claims/secret-keep.md" | awk '{print $1}')"

# Derived context packs: one backed ONLY by sources/a.md (must be purged), one backed by both (must stay)
mkdir -p "$pdir/context-packs"
# Packs cite the record they were built from by project-relative path (Expansion line).
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$pdir/context-packs/pack-a-only.md"
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md, sources/b.md\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$pdir/context-packs/pack-ab.md"
# Unrelated pack: cites sources/a.md but was built from another record; must be kept.
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/other-claim.md</code>\n' >"$pdir/context-packs/pack-unrelated.md"
# Same record, backed only by a look-alike of the remaining source (sources/b.md.backup): the revoked
# sources/a.md is a whole token, so this pack is backed solely by the revoked source and is purged.
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md, sources/b.md.backup\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$pdir/context-packs/pack-lookalike.md"
# Same record, revoked source only as a substring (sources/a.md.old): not backed by sources/a.md; kept.
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md.old\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$pdir/context-packs/pack-revoked-lookalike.md"

MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null

# 1. Revoke Source A: preview + confirm -> claim stays active (no over-redaction), A stripped, pack-a-only purged (no over-retention)
prev="$($cli --root "$vault" retract "$pid" merged-tls --source sources/a.md --preview --reason "source A withdrawn")"
contains "$prev" 'mode=receipt'
contains "$prev" 'remaining_sources=1'
contains "$prev" 'still_backed_by=sources/b.md'
tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
[ -n "$tok" ] || fail "missing preview token"

app="$($cli --root "$vault" retract "$pid" merged-tls --source sources/a.md --confirm "$tok" --reason "source A withdrawn")"
contains "$app" 'retraction_apply=ok mode=receipt'
contains "$app" 'claim_state=active'

merged_body="$(cat "$pdir/okf/claims/merged-tls.md")"
contains "$merged_body" 'sources/b.md'
contains "$merged_body" '[^src-b]'
not_contains "$merged_body" 'sources/a.md'
not_contains "$merged_body" '[^src-a]'

[ ! -f "$pdir/context-packs/pack-a-only.md" ] || fail "over-retention: derived pack backed solely by revoked source was not purged"
[ -f "$pdir/context-packs/pack-ab.md" ] || fail "over-redaction: derived pack still backed by sources/b.md was purged"
[ -f "$pdir/context-packs/pack-unrelated.md" ] || fail "unrelated pack citing the same source but not the retracted record was purged"
[ ! -f "$pdir/context-packs/pack-lookalike.md" ] || fail "substring match: sources/b.md.backup counted as remaining sources/b.md"
[ -f "$pdir/context-packs/pack-revoked-lookalike.md" ] || fail "substring match: sources/a.md.old counted as revoked sources/a.md"

# Secret-bearing record untouched byte-for-byte
[ "$(shasum -a 256 "$pdir/okf/claims/secret-keep.md" | awk '{print $1}')" = "$secret_sha" ] || fail "secret-bearing record modified"

# 2. Revoke remaining Source B -> full retraction (remaining_sources=0)
prev2="$($cli --root "$vault" retract "$pid" merged-tls --source sources/b.md --preview --reason "source B withdrawn")"
contains "$prev2" 'retraction_mode=full reason=last-source'
contains "$prev2" 'remaining_sources=0'
tok2="$(printf '%s\n' "$prev2" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
$cli --root "$vault" retract "$pid" merged-tls --source sources/b.md --confirm "$tok2" --reason "source B withdrawn" >/dev/null
MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null
set +e
search_after="$(MEMTHENA_EMBED=0 $cli --root "$vault" search "$pid" "TLS minimum version")"
set -e
not_contains "$search_after" 'okf/claims/merged-tls.md'

lin_py="$repo_root/lib/memory_lineage.py"
sha() { shasum -a 256 "$1" | awk '{print $1}'; }

# 3. Finding 1: "review record <id>" in sources[] is the promotion pointer, not an independent source.
cat >"$pdir/okf/claims/promoted-single.md" <<'EOF'
---
type: Claim
title: Promoted single source
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources: [{resource: "review record rev-123"}]
brain_project_id: proj_rev
brain_source_ref: sources/only.md
brain_review_state: approved
brain_schema_version: 3
---
# Promoted single source

Promoted from one source.
EOF
plan="$(python3 "$lin_py" retract-source-plan --project-dir "$pdir" --ref okf/claims/promoted-single.md --source sources/only.md)"
contains "$plan" 'backing=1 key=sources/only.md remaining=0'
not_contains "$plan" 'review record'

# 4. Finding 5: owner-only record that is not secret-bearing stays byte-for-byte; derived purge still runs.
cat >"$pdir/okf/claims/owner-keep.md" <<'EOF'
---
type: Claim
title: Owner note
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources:
  - resource: sources/a.md
  - resource: sources/b.md
brain_project_id: proj_rev
brain_owner_only: "True"
brain_source_ref: sources/a.md
brain_corroborating_sources: "sources/b.md"
brain_review_state: approved
brain_schema_version: 3
---
# Owner note

Owner prefers morning deploys.
EOF
owner_sha="$(sha "$pdir/okf/claims/owner-keep.md")"
mkdir -p "$pdir/projections"
printf 'type: EvidenceProjection\nbrain_source_ref: "okf/claims/owner-keep.md"\nbacked by sources/a.md\n' >"$pdir/projections/projection_owner.md"
strip="$(python3 "$lin_py" retract-source-strip --project-dir "$pdir" --ref okf/claims/owner-keep.md --source sources/a.md --remaining sources/b.md)"
contains "$strip" 'retract_source_strip=ok'
[ "$(sha "$pdir/okf/claims/owner-keep.md")" = "$owner_sha" ] || fail "owner-only record was rewritten"
[ ! -f "$pdir/projections/projection_owner.md" ] || fail "derived projection of owner-only record backed solely by revoked source was not purged"

# 5. Finding 3: --ref confinement.
outside="$fixture/outside"
mkdir -p "$outside/claims"
printf -- '---\ntype: Claim\ntitle: Outside\nsources:\n  - resource: sources/a.md\n  - resource: sources/b.md\nbrain_source_ref: sources/a.md\n---\nOutside record sources/a.md\n' >"$outside/claims/victim.md"
outside_sha="$(sha "$outside/claims/victim.md")"
reject() {
  local label="$1" ref="$2" rc=0
  python3 "$lin_py" retract-source-strip --project-dir "$pdir" --ref "$ref" --source sources/a.md --remaining sources/b.md >/dev/null 2>"$fixture/err" || rc=$?
  [ "$rc" -ne 0 ] || fail "ref not rejected ($label): $ref"
  [ "$(sha "$outside/claims/victim.md")" = "$outside_sha" ] || fail "outside file rewritten ($label): $ref"
}
reject absolute "$outside/claims/victim.md"
reject dotdot "../../../outside/claims/victim.md"
reject dotdot-inside "okf/claims/../../../../outside/claims/victim.md"
reject dotdot-component "okf/../okf/claims/merged-tls.md"
ln -s "$outside/claims/victim.md" "$pdir/okf/claims/link-out.md"
reject symlink-file "okf/claims/link-out.md"
[ -L "$pdir/okf/claims/link-out.md" ] || fail "symlink target was replaced"
ln -s "$outside/claims" "$pdir/okf/linked-dir"
reject symlink-parent "okf/linked-dir/victim.md"

# Symlinked projections/ and context-packs/ subdirectories must not be purged through.
mkdir -p "$outside/packs"
printf 'type: ContextPack\nExpansion: <code>okf/claims/merged-tls.md</code>\nsources/a.md\n' >"$outside/packs/outside-pack.md"
ln -s "$outside/packs" "$pdir/projections/linked"
ln -s "$outside/packs/outside-pack.md" "$pdir/context-packs/linked-pack.md"
ln -s "$outside/packs" "$pdir/context-packs/linked-dir"
strip="$(python3 "$lin_py" retract-source-strip --project-dir "$pdir" --ref okf/claims/merged-tls.md --source sources/b.md --remaining none)"
[ -f "$outside/packs/outside-pack.md" ] || fail "purge followed a symlinked directory or deleted through a symlink"
[ -L "$pdir/context-packs/linked-pack.md" ] || fail "symlink file inside context-packs was deleted"

# Whole projections/ directory as a symlink to outside.
mv "$pdir/projections" "$fixture/projections-real"
ln -s "$outside/packs" "$pdir/projections"
python3 "$lin_py" retract-source-strip --project-dir "$pdir" --ref okf/claims/merged-tls.md --source sources/b.md --remaining none >/dev/null
[ -f "$outside/packs/outside-pack.md" ] || fail "purge followed projections/ symlinked to an outside directory"
rm "$pdir/projections"
mv "$fixture/projections-real" "$pdir/projections"

# 6. Finding 4: a failing strip must fail the retraction closed (exit 75), not print retraction_apply=ok.
cat >"$pdir/okf/claims/strip-fail.md" <<'EOF'
---
type: Claim
title: Strip failure
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources:
  - resource: sources/f1.md
  - resource: sources/f2.md
brain_project_id: proj_rev
brain_source_ref: sources/f1.md
brain_corroborating_sources: "sources/f2.md"
brain_review_state: approved
brain_schema_version: 3
---
# Strip failure

Two sources back this claim.
EOF
MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null
prevf="$($cli --root "$vault" retract "$pid" strip-fail --source sources/f1.md --preview --reason "f1 withdrawn")"
tokf="$(printf '%s\n' "$prevf" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
chmod a-w "$pdir/okf/claims"
rc=0
appf="$($cli --root "$vault" retract "$pid" strip-fail --source sources/f1.md --confirm "$tokf" --reason "f1 withdrawn" 2>"$fixture/strip-fail.err")" || rc=$?
chmod u+w "$pdir/okf/claims"
[ "$rc" -eq 75 ] || fail "strip failure did not fail closed with 75 (rc=$rc, out=$appf)"
not_contains "$appf" 'retraction_apply=ok'
contains "$(cat "$fixture/strip-fail.err")" 'retraction incomplete'
contains "$(cat "$fixture/strip-fail.err")" 'receipt tombstone written: okf/retractions/receipts/strip-fail--src-'


# ---- Alexis PR2 red-team regressions (temp fixtures only) ----
ax_setup() { # fresh vault; sets ax_vault ax_pdir
  ax_vault="$(mktemp -d "$fixture/ax.XXXXXX")"
  local ax_work; ax_work="$(mktemp -d "$fixture/axw.XXXXXX")"
  git -C "$ax_work" init -q
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" project ensure "$ax_work" --id proj_ax >/dev/null
  ax_pdir="$ax_vault/projects/proj_ax"
  mkdir -p "$ax_pdir/sources" "$ax_pdir/context-packs" "$ax_pdir/projections"
  printf 'TLS 1.3 required.\n' >"$ax_pdir/sources/a.md"
  printf 'TLS 1.3 confirmed.\n' >"$ax_pdir/sources/b.md"
}
ax_claim() { # id extra-frontmatter
  cat >"$ax_pdir/okf/claims/$1.md" <<EOF
---
type: Claim
title: Claim $1
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources:
  - id: src-a
    resource: sources/a.md
    title: Source A
  - id: src-b
    resource: sources/b.md
    title: Source B
brain_project_id: proj_ax
$2
brain_source_ref: sources/a.md
brain_corroborating_sources: "sources/b.md"
brain_review_state: approved
brain_schema_version: 3
---
# Claim $1

Production ingress requires TLS 1.3.[^src-a][^src-b]

[^src-a]: Source A
[^src-b]: Source B
EOF
}
ax_retract() { # id source [extra args]; prints preview and confirm output
  local id="$1" src="$2"; shift 2
  local prev tok
  set +e
  prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$id" --source "$src" --preview --reason x "$@" 2>&1)"
  set -e
  printf '%s\n' "$prev"
  tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
  [ -n "$tok" ] || return 0
  set +e
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$id" --source "$src" --confirm "$tok" --reason x "$@" 2>&1
  set -e
}

# 7. HIGH-1: restricted / private / legacy private / share-scoped / owner-only targets stay byte-for-byte.
ax_setup
ax_claim h1-restricted 'brain_sensitivity: restricted'
ax_claim h1-private 'brain_sensitivity: private'
ax_claim h1-legacy 'sensitivity: private'
ax_claim h1-owner-scope 'brain_share_scope: this-owner'
ax_claim h1-agent-scope 'brain_share_scope: this-agent'
ax_claim h1-owner 'brain_owner_only: true'
for v in h1-restricted h1-private h1-legacy h1-owner-scope h1-agent-scope h1-owner; do
  printf "\n# keep this comment\napi_key: 'single_quoted_secret_value_123'\n" >>"$ax_pdir/okf/claims/$v.md"
done
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
for v in h1-restricted h1-private h1-legacy h1-owner-scope h1-agent-scope h1-owner; do
  b="$(sha "$ax_pdir/okf/claims/$v.md")"
  python3 "$lin_py" retract-source-strip --project-dir "$ax_pdir" --ref "okf/claims/$v.md" --source sources/a.md --remaining sources/b.md >/dev/null
  [ "$(sha "$ax_pdir/okf/claims/$v.md")" = "$b" ] || fail "HIGH-1: protected record $v was rewritten"
done
b="$(sha "$ax_pdir/okf/claims/h1-restricted.md")"
ax_retract h1-restricted sources/a.md >/dev/null
[ "$(sha "$ax_pdir/okf/claims/h1-restricted.md")" = "$b" ] || fail "HIGH-1: retract --source rewrote restricted target"
b="$(sha "$ax_pdir/okf/claims/h1-owner.md")"
ax_retract h1-owner sources/a.md >/dev/null
[ "$(sha "$ax_pdir/okf/claims/h1-owner.md")" = "$b" ] || fail "HIGH-1: retract --source rewrote owner-only target"

# 8. HIGH-2 / HIGH-3: scoped principal cannot delete or learn from another principal's hidden records.
ax_setup
ax_claim shared-claim 'brain_topic_id: none'
cat >"$ax_pdir/okf/claims/bob-support.md" <<'EOF'
---
type: Claim
title: Bob support
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_ax
brain_principal: bob
brain_sensitivity: private
brain_owner_only: true
brain_supports: okf/claims/shared-claim.md
brain_source_ref: sources/bob-confidential-merger-2026.md
brain_review_state: approved
brain_schema_version: 3
---
# Bob support

Bob private support.
EOF
cat >"$ax_pdir/context-packs/bob-private-pack.md" <<'EOF'
---
type: ContextPack
brain_principal: bob
brain_owner_only: true
brain_sensitivity: private
brain_evidence_refs: sources/a.md
---
Expansion: <code>okf/claims/shared-claim.md</code>
EOF
cat >"$ax_pdir/projections/bob-private-proj.md" <<'EOF'
---
type: EvidenceProjection
brain_principal: bob
brain_sensitivity: private
brain_source_ref: "okf/claims/shared-claim.md"
---
backed by sources/a.md
EOF
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/shared-claim.md</code>\n' >"$ax_pdir/context-packs/shared-a-pack.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
set +e
probe="$($cli --root "$ax_vault" retract proj_ax shared-claim --principal alice --source nonexistent --preview --reason x 2>&1)"
set -e
not_contains "$probe" 'bob-confidential'
set +e
hidden="$($cli --root "$ax_vault" retract proj_ax shared-claim --principal alice --source sources/bob-confidential-merger-2026.md --preview --reason x 2>&1)"
set -e
not_contains "$hidden" 'retraction_preview=ok'
contains "$hidden" 'source does not back this claim'
plan_unscoped="$(python3 "$lin_py" retract-source-plan --project-dir "$ax_pdir" --ref okf/claims/shared-claim.md --source sources/a.md)"
contains "$plan_unscoped" 'sources/bob-confidential-merger-2026.md'
python3 - "$lin_py" "$ax_pdir" <<'PY'
import sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
from pathlib import Path
target = Path(sys.argv[2]) / "okf/claims/shared-claim.md"
sup = ml.belief_support(ml.Vault(sys.argv[2], "alice"), target)
assert "sources/bob-confidential-merger-2026.md" not in sup, sup
sup0 = ml.belief_support(ml.Vault(sys.argv[2], ""), target)
assert "sources/bob-confidential-merger-2026.md" in sup0, sup0
PY
out="$(ax_retract shared-claim sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
not_contains "$out" 'bob-confidential'
[ -f "$ax_pdir/context-packs/bob-private-pack.md" ] || fail "HIGH-2: alice deleted bob's private pack"
[ -f "$ax_pdir/projections/bob-private-proj.md" ] || fail "HIGH-2: alice deleted bob's private projection"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "HIGH-2: shared revoked-only pack visible to alice was not purged"

# 9. HIGH-4 / MEDIUM-1: real pack build output, stale citations, independent sources, last source.
ax_setup
ax_claim merged-tls 'brain_topic_id: none'
ax_claim other-claim 'brain_topic_id: other'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" pack build proj_ax --agent tester --task "TLS minimum version" >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" pack build proj_ax --agent ev --task "merged-tls" --require-evidence >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" memory projection build proj_ax okf/claims/merged-tls.md >/dev/null
real_pack="$(ls "$ax_pdir"/context-packs/tester-*.md)"
ev_pack="$(ls "$ax_pdir"/context-packs/ev-*.md)"
real_proj="$(ls "$ax_pdir"/projections/projection_*.md)"
contains "$(cat "$real_pack")" 'Expansion: <code>okf/claims/merged-tls.md</code>'
contains "$(cat "$real_pack")" 'brain_evidence_refs: "none"'
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md, sources/c.md\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$ax_pdir/context-packs/pack-ac.md"
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$ax_pdir/context-packs/pack-a-only.md"
out="$(ax_retract merged-tls sources/a.md)"
contains "$out" 'retraction_apply=ok mode=receipt'
[ ! -f "$ax_pdir/context-packs/pack-a-only.md" ] || fail "HIGH-4: revoked-only pack survived partial strip"
[ -f "$ax_pdir/context-packs/pack-ac.md" ] || fail "MEDIUM-1: pack backed by revoked and independent sources/c.md was deleted"
[ -f "$real_pack" ] || fail "HIGH-4: real pack still backed by sources/b.md was deleted on partial strip"
[ -f "$ev_pack" ] || fail "HIGH-4: real evidence pack still backed by sources/b.md was deleted on partial strip"
for f in "$real_pack" "$ev_pack"; do
  sect="$(awk '/^### /{s=""} {s=s $0 "\n"} /^Expansion: <code>okf\/claims\/merged-tls.md/{printf "%s", s}' "$f")"
  [ -n "$sect" ] || fail "could not find merged-tls section in ${f##*/}"
  not_contains "$sect" '[^src-a]'
  contains "$sect" '[^src-b]'
done
not_contains "$(cat "$real_proj")" '[^src-a]'
contains "$(cat "$real_proj")" '[^src-b]'
# the other record's section keeps its own citations
contains "$(cat "$real_pack")" '[^src-a]: Source A'
out="$(ax_retract merged-tls sources/b.md)"
contains "$out" 'retraction_apply=ok'
[ ! -f "$real_pack" ] || fail "HIGH-4: real pack of record survived last-source retraction"
[ ! -f "$ev_pack" ] || fail "HIGH-4: real evidence pack survived last-source retraction"
[ ! -f "$real_proj" ] || fail "HIGH-4: real projection survived last-source retraction"

# 10. MEDIUM-3: brain_source_ref is never replaced by human-verification.
ax_setup
ax_claim c6 'verified: [{by: "human:ads", at: "2026-12-21T00:00:00Z"}]'
ax_claim c7 'verified: [{by: "human:ads", at: "2026-12-21T00:00:00Z"}]'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
ax_retract c6 sources/a.md >/dev/null
contains "$(cat "$ax_pdir/okf/claims/c6.md")" 'brain_source_ref: sources/b.md'
python3 "$lin_py" retract-source-strip --project-dir "$ax_pdir" --ref okf/claims/c7.md --source sources/a.md --remaining human-verification >/dev/null
! grep -Fq 'brain_source_ref: human-verification' "$ax_pdir/okf/claims/c7.md" || fail "MEDIUM-3: brain_source_ref set to human-verification"
! grep -Fq 'brain_source_ref: sources/a.md' "$ax_pdir/okf/claims/c7.md" || fail "MEDIUM-3: revoked brain_source_ref kept"

# 11. LOW-1: receipt refuses a symlink at the receipt path; no predictable pid temp file.
ax_setup
ax_claim low1 'brain_topic_id: l'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
mkdir -p "$ax_pdir/okf/retractions/receipts"
lh="$(printf '%s' sources/a.md | sha256sum | cut -c1-12)"
printf 'victim\n' >"$fixture/low1-victim.txt"
ln -s "$fixture/low1-dangling.txt" "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
out="$(ax_retract low1 sources/a.md)"
contains "$out" 'receipt tombstone path is a symlink'
[ ! -e "$fixture/low1-dangling.txt" ] || fail "LOW-1: wrote through dangling receipt symlink"
rm "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
ln -s "$fixture/low1-victim.txt" "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
ax_retract low1 sources/a.md >/dev/null
[ "$(cat "$fixture/low1-victim.txt")" = victim ] || fail "LOW-1: receipt symlink target modified"
rm "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
out="$(ax_retract low1 sources/a.md)"
contains "$out" 'retraction_apply=ok mode=receipt'
[ -f "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md" ] || fail "LOW-1: receipt not written"
[ -z "$(find "$ax_pdir/okf/retractions/receipts" -name '.receipt.*' -o -name '*.tmp.*')" ] || fail "LOW-1: receipt temp file left behind"
! grep -Fq 'receipt_file}.tmp.$$' "$cli" || fail "LOW-1: predictable pid temp file still used for receipts"



# 12. HIGH (review 20261222-0024 finding 1/2): frontmatter preceded by a '#' comment,
# a UTF-8 BOM, a '...' line or leading blank lines on another principal's derived
# pack/projection must not be deleted or leaked by the other principal, on the
# strip path, the partial-strip CLI path and the last-source (full retraction) purge.
px_prefix() { # variant -> writes prefix bytes
  case "$1" in
    comment) printf '# note\n' ;;
    bom) printf '\xef\xbb\xbf' ;;
    dots) printf '...\n' ;;
    blank) printf '\n\n' ;;
  esac
}
px_bob_derived() { # record-id
  local v
  for v in comment bom dots blank; do
    { px_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/bob-$v-pack.md"
    { px_prefix "$v"; printf -- '---\ntype: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\n---\nbacked by sources/a.md\n' "$1"; } >"$ax_pdir/projections/bob-$v-proj.md"
  done
}
px_bob_intact() { # label
  local v
  for v in comment bom dots blank; do
    [ -f "$ax_pdir/context-packs/bob-$v-pack.md" ] || fail "$1: alice deleted bob's $v-prefixed pack"
    [ -f "$ax_pdir/projections/bob-$v-proj.md" ] || fail "$1: alice deleted bob's $v-prefixed projection"
  done
}
px_tok() { # id source [extra args]
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$1" --source "$2" --preview --reason x "${@:3}" 2>&1 | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1
}
# 12a. strip path (helper) and partial-strip CLI path.
ax_setup
ax_claim px-two 'brain_topic_id: none'
px_bob_derived px-two
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-two.md</code>\n' >"$ax_pdir/context-packs/shared-a-pack.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
python3 "$lin_py" retract-source-strip --project-dir "$ax_pdir" --principal alice --ref okf/claims/px-two.md --source sources/a.md --remaining sources/b.md >/dev/null
px_bob_intact "strip path"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "strip path: shared revoked-only pack was not purged"
ax_setup
ax_claim px-two 'brain_topic_id: none'
px_bob_derived px-two
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-two.md</code>\n' >"$ax_pdir/context-packs/shared-a-pack.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
out="$(ax_retract px-two sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
px_bob_intact "partial-strip CLI path"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "partial-strip CLI path: shared revoked-only pack was not purged"
# 12b. last-source retraction (full retraction, shell derived purge) by alice.
px_t="$(px_tok px-two sources/b.md --principal alice)"
[ -n "$px_t" ] || fail "missing last-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-two --source sources/b.md --confirm "$px_t" --reason x --principal alice 2>&1)" || fail "last-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
px_bob_intact "last-source purge path"
not_contains "$out" 'bob-'
# 12c. last-source retraction of a single-source claim, no partial strip before.
ax_setup
ax_claim px-solo 'brain_topic_id: none'
sed -i '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/px-solo.md"
px_bob_derived px-solo
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
px_t="$(px_tok px-solo sources/a.md --principal alice)"
[ -n "$px_t" ] || fail "missing single-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-solo --source sources/a.md --confirm "$px_t" --reason x --principal alice 2>&1)" || fail "single-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
px_bob_intact "single-source last-source purge path"
# 12d. retract-source-plan returns 66 for a hidden record with prefixed frontmatter.
for v in comment bom dots blank; do
  ax_claim "px-bob-$v" 'brain_principal: bob'
  { px_prefix "$v"; cat "$ax_pdir/okf/claims/px-bob-$v.md"; } >"$ax_pdir/okf/claims/px-bob-$v.tmp"
  mv "$ax_pdir/okf/claims/px-bob-$v.tmp" "$ax_pdir/okf/claims/px-bob-$v.md"
  rc=0
  plan="$(python3 "$lin_py" retract-source-plan --project-dir "$ax_pdir" --principal alice --ref "okf/claims/px-bob-$v.md" --source sources/a.md 2>&1)" || rc=$?
  [ "$rc" -eq 66 ] || fail "retract-source-plan --principal alice on bob's $v-prefixed record returned $rc (want 66): $plan"
  not_contains "$plan" 'sources/'
done
# 12e. truly unfenced hand-written derived files keep working: bob-scoped stays for alice, shared is purged.
ax_setup
ax_claim px-unf 'brain_topic_id: none'
printf '# hand-written\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-unf.md</code>\n' >"$ax_pdir/context-packs/unfenced-bob.md"
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-unf.md</code>\n' >"$ax_pdir/context-packs/unfenced-shared.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
out="$(ax_retract px-unf sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
[ -f "$ax_pdir/context-packs/unfenced-bob.md" ] || fail "unfenced bob pack deleted by alice"
[ ! -f "$ax_pdir/context-packs/unfenced-shared.md" ] || fail "unfenced shared revoked-only pack was not purged"

# 13. MEDIUM (review 20261222-0024 finding 3): a failed derived purge on last-source
# retraction leaves no tombstone, releases the lock, and the same confirm can be retried.
if [ "$(id -u)" -ne 0 ]; then
  ax_setup
  ax_claim px-last 'brain_topic_id: none'
  printf 'type: ContextPack\nbrain_evidence_refs: sources/b.md\nExpansion: <code>okf/claims/px-last.md</code>\n' >"$ax_pdir/context-packs/last-b-pack.md"
  printf 'type: EvidenceProjection\nbrain_source_ref: "okf/claims/px-last.md"\nbacked by sources/b.md\n' >"$ax_pdir/projections/last-b-proj.md"
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
  out="$(ax_retract px-last sources/a.md)"
  contains "$out" 'retraction_apply=ok mode=receipt'
  px_sha="$(sha "$ax_pdir/okf/claims/px-last.md")"
  px_t="$(px_tok px-last sources/b.md)"
  [ -n "$px_t" ] || fail "missing last-source preview token"
  chmod 555 "$ax_pdir/context-packs" "$ax_pdir/projections"
  rc=0
  out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-last --source sources/b.md --confirm "$px_t" --reason x 2>&1)" || rc=$?
  chmod 755 "$ax_pdir/context-packs" "$ax_pdir/projections"
  [ "$rc" -eq 75 ] || fail "failed last-source derived purge did not exit 75 (rc=$rc): $out"
  contains "$out" 'derived source purge failed'
  not_contains "$out" 'tombstone written:'
  not_contains "$out" 'retraction_apply=ok'
  [ ! -e "$ax_pdir/okf/retractions/px-last.md" ] || fail "failed last-source derived purge left a tombstone"
  [ "$(sha "$ax_pdir/okf/claims/px-last.md")" = "$px_sha" ] || fail "failed last-source derived purge changed the canonical record"
  [ -z "$(find "$ax_vault/.locks" -name '*.lock')" ] || fail "lock not released after failed last-source derived purge"
  rc=0
  out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-last --source sources/b.md --confirm "$px_t" --reason x 2>&1)" || rc=$?
  [ "$rc" -eq 0 ] || fail "retry of the same last-source confirm failed (rc=$rc): $out"
  contains "$out" 'retraction_apply=ok'
  [ -f "$ax_pdir/okf/retractions/px-last.md" ] || fail "retried last-source confirm wrote no tombstone"
  [ ! -f "$ax_pdir/context-packs/last-b-pack.md" ] || fail "derived pack survived retried last-source confirm"
  [ ! -f "$ax_pdir/projections/last-b-proj.md" ] || fail "derived projection survived retried last-source confirm"
  [ "$(sha "$ax_pdir/okf/claims/px-last.md")" = "$px_sha" ] || fail "last-source retraction changed the canonical record"
  rc=0
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-last --source sources/b.md --confirm "$px_t" --reason x >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 65 ] || fail "completed last-source confirm was not refused as used (rc=$rc)"
else
  printf 'source-aware-revocation self-check: skipping unwritable-directory test as root\n'
fi

# 14. Evidence/bridge readers: a source whose frontmatter is preceded by a '#'
# comment, a UTF-8 BOM, a '...' line or leading blank lines must still have its
# brain_principal read, so another principal's recall/bridge output never
# includes it or its excerpt, while its owner still gets it.
pe_vault="$(mktemp -d "$fixture/pe.XXXXXX")"
pe_ws="$(mktemp -d "$fixture/pew.XXXXXX")"
pe_rec="$fixture/pe-rec"; mkdir -p "$pe_rec"
git -C "$pe_ws" init -q
MEMTHENA_EMBED=0 $cli --root "$pe_vault" project ensure "$pe_ws" --id proj_pe >/dev/null
pe_pdir="$pe_vault/projects/proj_pe"
cat >"$fixture/pe-embedder.sh" <<'EMBEDDER'
#!/usr/bin/env bash
if [ "${1:-}" = "--batch-manifest" ]; then
  while IFS=$'\t' read -r view vector; do
    [ -n "$view" ] || continue
    printf 'model: fixture-evidence\ndimensions: 2\nvector: 0 1\n' >"$vector"
  done <"$2"
  exit 0
fi
printf 'model: fixture-evidence\ndimensions: 2\nvector: 0 1\n'
EMBEDDER
chmod 755 "$fixture/pe-embedder.sh"
pe_prefix() { # variant
  case "$1" in
    comment) printf '# note\n' ;;
    bom) printf '\xef\xbb\xbf' ;;
    dots) printf '...\n' ;;
    blank) printf '\n\n' ;;
  esac
}
# pe_capture DEFER: capture one HermesTurn per prefix (plus plain bob/alice).
pe_capture() {
  local defer="$1" spec name pre who word
  for spec in plain:none:bob:PLAINWORD prefixed-comment:comment:bob:COMMENTWORD prefixed-bom:bom:bob:BOMWORD prefixed-dots:dots:bob:DOTSWORD prefixed-blank:blank:bob:BLANKWORD alice-plain:none:alice:ALICEWORD; do
    IFS=: read -r name pre who word <<<"$spec"
    { pe_prefix "$pre"; printf -- '---\ntype: HermesTurn\ntitle: "Note %s"\nbrain_request_id: req_%s\nbrain_principal: %s\nbrain_observed_at: "2026-12-01T00:00:00Z"\n---\n## User content\n\nPrivate zanzibar ledger %s says the vault code is QUOKKA-%s.\n\n## Assistant content\n\nNoted.\n' "$name" "${name//-/_}" "$who" "$word" "$name"; } >"$pe_rec/$name.md"
    MEMTHENA_CACHE_DIR="$fixture/pe-cache" MEMTHENA_WORK_AUTORUN=0 MEMTHENA_DEFER_EVIDENCE_INDEX="$defer" MEMTHENA_EMBEDDER="$fixture/pe-embedder.sh" MEMTHENA_EMBEDDER_VERSION=fixture \
      $cli --root "$pe_vault" bridge capture --source-root "$pe_ws" --project-id proj_pe --record "$pe_rec/$name.md" >/dev/null 2>&1 || fail "bridge capture of $name failed"
  done
}
pe_reset() { # fresh project with the same id
  rm -rf "$pe_vault" "$fixture/pe-cache"
  mkdir -p "$pe_vault"
  MEMTHENA_EMBED=0 $cli --root "$pe_vault" project ensure "$pe_ws" --id proj_pe >/dev/null
}
# pe_expect WORD PRINCIPAL MODE: recall WORD as PRINCIPAL and check visibility.
pe_expect() { # word caller mode strategy expect(visible|hidden) label
  local word="$1" who="$2" mode="$3" strat="$4" expect="$5" label="$6" out rc=0
  local -a extra=()
  case "$mode" in require) extra=(--require-evidence) ;; evidence) extra=(--intent evidence) ;; esac
  out="$(MEMTHENA_CACHE_DIR="$fixture/pe-cache" MEMTHENA_EMBEDDER="$fixture/pe-embedder.sh" MEMTHENA_QUERY_EMBEDDER="$fixture/pe-embedder.sh" MEMTHENA_EMBEDDER_VERSION=fixture \
    $cli --root "$pe_vault" bridge recall --source-root "$pe_ws" --project-id proj_pe --query-file "$fixture/pe-$word.txt" --principal "$who" --strategy "$strat" "${extra[@]}" 2>"$fixture/pe-recall.err")" || rc=$?
  [ "$rc" -eq 0 ] || fail "$label: bridge recall ($word, $who, $mode, $strat) exited $rc"
  printf '%s' "$word" >"$fixture/pe-word"
  printf '%s' "$out" >"$fixture/pe-out.json"
  python3 - "$fixture/pe-out.json" "$word" "$expect" "$label $who/$mode/$strat" <<'PY' || exit 1
import json, sys
path, word, expect, label = sys.argv[1:]
d = json.load(open(path))
hits = [r for r in d.get("results", []) if word in (r.get("excerpt") or "")]
in_results = any(word in json.dumps(r) for r in d.get("results", []))
in_ctx = word in (d.get("context_markdown") or "")
if expect == "hidden":
    if in_results or in_ctx:
        sys.exit(f"source-aware-revocation self-check: {label}: {word} leaked to another principal")
elif expect == "visible-if-present":
    for r in d.get("results", []):
        if r.get("principal") not in ("bob", None) and str(r.get("path", "")).startswith("sources/"):
            sys.exit(f"source-aware-revocation self-check: {label}: bob got a row owned by {r.get('principal')!r}")
else:
    if not hits or not in_ctx:
        sys.exit(f"source-aware-revocation self-check: {label}: owner did not get {word}")
    for r in hits:
        if "brain_principal" in (r.get("excerpt") or ""):
            sys.exit(f"source-aware-revocation self-check: {label}: excerpt of {word} includes frontmatter")
        owner = "alice" if word == "ALICEWORD" else "bob"
        if r.get("principal") != owner:
            sys.exit(f"source-aware-revocation self-check: {label}: {word} reported principal {r.get('principal')!r}, want {owner!r}")
PY
}
for w in PLAINWORD COMMENTWORD BOMWORD DOTSWORD BLANKWORD ALICEWORD; do printf '%s\n' "$w" >"$fixture/pe-$w.txt"; done
pe_matrix() { # label
  local label="$1" w mode strat
  for w in PLAINWORD COMMENTWORD BOMWORD DOTSWORD BLANKWORD; do
    for mode in plain require evidence; do
      pe_expect "$w" alice "$mode" lexical hidden "$label"
      pe_expect "$w" bob "$mode" lexical visible "$label"
    done
  done
  for mode in plain require; do
    pe_expect ALICEWORD bob "$mode" lexical hidden "$label"
    pe_expect ALICEWORD alice "$mode" lexical visible "$label"
  done
  for strat in hybrid vector; do
    for w in COMMENTWORD BOMWORD DOTSWORD BLANKWORD; do
      pe_expect "$w" alice require "$strat" hidden "$label"
      # Vector ranking with the stub embedder need not return the exact
      # lexical match, so only check the owner never gets someone else's row.
      pe_expect "$w" bob require "$strat" visible-if-present "$label"
    done
  done
}
for pe_defer in 0 1; do
  pe_reset
  pe_capture "$pe_defer"
  pe_ix="$(MEMTHENA_CACHE_DIR="$fixture/pe-cache" $cli --root "$pe_vault" index path proj_pe)"
  pe_matrix "deferred=$pe_defer"
  if [ "$pe_defer" = 1 ]; then
    [ -f "$pe_ix/evidence-vectors.tsv" ] || fail "deferred evidence index was not built"
    for v in comment bom dots blank; do
      awk -F '\t' -v pat="prefixed-$v-md.md" 'NR > 1 && index($1, pat) { found=1; if ($8 != "bob") bad=1 } END { exit !(found && !bad) }' "$pe_ix/evidence-vectors.tsv" \
        || fail "deferred evidence index row for bob's $v source does not record principal bob"
    done
    # Stale rows written by the old batch reader (empty principal) must not
    # make bob's prefixed sources visible to alice.
    awk -F '\t' 'BEGIN { OFS="\t" } NR > 1 && index($1, "prefixed-") { $8 = "" } { print }' "$pe_ix/evidence-vectors.tsv" >"$pe_ix/evidence-vectors.stale"
    mv "$pe_ix/evidence-vectors.stale" "$pe_ix/evidence-vectors.tsv"
    pe_matrix "deferred=1 stale evidence index"
  else
    # Stale v1 sources-meta cache with empty principals for prefixed sources.
    pe_meta="$pe_ix/evidence-sources-meta.tsv"
    [ -f "$pe_meta" ] || fail "sources-meta cache was not written"
    awk -F '\t' 'BEGIN { OFS="\t" } NR == 1 { print "# llm-brain evidence-sources-meta v1"; next } index($1, "prefixed-") { $2 = ""; $3 = ""; $4 = "" } { print }' "$pe_meta" >"$pe_meta.stale"
    mv "$pe_meta.stale" "$pe_meta"
    touch -d '1 hour ago' "$pe_pdir"/sources/*.md
    touch -d '30 minutes ago' "$pe_meta"
    pe_matrix "deferred=0 stale v1 sources-meta cache"
    [ "$(head -1 "$pe_meta")" = "# llm-brain evidence-sources-meta v2" ] || fail "stale v1 sources-meta cache was not rebuilt"
  fi
done

# 15. _derived_meta reads prefixed fenced frontmatter, so an unscoped
# last-source strip does not over-delete a prefixed pack/projection that
# declares other live backing.
ax_setup
ax_claim dm-live 'brain_topic_id: none'
for v in none comment bom dots blank; do
  { px_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_evidence_refs: sources/b.md\n---\nExpansion: <code>okf/claims/dm-live.md</code>\nbacked by sources/a.md\n'; } >"$ax_pdir/context-packs/dm-$v-live.md"
  { px_prefix "$v"; printf -- '---\ntype: EvidenceProjection\nbrain_source_ref: "sources/b.md"\n---\nExpansion: <code>okf/claims/dm-live.md</code>\nbacked by sources/a.md\n'; } >"$ax_pdir/projections/dm-$v-live.md"
  { px_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/dm-live.md</code>\nonly sources/a.md\n'; } >"$ax_pdir/context-packs/dm-$v-revoked.md"
done
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
python3 "$lin_py" retract-source-strip --project-dir "$ax_pdir" --ref okf/claims/dm-live.md --source sources/a.md --remaining none >/dev/null || fail "_derived_meta: unscoped last-source strip failed"
for v in none comment bom dots blank; do
  [ -f "$ax_pdir/context-packs/dm-$v-live.md" ] || fail "_derived_meta: unscoped last-source strip deleted the $v-prefixed pack declaring live backing sources/b.md"
  [ -f "$ax_pdir/projections/dm-$v-live.md" ] || fail "_derived_meta: unscoped last-source strip deleted the $v-prefixed projection declaring live backing sources/b.md"
  [ ! -f "$ax_pdir/context-packs/dm-$v-revoked.md" ] || fail "_derived_meta: $v-prefixed pack backed only by revoked sources/a.md survived last-source strip"
done

# 16. Review 20261222-0030 R2 / 20261222-0028 item 1 / R1: a YAML directive
# (%YAML, %TAG), a '... # comment' line, repeated BOMs or a BOM after a comment
# before the opening fence, and unfenced hand-written derived files, must not
# let another principal read or delete bob's record, packs or projections.
rz_prefix() { # variant
  case "$1" in
    yaml) printf '%%YAML 1.2\n' ;;
    tag) printf '%%TAG !e! tag:example.com,2000:app/\n' ;;
    dotsc) printf '... # doc end\n' ;;
    dbom) printf '\xef\xbb\xbf\xef\xbb\xbf' ;;
    cbom) printf '# note\n\xef\xbb\xbf' ;;
  esac
}
rz_variants="yaml tag dotsc dbom cbom"
# 16a. unit: _principal_visible_file fails closed on unparsable fenced
# frontmatter behind any preamble, reads valid prefixed frontmatter, and hides
# bob's unfenced pack from alice while bob still sees it.
python3 - "$lin_py" "$fixture" <<'PY' || exit 1
import sys, tempfile
from pathlib import Path
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
d = Path(tempfile.mkdtemp(dir=sys.argv[2]))
bad = "---\ntype: ContextPack\nbrain_principal: bob\n  bad: [unclosed\n---\nbody\n"
good_bob = "---\ntype: ContextPack\nbrain_principal: bob\n---\nbody\n"
good_alice = "---\ntype: ContextPack\nbrain_principal: alice\n---\nbody\n"
pre = {"none": "", "yaml": "%YAML 1.2\n", "tag": "%TAG !e! tag:example.com,2000:app/\n",
       "dotsc": "... # doc end\n", "dbom": "\ufeff\ufeff", "cbom": "# note\n\ufeff",
       "bom": "\ufeff", "comment": "# note\n", "dots": "...\n"}
for name, p in pre.items():
    for kind, body, want_alice, want_bob in (("bad", bad, False, False),
                                             ("bob", good_bob, False, True),
                                             ("alice", good_alice, True, False)):
        f = d / f"{name}-{kind}.md"
        f.write_text(p + body, encoding="utf-8")
        got_a = ml._principal_visible_file(f, "alice")
        got_b = ml._principal_visible_file(f, "bob")
        if got_a != want_alice or got_b != want_bob:
            sys.exit(f"source-aware-revocation self-check: visibility {name}/{kind}: alice={got_a} bob={got_b}, want alice={want_alice} bob={want_bob}")
    f = d / f"unfenced-{name}.md"
    f.write_text("type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n", encoding="utf-8")
    if ml._principal_visible_file(f, "alice") or not ml._principal_visible_file(f, "bob"):
        sys.exit(f"source-aware-revocation self-check: unfenced bob pack visibility wrong ({name})")
PY
# 16b. retract-source-plan --principal alice on bob's prefixed record returns 66.
ax_setup
for v in $rz_variants; do
  ax_claim "rz-bob-$v" 'brain_principal: bob'
  { rz_prefix "$v"; cat "$ax_pdir/okf/claims/rz-bob-$v.md"; } >"$ax_pdir/okf/claims/rz-bob-$v.tmp"
  mv "$ax_pdir/okf/claims/rz-bob-$v.tmp" "$ax_pdir/okf/claims/rz-bob-$v.md"
done
# A double BOM makes the index build refuse the record; the plan check does not need the index.
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (a double-BOM record may make it refuse; the checks below do not need the index)\n' "$rz_index_rc"
for v in $rz_variants; do
  rc=0
  python3 "$lin_py" retract-source-plan --project-dir "$ax_pdir" --principal alice --ref "okf/claims/rz-bob-$v.md" --source sources/a.md >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 66 ] || fail "16b: retract-source-plan --principal alice on bob's $v-prefixed record returned $rc (want 66)"
done
# 16c. partial strip, then last-source retraction, by alice.
rz_derived() { # record-id
  local v
  for v in $rz_variants; do
    { rz_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/bob-$v-pack.md"
    { rz_prefix "$v"; printf -- '---\ntype: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\n---\nbacked by sources/a.md\n' "$1"; } >"$ax_pdir/projections/bob-$v-proj.md"
    { rz_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\n  bad: [unclosed\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/badbob-$v-pack.md"
    { rz_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: alice\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/alice-$v-pack.md"
  done
  printf -- '---\ntype: ContextPack\nbrain_principal: bob\n  bad: [unclosed\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/badbob-none-pack.md"
  printf 'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/bob-unfenced-pack.md"
  printf 'type: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\nbacked by sources/a.md\n' "$1" >"$ax_pdir/projections/bob-unfenced-proj.md"
  printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/shared-a-pack.md"
}
rz_intact() { # label
  local v
  for v in $rz_variants; do
    [ -f "$ax_pdir/context-packs/bob-$v-pack.md" ] || fail "$1: alice deleted bob's $v-prefixed pack"
    [ -f "$ax_pdir/projections/bob-$v-proj.md" ] || fail "$1: alice deleted bob's $v-prefixed projection"
    [ -f "$ax_pdir/context-packs/badbob-$v-pack.md" ] || fail "$1: alice deleted bob's unparsable $v-prefixed pack"
  done
  [ -f "$ax_pdir/context-packs/badbob-none-pack.md" ] || fail "$1: alice deleted bob's unparsable pack"
  [ -f "$ax_pdir/context-packs/bob-unfenced-pack.md" ] || fail "$1: alice deleted bob's unfenced pack"
  [ -f "$ax_pdir/projections/bob-unfenced-proj.md" ] || fail "$1: alice deleted bob's unfenced projection"
}
ax_setup
ax_claim rz-two 'brain_topic_id: none'
rz_derived rz-two
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
out="$(ax_retract rz-two sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
rz_intact "16c partial strip"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "16c: shared revoked-only pack was not purged"
for v in $rz_variants; do
  [ ! -f "$ax_pdir/context-packs/alice-$v-pack.md" ] || fail "16c: alice's own $v-prefixed revoked-only pack was not purged (own prefixed pack hidden from its owner)"
done
rz_t="$(px_tok rz-two sources/b.md --principal alice)"
[ -n "$rz_t" ] || fail "16c: missing last-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rz-two --source sources/b.md --confirm "$rz_t" --reason x --principal alice 2>&1)" || fail "16c: last-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
rz_intact "16c last-source purge"
not_contains "$out" 'bob-'
# 16d. single-source last-source retraction by alice (shell derived purge only).
ax_setup
ax_claim rz-solo 'brain_topic_id: none'
sed -i '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/rz-solo.md"
rz_derived rz-solo
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
rz_t="$(px_tok rz-solo sources/a.md --principal alice)"
[ -n "$rz_t" ] || fail "16d: missing single-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rz-solo --source sources/a.md --confirm "$rz_t" --reason x --principal alice 2>&1)" || fail "16d: single-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
rz_intact "16d single-source last-source purge"

# 17. Unfenced hand-written derived files whose header sits behind a BOM on the
# first header line (leading BOM, double BOM, or a comment/blank/... line then a
# BOM), a YAML directive or a '... # comment' line keep their brain_principal,
# so alice can neither see nor delete bob's unfenced pack or projection.
uf_prefix() { # variant
  case "$1" in
    bom) printf '\xef\xbb\xbf' ;;
    dbom) printf '\xef\xbb\xbf\xef\xbb\xbf' ;;
    cbom) printf '# note\n\xef\xbb\xbf' ;;
    blankbom) printf '\n\xef\xbb\xbf' ;;
    dotsbom) printf '...\n\xef\xbb\xbf' ;;
    yaml) printf '%%YAML 1.2\n' ;;
    dotsc) printf '... # doc end\n' ;;
  esac
}
uf_variants="bom dbom cbom blankbom dotsbom yaml dotsc"
python3 - "$lin_py" "$fixture" "$uf_variants" <<'PY' || exit 1
import sys, tempfile
from pathlib import Path
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
d = Path(tempfile.mkdtemp(dir=sys.argv[2]))
B = "\ufeff"
pre = {"bom": B, "dbom": B + B, "cbom": "# note\n" + B, "blankbom": "\n" + B,
       "dotsbom": "...\n" + B, "yaml": "%YAML 1.2\n", "dotsc": "... # doc end\n", "none": ""}
for name in sys.argv[3].split() + ["none"]:
    for who in ("bob", "alice"):
        f = d / f"uf-{name}-{who}.md"
        f.write_text(pre[name] + f"type: ContextPack\nbrain_principal: {who}\nbrain_evidence_refs: sources/a.md\n", encoding="utf-8")
        a_sees = ml._principal_visible_file(f, "alice")
        b_sees = ml._principal_visible_file(f, "bob")
        want = (who == "alice", who == "bob")
        if (a_sees, b_sees) != want:
            sys.exit(f"source-aware-revocation self-check: 17 unfenced {name}/{who}: alice={a_sees} bob={b_sees}, want {want}")
        meta = ml._derived_meta(f.read_text(encoding="utf-8"))
        if meta.get("brain_evidence_refs") != "sources/a.md":
            sys.exit(f"source-aware-revocation self-check: 17 _derived_meta lost refs of unfenced {name}/{who}: {meta}")
PY
uf_derived() { # record-id
  local v
  for v in $uf_variants; do
    { uf_prefix "$v"; printf 'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/uf-bob-$v-pack.md"
    { uf_prefix "$v"; printf 'type: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\nbacked by sources/a.md\n' "$1"; } >"$ax_pdir/projections/uf-bob-$v-proj.md"
    { uf_prefix "$v"; printf 'type: ContextPack\nbrain_principal: alice\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/uf-alice-$v-pack.md"
  done
}
uf_bob_intact() { # label
  local v
  for v in $uf_variants; do
    [ -f "$ax_pdir/context-packs/uf-bob-$v-pack.md" ] || fail "$1: alice deleted bob's unfenced $v pack"
    [ -f "$ax_pdir/projections/uf-bob-$v-proj.md" ] || fail "$1: alice deleted bob's unfenced $v projection"
  done
}
# 17a. partial strip then last-source retraction by alice.
ax_setup
ax_claim uf-two 'brain_topic_id: none'
uf_derived uf-two
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (a double-BOM record may make it refuse; the checks below do not need the index)\n' "$rz_index_rc"
out="$(ax_retract uf-two sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
uf_bob_intact "17a partial strip"
uf_t="$(px_tok uf-two sources/b.md --principal alice)"
[ -n "$uf_t" ] || fail "17a: missing last-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax uf-two --source sources/b.md --confirm "$uf_t" --reason x --principal alice 2>&1)" || fail "17a: last-source confirm by alice failed: $out"
uf_bob_intact "17a last-source purge"
# 17b. single-source last-source retraction by alice (shell derived purge, cached and direct field readers).
ax_setup
ax_claim uf-solo 'brain_topic_id: none'
sed -i '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/uf-solo.md"
uf_derived uf-solo
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (a double-BOM record may make it refuse; the checks below do not need the index)\n' "$rz_index_rc"
uf_t="$(px_tok uf-solo sources/a.md --principal alice)"
[ -n "$uf_t" ] || fail "17b: missing single-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax uf-solo --source sources/a.md --confirm "$uf_t" --reason x --principal alice 2>&1)" || fail "17b: single-source confirm by alice failed: $out"
uf_bob_intact "17b single-source last-source purge"

# 18. Last-source retraction via retract --source still purges the feedback of
# the record's packs (the packs are purged before the tombstone, so the
# affected list must be recorded before that purge).
ax_setup
ax_claim fb-solo 'brain_topic_id: none'
sed -i '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/fb-solo.md"
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/fb-solo.md</code>\n' >"$ax_pdir/context-packs/fb-solo-pack.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" feedback record proj_ax --pack context-packs/fb-solo-pack.md --usefulness useful --notes 'fb-solo pack was very helpful phrase' >/dev/null || fail "18: feedback record failed"
uf_t="$(px_tok fb-solo sources/a.md)"
[ -n "$uf_t" ] || fail "18: missing preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax fb-solo --source sources/a.md --confirm "$uf_t" --reason x 2>&1)" || fail "18: last-source confirm failed: $out"
contains "$out" 'retraction_apply=ok'
[ ! -f "$ax_pdir/context-packs/fb-solo-pack.md" ] || fail "18: pack survived last-source retraction"
! grep -rqF 'very helpful phrase' "$ax_pdir/feedback" || fail "18: feedback text of the purged pack survived last-source retraction"
grep -rqF 'brain_purged_for: fb-solo' "$ax_pdir/feedback" || fail "18: feedback of the purged pack was not marked purged"

printf 'source-aware-revocation self-check passed\n'
