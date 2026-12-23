#!/usr/bin/env bash
# Sections 17-22 of the source-aware revocation checks (split from
# tests/source-aware-revocation-self-check.sh so each part fits the quick-gate cap).
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/source-aware-revocation-common.sh"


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
sed_tmp="$(mktemp "$ax_pdir/okf/claims/uf-solo.md".sed.XXXXXX)"
sed_out="$(mktemp "$ax_pdir/okf/claims/uf-solo.md".out.XXXXXX)"
cp -p "$ax_pdir/okf/claims/uf-solo.md" "$sed_tmp" && cp -p "$ax_pdir/okf/claims/uf-solo.md" "$sed_out" && sed '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$sed_tmp" > "$sed_out" && mv "$sed_out" "$ax_pdir/okf/claims/uf-solo.md"
rm -f "$sed_tmp" "$sed_out"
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
sed_tmp="$(mktemp "$ax_pdir/okf/claims/fb-solo.md".sed.XXXXXX)"
sed_out="$(mktemp "$ax_pdir/okf/claims/fb-solo.md".out.XXXXXX)"
cp -p "$ax_pdir/okf/claims/fb-solo.md" "$sed_tmp" && cp -p "$ax_pdir/okf/claims/fb-solo.md" "$sed_out" && sed '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$sed_tmp" > "$sed_out" && mv "$sed_out" "$ax_pdir/okf/claims/fb-solo.md"
rm -f "$sed_tmp" "$sed_out"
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

# 19. Review 20261222-0036 item 1 (HIGH): a preamble line with whitespace before
# the UTF-8 BOM (" "+BOM, tab+BOM, NBSP+BOM), a line of only U+200B, or a
# comment line followed by " "+BOM, on another principal's fenced or unfenced
# packs, projections and records must not let alice see, delete or learn of
# bob's file. Bob still sees his own; alice's own prefixed packs are purged.
ws_prefix() { # variant
  case "$1" in
    spbom) printf ' \xef\xbb\xbf' ;;
    tabbom) printf '\t\xef\xbb\xbf' ;;
    nbspbom) printf '\xc2\xa0\xef\xbb\xbf' ;;
    zwline) printf '\xe2\x80\x8b\n' ;;
    cspbom) printf '# note\n \xef\xbb\xbf' ;;
    zwfence) printf '\xe2\x80\x8b' ;;
  esac
}
ws_variants="spbom tabbom nbspbom zwline cspbom zwfence"
# 19a. unit: visibility of bob's and alice's fenced and unfenced files, valid
# and unparsable fenced frontmatter, and _derived_meta refs.
python3 - "$lin_py" "$fixture" "$ws_variants" <<'PY' || exit 1
import sys, tempfile
from pathlib import Path
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
d = Path(tempfile.mkdtemp(dir=sys.argv[2]))
B, Z, N = "\ufeff", "\u200b", "\u00a0"
pre = {"spbom": " " + B, "tabbom": "\t" + B, "nbspbom": N + B, "zwline": Z + "\n",
       "cspbom": "# note\n " + B, "zwfence": Z, "plain": ""}
def check(label, f, want):
    got = (ml._principal_visible_file(f, "alice"), ml._principal_visible_file(f, "bob"))
    if got != want:
        sys.exit(f"source-aware-revocation self-check: 19a {label}: alice={got[0]} bob={got[1]}, want {want}")
