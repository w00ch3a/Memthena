#!/usr/bin/env bash
# Sections 1-8. Sections 9-13, 15 and 16 are in tests/source-aware-revocation-packs-self-check.sh; section 14 is in tests/source-aware-revocation-packs-b-self-check.sh (deferred=0) and -packs-c- (deferred=1); sections 17-22 are in tests/source-aware-revocation-principal-self-check.sh.
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/source-aware-revocation-common.sh"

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

lin_core="$repo_root/bin/memthena-core"
[ -x "$lin_core" ] || lin_core="$repo_root/core/target/debug/memthena-core"
export MEMTHENA_CORE="$lin_core"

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
plan="$("$lin_core" retract-source-plan --project-dir "$pdir" --ref okf/claims/promoted-single.md --source sources/only.md)"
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
strip="$("$lin_core" retract-source-strip --project-dir "$pdir" --ref okf/claims/owner-keep.md --source sources/a.md --remaining sources/b.md)"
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
  "$lin_core" retract-source-strip --project-dir "$pdir" --ref "$ref" --source sources/a.md --remaining sources/b.md >/dev/null 2>"$fixture/err" || rc=$?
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
strip="$("$lin_core" retract-source-strip --project-dir "$pdir" --ref okf/claims/merged-tls.md --source sources/b.md --remaining none)"
[ -f "$outside/packs/outside-pack.md" ] || fail "purge followed a symlinked directory or deleted through a symlink"
[ -L "$pdir/context-packs/linked-pack.md" ] || fail "symlink file inside context-packs was deleted"

# Whole projections/ directory as a symlink to outside.
mv "$pdir/projections" "$fixture/projections-real"
ln -s "$outside/packs" "$pdir/projections"
"$lin_core" retract-source-strip --project-dir "$pdir" --ref okf/claims/merged-tls.md --source sources/b.md --remaining none >/dev/null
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
  "$lin_core" retract-source-strip --project-dir "$ax_pdir" --ref "okf/claims/$v.md" --source sources/a.md --remaining sources/b.md >/dev/null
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
plan_unscoped="$("$lin_core" retract-source-plan --project-dir "$ax_pdir" --ref okf/claims/shared-claim.md --source sources/a.md)"
contains "$plan_unscoped" 'sources/bob-confidential-merger-2026.md'
python3 - "$lin_core" "$ax_pdir" <<'PY'
import sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])

import json, os, subprocess
_CORE = os.environ["MEMTHENA_CORE"]

def _pv(path, principal):
    prin = "-" if principal in ("", None) else principal
    out = subprocess.check_output([_CORE, "principal-visible", "--principal", prin, "--path", str(path)], text=True).strip()
    return out == "1"

def _derived_meta_file(path):
    raw = subprocess.check_output([_CORE, "header-json", str(path)], text=True)
    return json.loads(raw).get("derived") or {}

pdir = sys.argv[2]
plan_alice = subprocess.check_output([_CORE, "retract-source-plan", "--project-dir", pdir, "--principal", "alice", "--ref", "okf/claims/shared-claim.md", "--source", "sources/a.md"], text=True)
assert "sources/bob-confidential-merger-2026.md" not in plan_alice, plan_alice
plan0 = subprocess.check_output([_CORE, "retract-source-plan", "--project-dir", pdir, "--ref", "okf/claims/shared-claim.md", "--source", "sources/a.md"], text=True)
assert "sources/bob-confidential-merger-2026.md" in plan0, plan0
PY
out="$(ax_retract shared-claim sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
not_contains "$out" 'bob-confidential'
[ -f "$ax_pdir/context-packs/bob-private-pack.md" ] || fail "HIGH-2: alice deleted bob's private pack"
[ -f "$ax_pdir/projections/bob-private-proj.md" ] || fail "HIGH-2: alice deleted bob's private projection"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "HIGH-2: shared revoked-only pack visible to alice was not purged"

printf 'source-aware-revocation self-check passed\n'
