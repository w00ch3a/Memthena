#!/usr/bin/env bash
# Sections 9-13, 15 and 16 of the source-aware revocation checks (split from
# tests/source-aware-revocation-self-check.sh so each part fits the quick-gate cap).
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/source-aware-revocation-common.sh"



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
"$lin_core" retract-source-strip --project-dir "$ax_pdir" --ref okf/claims/c7.md --source sources/a.md --remaining human-verification >/dev/null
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
"$lin_core" retract-source-strip --project-dir "$ax_pdir" --principal alice --ref okf/claims/px-two.md --source sources/a.md --remaining sources/b.md >/dev/null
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
sed -i.bak '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/px-solo.md"
rm -f "$ax_pdir/okf/claims/px-solo.md.bak"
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
  plan="$("$lin_core" retract-source-plan --project-dir "$ax_pdir" --principal alice --ref "okf/claims/px-bob-$v.md" --source sources/a.md 2>&1)" || rc=$?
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
"$lin_core" retract-source-strip --project-dir "$ax_pdir" --ref okf/claims/dm-live.md --source sources/a.md --remaining none >/dev/null || fail "_derived_meta: unscoped last-source strip failed"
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
python3 - "$lin_core" "$fixture" <<'PY' || exit 1
import sys, tempfile
from pathlib import Path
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

d = Path(tempfile.mkdtemp(dir=sys.argv[2]))
bad = "---\ntype: ContextPack\nbrain_principal: bob\n  bad: [unclosed\n---\nbody\n"
good_bob = "---\ntype: ContextPack\nbrain_principal: bob\n---\nbody\n"
good_alice = "---\ntype: ContextPack\nbrain_principal: alice\n---\nbody\n"
pre = {"none": "", "yaml": "%YAML 1.2\n", "tag": "%TAG !e! tag:example.com,2000:app/\n",
       "dotsc": "... # doc end\n", "dbom": "\ufeff\ufeff", "cbom": "# note\n\ufeff",
       "bom": "\ufeff", "comment": "# note\n", "dots": "...\n"}
# Core hides a fence behind '... # comment', a double BOM, or a BOM after a
# comment. Those shapes stay hidden from every caller, including the owner.
hidden_preamble = {"dotsc", "dbom", "cbom"}
for name, p in pre.items():
    for kind, body, want_alice, want_bob in (("bad", bad, False, False),
                                             ("bob", good_bob, False, True),
                                             ("alice", good_alice, True, False)):
        if name in hidden_preamble:
            want_alice, want_bob = False, False
        f = d / f"{name}-{kind}.md"
        f.write_text(p + body, encoding="utf-8")
        got_a = _pv(f, "alice")
        got_b = _pv(f, "bob")
        if got_a != want_alice or got_b != want_bob:
            sys.exit(f"source-aware-revocation self-check: visibility {name}/{kind}: alice={got_a} bob={got_b}, want alice={want_alice} bob={want_bob}")
    f = d / f"unfenced-{name}.md"
    f.write_text("type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n", encoding="utf-8")
    if _pv(f, "alice") or not _pv(f, "bob"):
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
  "$lin_core" retract-source-plan --project-dir "$ax_pdir" --principal alice --ref "okf/claims/rz-bob-$v.md" --source sources/a.md >/dev/null 2>&1 || rc=$?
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
  case "$v" in
    dotsc|dbom|cbom)
      [ -f "$ax_pdir/context-packs/alice-$v-pack.md" ] || fail "16c: alice's own $v-prefixed pack was deleted even though the preamble is hidden from every caller"
      ;;
    *)
      [ ! -f "$ax_pdir/context-packs/alice-$v-pack.md" ] || fail "16c: alice's own $v-prefixed revoked-only pack was not purged (own prefixed pack hidden from its owner)"
      ;;
  esac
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
sed -i.bak '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/rz-solo.md"
rm -f "$ax_pdir/okf/claims/rz-solo.md.bak"
rz_derived rz-solo
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
rz_t="$(px_tok rz-solo sources/a.md --principal alice)"
[ -n "$rz_t" ] || fail "16d: missing single-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rz-solo --source sources/a.md --confirm "$rz_t" --reason x --principal alice 2>&1)" || fail "16d: single-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
rz_intact "16d single-source last-source purge"



printf 'source-aware-revocation-packs self-check passed\n'