for name in sys.argv[3].split() + ["plain"]:
    p = pre[name]
    for who in ("bob", "alice"):
        want = (who == "alice", who == "bob")
        f = d / f"f-{name}-{who}.md"
        f.write_text(p + f"---\ntype: ContextPack\nbrain_principal: {who}\n---\nbody\n", encoding="utf-8")
        check(f"fenced {name}/{who}", f, want)
        f = d / f"bad-{name}-{who}.md"
        f.write_text(p + f"---\ntype: ContextPack\nbrain_principal: {who}\n  bad: [unclosed\n---\nbody\n", encoding="utf-8")
        check(f"unparsable fenced {name}/{who}", f, (False, False))
        f = d / f"u-{name}-{who}.md"
        f.write_text(p + f"type: ContextPack\nbrain_principal: {who}\nbrain_evidence_refs: sources/a.md\n", encoding="utf-8")
        check(f"unfenced {name}/{who}", f, want)
        meta = ml._derived_meta(f.read_text(encoding="utf-8"))
        if meta.get("brain_evidence_refs") != "sources/a.md":
            sys.exit(f"source-aware-revocation self-check: 19a _derived_meta lost refs of unfenced {name}/{who}: {meta}")
        # A header line itself prefixed with whitespace + BOM still yields its keys.
        f = d / f"uk-{name}-{who}.md"
        f.write_text(p + f"{p.replace(chr(10), '')}type: ContextPack\n {B}brain_principal: {who}\n{Z}brain_evidence_refs: sources/a.md\n", encoding="utf-8")
        check(f"unfenced prefixed key lines {name}/{who}", f, want)
        meta = ml._derived_meta(f.read_text(encoding="utf-8"))
        if meta.get("brain_evidence_refs") != "sources/a.md":
            sys.exit(f"source-aware-revocation self-check: 19a _derived_meta lost refs of unfenced prefixed keys {name}/{who}: {meta}")
PY
ws_derived() { # record-id
  local v
  for v in $ws_variants; do
    { ws_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/ws-bob-$v-pack.md"
    { ws_prefix "$v"; printf -- '---\ntype: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\n---\nbacked by sources/a.md\n' "$1"; } >"$ax_pdir/projections/ws-bob-$v-proj.md"
    { ws_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\n  bad: [unclosed\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/ws-badbob-$v-pack.md"
    { ws_prefix "$v"; printf 'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/ws-ubob-$v-pack.md"
    { ws_prefix "$v"; printf 'type: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\nbacked by sources/a.md\n' "$1"; } >"$ax_pdir/projections/ws-ubob-$v-proj.md"
    { ws_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: alice\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/ws-alice-$v-pack.md"
    { ws_prefix "$v"; printf 'type: ContextPack\nbrain_principal: alice\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/ws-ualice-$v-pack.md"
  done
  printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/ws-shared-a-pack.md"
}
ws_bob_intact() { # label
  local v
  for v in $ws_variants; do
    [ -f "$ax_pdir/context-packs/ws-bob-$v-pack.md" ] || fail "$1: alice deleted bob's $v pack"
    [ -f "$ax_pdir/projections/ws-bob-$v-proj.md" ] || fail "$1: alice deleted bob's $v projection"
    [ -f "$ax_pdir/context-packs/ws-badbob-$v-pack.md" ] || fail "$1: alice deleted bob's unparsable $v pack"
    [ -f "$ax_pdir/context-packs/ws-ubob-$v-pack.md" ] || fail "$1: alice deleted bob's unfenced $v pack"
    [ -f "$ax_pdir/projections/ws-ubob-$v-proj.md" ] || fail "$1: alice deleted bob's unfenced $v projection"
  done
}
# 19b. partial strip, then last-source retraction, by alice.
ax_setup
ax_claim ws-two 'brain_topic_id: none'
ws_derived ws-two
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (the checks below do not need the index)\n' "$rz_index_rc"
out="$(ax_retract ws-two sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
ws_bob_intact "19b partial strip"
[ ! -f "$ax_pdir/context-packs/ws-shared-a-pack.md" ] || fail "19b: shared revoked-only pack was not purged"
for v in $ws_variants; do
  [ ! -f "$ax_pdir/context-packs/ws-alice-$v-pack.md" ] || fail "19b: alice's own $v pack was not purged"
  [ ! -f "$ax_pdir/context-packs/ws-ualice-$v-pack.md" ] || fail "19b: alice's own unfenced $v pack was not purged"
done
ws_t="$(px_tok ws-two sources/b.md --principal alice)"
[ -n "$ws_t" ] || fail "19b: missing last-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ws-two --source sources/b.md --confirm "$ws_t" --reason x --principal alice 2>&1)" || fail "19b: last-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
ws_bob_intact "19b last-source purge"
not_contains "$out" 'bob-'
# 19c. single-source last-source retraction by alice (shell derived purge, cached and direct readers).
ax_setup
ax_claim ws-solo 'brain_topic_id: none'
sed_tmp="$(mktemp "$ax_pdir/okf/claims/ws-solo.md".sed.XXXXXX)"
sed_out="$(mktemp "$ax_pdir/okf/claims/ws-solo.md".out.XXXXXX)"
cp -p "$ax_pdir/okf/claims/ws-solo.md" "$sed_tmp" && cp -p "$ax_pdir/okf/claims/ws-solo.md" "$sed_out" && sed '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$sed_tmp" > "$sed_out" && mv "$sed_out" "$ax_pdir/okf/claims/ws-solo.md"
rm -f "$sed_tmp" "$sed_out"
ws_derived ws-solo
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (the checks below do not need the index)\n' "$rz_index_rc"
ws_t="$(px_tok ws-solo sources/a.md --principal alice)"
[ -n "$ws_t" ] || fail "19c: missing single-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ws-solo --source sources/a.md --confirm "$ws_t" --reason x --principal alice 2>&1)" || fail "19c: single-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
ws_bob_intact "19c single-source last-source purge"
not_contains "$out" 'bob-'
for v in $ws_variants; do
  [ ! -f "$ax_pdir/context-packs/ws-alice-$v-pack.md" ] || fail "19c: alice's own $v pack was not purged"
  [ ! -f "$ax_pdir/context-packs/ws-ualice-$v-pack.md" ] || fail "19c: alice's own unfenced $v pack was not purged"
done
# 19d. bob still sees his own prefixed derived files: bob's partial strip of
# his own claim purges his own prefixed revoked-only packs.
ax_setup
ax_claim ws-bob-own 'brain_topic_id: none'
ws_derived ws-bob-own
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (the checks below do not need the index)\n' "$rz_index_rc"
out="$(ax_retract ws-bob-own sources/a.md --principal bob)"
contains "$out" 'retraction_apply=ok mode=receipt'
for v in $ws_variants; do
  [ ! -f "$ax_pdir/context-packs/ws-bob-$v-pack.md" ] || fail "19d: bob's own $v pack was not purged by bob (hidden from its owner)"
  [ ! -f "$ax_pdir/context-packs/ws-ubob-$v-pack.md" ] || fail "19d: bob's own unfenced $v pack was not purged by bob (hidden from its owner)"
done
# 19e. alice previewing bob's record behind these prefixes returns 66 (missing in this scope).
ax_setup
for v in $ws_variants; do
  ax_claim "ws-rec-$v" 'brain_principal: bob'
  { ws_prefix "$v"; cat "$ax_pdir/okf/claims/ws-rec-$v.md"; } >"$ax_pdir/okf/claims/ws-rec-$v.tmp"
  mv "$ax_pdir/okf/claims/ws-rec-$v.tmp" "$ax_pdir/okf/claims/ws-rec-$v.md"
done
rz_index_rc=0
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || rz_index_rc=$?
[ "$rz_index_rc" -eq 0 ] || printf 'index build exited %s (the checks below do not need the index)\n' "$rz_index_rc"
for v in $ws_variants; do
  rc=0
  plan="$(python3 "$lin_py" retract-source-plan --project-dir "$ax_pdir" --principal alice --ref "okf/claims/ws-rec-$v.md" --source sources/a.md 2>&1)" || rc=$?
  [ "$rc" -eq 66 ] || fail "19e: retract-source-plan --principal alice on bob's $v-prefixed record returned $rc (want 66): $plan"
  not_contains "$plan" 'sources/'
  rc=0
  prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "ws-rec-$v" --source sources/a.md --preview --reason x --principal alice 2>&1)" || rc=$?
  [ "$rc" -eq 66 ] || fail "19e: alice preview of bob's $v-prefixed record returned $rc (want 66): $prev"
done


# 20. Review 20261222-0040 (Alexis HIGH) groups A-C and 20261222-0036 (Belle):
# the shell visibility check now asks lib/memory_lineage.py _principal_visible_file,
# so one parser decides. Bob's packs/projections written in YAML shapes the old
# awk readers misread (unfenced header with a blank, comment, '...', %YAML or
# NBSP-only line before brain_principal; quoted keys; flow mapping; block list;
# space before the colon; duplicate keys; CR-only line endings; '...'+NBSP;
# NBSP before '---'; merge key; tab-indented key) and Belle's whitespace/BOM and
# zero-width preambles must stay hidden from alice: not listed in her preview,
# not deleted by her partial strip, last-source purge or full retract, and their
# pack feedback not purged. Bob still sees and purges his own; ambiguous files
# (duplicate keys, CR-only, merge key, tab indent) are hidden from every named
# principal, bob included, and visible to the unnamed owner only.
ax20_prefix() { # variant -> preamble bytes
  case "$1" in
    spbom) printf ' \xef\xbb\xbf' ;;
    zwline) printf '\xe2\x80\x8b\n' ;;
    zwfence) printf '\xe2\x80\x8b' ;;
    *) : ;;
  esac
}
ax20_body() { # variant who kind(pack|proj) record-id
  local v="$1" who="$2" kind="$3" id="$4" t=ContextPack
  [ "$kind" = pack ] || t=EvidenceProjection
  case "$v" in
    a-blank) printf 'type: %s\n\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    a-comment) printf 'type: %s\n# c\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    a-dots) printf 'type: %s\n...\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    a-yaml) printf 'type: %s\n%%YAML 1.2\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    a-nbsp) printf '\xc2\xa0\ntype: %s\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    a-nbspbom) printf '\xc2\xa0\xef\xbb\xbf\ntype: %s\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    b-dqkey) printf -- '---\ntype: %s\n"brain_principal": %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    b-sqkey) printf -- '---\ntype: %s\n'\''brain_principal'\'': %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    b-flow) printf -- '---\n{type: %s, brain_principal: %s, brain_evidence_refs: sources/a.md}\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    b-block) printf -- '---\ntype: %s\nbrain_principal:\n  - %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    b-space) printf -- '---\ntype: %s\nbrain_principal : %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    c-dup) printf -- '---\ntype: %s\nbrain_principal: alice\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    c-cronly) printf -- '---\rtype: %s\rbrain_principal: %s\rbrain_evidence_refs: sources/a.md\r---\rExpansion: <code>okf/claims/%s.md</code>\r' "$t" "$who" "$id" ;;
    c-dotsnbsp) printf '...\xc2\xa0\n---\ntype: %s\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    c-nbspfence) printf '\xc2\xa0---\ntype: %s\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    c-merge) printf -- '---\nbase20: &b20\n  brain_principal: %s\n<<: *b20\ntype: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$who" "$t" "$id" ;;
    c-tab) printf -- '---\ntype: %s\n\tbrain_principal: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    spbom|zwline|zwfence) ax20_prefix "$v"; printf -- '---\ntype: %s\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
    plain) printf -- '---\ntype: %s\nbrain_principal: %s\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$t" "$who" "$id" ;;
  esac
}
ax20_variants="a-blank a-comment a-dots a-yaml a-nbsp a-nbspbom b-dqkey b-sqkey b-flow b-block b-space c-dup c-cronly c-dotsnbsp c-nbspfence c-merge c-tab spbom zwline zwfence"
ax20_ambiguous=" c-dup c-cronly c-merge c-tab "
ax20_files() { # id -> all bob file paths relative to project, one per line
  local v
  for v in $ax20_variants plain; do
    printf 'context-packs/ax20-bob-%s.md\nprojections/ax20-bob-%s.md\n' "$v" "$v"
  done
}
ax20_setup() { # id single(0|1)
  local v
  ax_setup
  ax_claim "$1" 'brain_topic_id: none'
  if [ "$2" = 1 ]; then
    sed_tmp="$(mktemp "$ax_pdir/okf/claims/$1.md".sed.XXXXXX)"
    sed_out="$(mktemp "$ax_pdir/okf/claims/$1.md".out.XXXXXX)"
    cp -p "$ax_pdir/okf/claims/$1.md" "$sed_tmp" && cp -p "$ax_pdir/okf/claims/$1.md" "$sed_out" && sed '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//;' "$sed_tmp" > "$sed_out" && mv "$sed_out" "$ax_pdir/okf/claims/$1.md"
    rm -f "$sed_tmp" "$sed_out"
  fi
  for v in $ax20_variants plain; do
    ax20_body "$v" bob pack "$1" >"$ax_pdir/context-packs/ax20-bob-$v.md"
    ax20_body "$v" bob proj "$1" >"$ax_pdir/projections/ax20-bob-$v.md"
    ax20_body "$v" alice pack "$1" >"$ax_pdir/context-packs/ax20-alice-$v.md"
  done
  printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/ax20-shared.md"
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null || printf '20: index build exited %s (the checks do not need the index)\n' "$?"
  mkdir -p "$ax_pdir/feedback"
  for v in b-dqkey a-blank c-dup plain; do
    MEMTHENA_EMBED=0 $cli --root "$ax_vault" feedback record proj_ax --pack "context-packs/ax20-bob-$v.md" --usefulness useful --notes "ax20 bob feedback phrase $v" >/dev/null || fail "20: feedback record for $v failed"
  done
}
ax20_feedback_intact() { # label
  local v
  for v in b-dqkey a-blank c-dup plain; do
    grep -rqF "ax20 bob feedback phrase $v" "$ax_pdir/feedback" || fail "$1: bob's pack feedback on his $v pack was purged"
  done
}
ax20_bob_intact() { # label
  local v
  for v in $ax20_variants plain; do
    [ -f "$ax_pdir/context-packs/ax20-bob-$v.md" ] || fail "$1: alice deleted bob's $v pack"
    [ -f "$ax_pdir/projections/ax20-bob-$v.md" ] || fail "$1: alice deleted bob's $v projection"
  done
  ax20_feedback_intact "$1"
}
ax20_preview_hidden() { # label preview-output
  local v
  for v in $ax20_variants plain; do
    not_contains "$2" "ax20-bob-$v.md"
  done
}
# 20a. unit: shell principal_visible (the CLI's own function) agrees with Python
# _principal_visible_file for every shape and caller.
ax20_unit="$(mktemp -d "$fixture/ax20u.XXXXXX")"
for v in $ax20_variants plain; do
  for who in bob alice; do
    ax20_body "$v" "$who" pack rec >"$ax20_unit/$v-$who.md"
  done
done
python3 - "$lin_py" "$cli" "$ax20_unit" $ax20_variants plain <<'PY' || exit 1
import subprocess, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
cli, d = sys.argv[2], Path(sys.argv[3])
variants = sys.argv[4:]
amb = {"c-dup", "c-cronly", "c-merge", "c-tab"}
src = subprocess.run(["awk", r'index($0, "PV_DIR=") == 1 { on = 1 } on { print } on && /^principal_visible\(\) \{/ { p = 1 } p && /^}/ { exit }', cli],
                     capture_output=True, text=True, check=True).stdout
if "principal_visible() {" not in src or "pv_oneshot() {" not in src:
    sys.exit("source-aware-revocation self-check: 20a could not extract shell principal_visible")
for v in variants:
    for who in ("bob", "alice"):
        f = d / f"{v}-{who}.md"
        for caller in ("alice", "bob", ""):
            py = ml._principal_visible_file(f, caller)
            r = subprocess.run(["bash", "-c", src + '\ncli="$1"; if principal_visible "$2" "$3"; then echo 1; else echo 0; fi', "_", cli, str(f), caller],
                               capture_output=True, text=True)
            sh = r.stdout.strip() == "1"
            label = f"{v}/{who} caller={caller or 'owner'}"
            if sh != py:
                sys.exit(f"source-aware-revocation self-check: 20a shell/python disagree {label}: shell={sh} python={py} {r.stderr.strip()}")
            want = True if caller == "" else (who == caller and v not in amb)
            if py != want:
                sys.exit(f"source-aware-revocation self-check: 20a visibility {label}: got {py}, want {want}")
PY
# 20b. single-source last-source retraction by alice (preview lists dependants,
# confirm runs the shell derived purge): bob's files are neither listed nor deleted.
ax20_setup ax20-solo 1
prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ax20-solo --source sources/a.md --preview --reason x --principal alice 2>&1)" || fail "20b: alice preview failed: $prev"
for v in $ax20_variants plain; do
  not_contains "$prev" "ax20-bob-$v.md"
done
contains "$prev" 'ax20-shared.md'
tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
[ -n "$tok" ] || fail "20b: missing preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ax20-solo --source sources/a.md --confirm "$tok" --reason x --principal alice 2>&1)" || fail "20b: alice confirm failed: $out"
contains "$out" 'retraction_apply=ok'
ax20_bob_intact "20b single-source last-source by alice"
[ ! -f "$ax_pdir/context-packs/ax20-shared.md" ] || fail "20b: shared revoked-only pack was not purged"
for v in $ax20_variants plain; do
  case "$ax20_ambiguous" in
    *" $v "*) [ -f "$ax_pdir/context-packs/ax20-alice-$v.md" ] || fail "20b: ambiguous $v pack (hidden from every named principal) was deleted by alice" ;;
    *) [ ! -f "$ax_pdir/context-packs/ax20-alice-$v.md" ] || fail "20b: alice's own $v pack was not purged" ;;
  esac
done
# 20c. partial strip by alice, then last-source retraction by alice.
ax20_setup ax20-two 0
prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ax20-two --source sources/a.md --preview --reason x --principal alice 2>&1)" || fail "20c: alice preview failed: $prev"
for v in $ax20_variants plain; do not_contains "$prev" "ax20-bob-$v.md"; done
out="$(ax_retract ax20-two sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
ax20_bob_intact "20c partial strip by alice"
tok="$(px_tok ax20-two sources/b.md --principal alice)"
[ -n "$tok" ] || fail "20c: missing last-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ax20-two --source sources/b.md --confirm "$tok" --reason x --principal alice 2>&1)" || fail "20c: last-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
ax20_bob_intact "20c last-source purge by alice"
not_contains "$out" 'ax20-bob-'
# 20d. full retract (no --source) by alice.
ax20_setup ax20-full 0
prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ax20-full --preview --reason x --principal alice 2>&1)" || fail "20d: alice full preview failed: $prev"
for v in $ax20_variants plain; do not_contains "$prev" "ax20-bob-$v.md"; done
tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
[ -n "$tok" ] || fail "20d: missing full preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax ax20-full --confirm "$tok" --reason x --principal alice 2>&1)" || fail "20d: alice full confirm failed: $out"
contains "$out" 'retraction_apply=ok'
ax20_bob_intact "20d full retract by alice"
# 20e. bob still sees his own files: bob's single-source last-source retraction
# purges his own unambiguous packs; ambiguous ones stay hidden even from bob.
ax20_setup ax20-bobown 1
out="$(ax_retract ax20-bobown sources/a.md --principal bob)"
contains "$out" 'retraction_apply=ok'
for v in $ax20_variants plain; do
  case "$ax20_ambiguous" in
    *" $v "*) [ -f "$ax_pdir/context-packs/ax20-bob-$v.md" ] || fail "20e: ambiguous $v pack was deleted by bob (should be owner-only)" ;;
    *) [ ! -f "$ax_pdir/context-packs/ax20-bob-$v.md" ] || fail "20e: bob's own $v pack was not purged by bob (hidden from its owner)" ;;
  esac
done
# 20f. the unnamed owner still purges every shape, ambiguous ones included.
ax20_setup ax20-owner 1
out="$(ax_retract ax20-owner sources/a.md)"
contains "$out" 'retraction_apply=ok'
for v in $ax20_variants plain; do
  [ ! -f "$ax_pdir/context-packs/ax20-bob-$v.md" ] || fail "20f: owner did not purge the $v pack"
  [ ! -f "$ax_pdir/projections/ax20-bob-$v.md" ] || fail "20f: owner did not purge the $v projection"
done

# 21. Belle LOW (review 20261222-0036 item 3): a failed derived purge on
# last-source retract --source exits 75 and must not leave
# okf/retractions/<id>.md.affected.<pid> behind, and a retry (a new process)
# removes leftovers from the failed attempt.
if [ "$(id -u)" -ne 0 ]; then
  ax_setup
  ax_claim aff-last 'brain_topic_id: none'
  printf 'type: EvidenceProjection\nbrain_source_ref: "okf/claims/aff-last.md"\nbacked by sources/b.md\n' >"$ax_pdir/projections/aff-b-proj.md"
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
  out="$(ax_retract aff-last sources/a.md)"
  contains "$out" 'retraction_apply=ok mode=receipt'
  aff_t="$(px_tok aff-last sources/b.md)"
  [ -n "$aff_t" ] || fail "21: missing last-source preview token"
  chmod 555 "$ax_pdir/projections"
  rc=0
  out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax aff-last --source sources/b.md --confirm "$aff_t" --reason x 2>&1)" || rc=$?
  chmod 755 "$ax_pdir/projections"
  [ "$rc" -eq 75 ] || fail "21: failed last-source derived purge did not exit 75 (rc=$rc): $out"
  aff_left="$(find "$ax_pdir/okf/retractions" -name 'aff-last.md.affected*' | wc -l | tr -d ' ')"
  [ "$aff_left" -eq 0 ] || fail "21: failed derived purge left $aff_left affected temp file(s)"
  # Leftover from an older failed attempt (other pid) is removed by the retry.
  : >"$ax_pdir/okf/retractions/aff-last.md.affected.999999"
  rc=0
  out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax aff-last --source sources/b.md --confirm "$aff_t" --reason x 2>&1)" || rc=$?
  [ "$rc" -eq 0 ] || fail "21: retry of the same last-source confirm failed (rc=$rc): $out"
  aff_left="$(find "$ax_pdir/okf/retractions" -name 'aff-last.md.affected*' | wc -l | tr -d ' ')"
  [ "$aff_left" -eq 0 ] || fail "21: retry left $aff_left affected temp file(s)"
  [ ! -f "$ax_pdir/projections/aff-b-proj.md" ] || fail "21: projection survived retried last-source confirm"
else
  printf 'source-aware-revocation self-check: skipping affected-temp test as root\n'
fi

# 22. Helper/temp lifecycle: after a CLI run (normal exit, and killed by
# TERM or INT) no principal_visible helper process and no
# /tmp/memthena-pv.* or /tmp/memthena-pvc.* directory from that run is left.
pv_leftovers() { # label
  local dirs procs
  dirs=0
  for life_dir in "${TMPDIR:-/tmp}"/memthena-pv.* "${TMPDIR:-/tmp}"/memthena-pvc.*; do
    if [ -e "$life_dir" ] || [ -L "$life_dir" ]; then dirs=$((dirs + 1)); fi
  done
  # Only helpers whose fifo dir is inside this test's own TMPDIR, so helpers
  # started by other tests running in parallel are not counted.
  procs="$(ps -eo args= | awk -v d="${TMPDIR:-/tmp}/memthena-pv." 'index($0, "principal-visible-server") && index($0, "--fifo-dir " d) { n++ } END { print n + 0 }')"
  [ "$dirs" -eq 0 ] || fail "22: $1 left $dirs principal_visible temp dir(s)"
  [ "$procs" -eq 0 ] || fail "22: $1 left $procs principal_visible helper process(es)"
}
ax_setup
ax_claim life 'brain_principal: alice'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" search proj_ax life --principal alice >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" maintenance status proj_ax --principal bob >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" pack build proj_ax --task life --principal bob >/dev/null
sleep 1
pv_leftovers 'normal CLI runs'
if [ "$(id -u)" -ne 0 ]; then
  for sig in TERM INT; do
    # Start a long-running CLI (MCP server reads stdin) so the signal lands
    # while it runs; close stdin after the signal so it cannot hang.
    fifo22="$(mktemp -u "$fixture/life.XXXXXX")"; mkfifo "$fifo22"
    MEMTHENA_EMBED=0 $cli --root "$ax_vault" mcp serve --brain "$ax_vault" <"$fifo22" >/dev/null &
    life_pid=$!
    exec 7>"$fifo22"
    sleep 1
    kill -"$sig" "$life_pid"
    exec 7>&-
    rc=0; wait "$life_pid" || rc=$?
    rm -f "$fifo22"
    sleep 1
    pv_leftovers "CLI killed by $sig (rc=$rc)"
  done
fi

# 22b. Helper cannot import PyYAML (a yaml module that raises ImportError
# comes first on PYTHONPATH, so this holds even where PyYAML is installed
# system-wide, as on CI; HOME is a fixture and no runtime is installed): no temp dir is left, nothing is printed
# about it, and visibility fails closed (bob's scoped claim hidden from alice,
# shown to bob... only the owner sees it when Python cannot answer).
if [ "$(id -u)" -ne 0 ]; then
  life_home="$(mktemp -d "$fixture/lifehome.XXXXXX")"
  mkdir -p "$fixture/no-yaml"
  printf '%s\n' 'raise ImportError("PyYAML hidden by the self-check")' >"$fixture/no-yaml/yaml.py"
  ax_setup
  ax_claim lifebob 'brain_principal: bob'
  for who in alice bob; do
    rc=0
    out="$(PYTHONPATH="$fixture/no-yaml${PYTHONPATH:+:$PYTHONPATH}" HOME="$life_home" XDG_DATA_HOME="$life_home/.local/share" MEMTHENA_EMBED=0 $cli --root "$ax_vault" search proj_ax lifebob --principal "$who" 2>"$fixture/life-$who.err")" || rc=$?
    [ "$rc" -eq 0 ] || fail "22b: search as $who exited $rc"
    not_contains "$out" 'okf/claims/lifebob.md'
  done
  if grep -Fq 'PyYAML' "$fixture/life-alice.err" "$fixture/life-bob.err"; then fail "22b: helper import failure leaked to stderr"; fi
  # Search drops the record earlier, in okf_record_valid, when PyYAML cannot be
  # imported, so the search assertions above do not reach principal_visible.
  # Ask the CLI's own principal_visible directly: Python cannot answer, and the
  # owner fallback hides the file from every named principal and in strict mode,
  # and shows it only to the unnamed owner.
  life_file="$ax_pdir/okf/claims/lifebob.md"
  [ -f "$life_file" ] || fail "22b: lifebob claim missing"
  pv_src="$(awk 'index($0, "PV_DIR=") == 1 { on = 1 } on { print } on && /^principal_visible\(\) \{/ { p = 1 } p && /^}/ { exit }' "$cli")"
  case "$pv_src" in *'principal_visible() {'*) ;; *) fail "22b: could not extract shell principal_visible" ;; esac
  case "$pv_src" in *'pv_owner_fallback() {'*) ;; *) fail "22b: could not extract shell principal_visible" ;; esac
  pv_answer() { # principal strict(0|1) stub(0|1)
    local ans
    if [ "$3" = 1 ]; then
      ans="$(PYTHONPATH="$fixture/no-yaml${PYTHONPATH:+:$PYTHONPATH}" MEMTHENA_STRICT_PRINCIPAL="$2" bash -c 'eval "$1"; cli="$2"; SCRIPT_DIR="$(dirname "$2")"; if principal_visible "$3" "$4"; then echo visible; else echo hidden; fi' _ "$pv_src" "$cli" "$life_file" "$1")"
    else
      ans="$(MEMTHENA_STRICT_PRINCIPAL="$2" bash -c 'eval "$1"; cli="$2"; SCRIPT_DIR="$(dirname "$2")"; if principal_visible "$3" "$4"; then echo visible; else echo hidden; fi' _ "$pv_src" "$cli" "$life_file" "$1")"
    fi
    printf '%s' "$ans"
  }
  [ "$(pv_answer bob 0 0)" = visible ] || fail "22b: without the stub, bob should see his own claim"
  [ "$(pv_answer alice 0 1)" = hidden ] || fail "22b: fallback showed bob's claim to alice"
  [ "$(pv_answer bob 0 1)" = hidden ] || fail "22b: fallback showed bob's claim to bob"
  [ "$(pv_answer '' 0 1)" = visible ] || fail "22b: fallback hid the claim from the unnamed owner"
  [ "$(pv_answer '' 1 1)" = hidden ] || fail "22b: fallback showed the claim to the unnamed strict caller"
  sleep 1
  pv_leftovers 'helper import failure'
fi

printf 'source-aware-revocation-principal self-check passed\n'
