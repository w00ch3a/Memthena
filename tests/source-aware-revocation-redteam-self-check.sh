#!/usr/bin/env bash
# Review 20261223-0003 (Alexis red team, PR #21 at 800b501): six confirmed
# bypasses of the principal check.  Bob's packs must stay hidden from alice
# (not listed in her preview, not deleted by her retraction) and bob's pack
# feedback must not be purged:
#  23. unfenced header shapes the old line reader dropped: hyphenated key,
#      block-list brain_principal, quoted key, multi-line earlier key.
#  24. fenced files behind Unicode Cf characters outside the old allowlist
#      (U+200E, U+180E, U+00AD, U+2061), and a '---' fence after a non-key line.
#  25. predictable helper directory pre-created or symlinked with a fake "1"
#      responder; symlinked or open per-user rendezvous root.
#  26. read timeout releasing the lock before the helper is dropped.
#  27. Python unavailable (OKF_PYTHON=/nonexistent) with strict mode or
#      MEMTHENA_OWNER_PRINCIPAL.
#  28. tab/newline/CR in MEMTHENA_AGENT_IDENTITY or MEMTHENA_OWNER_PRINCIPAL.
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/source-aware-revocation-common.sh"

# The CLI's own principal_visible and its helpers (PV_DIR= ... through the end
# of principal_visible), for unit-level checks.
pv_src="$(awk 'index($0, "PV_DIR=") == 1 { on = 1 } on { print } on && /^principal_visible\(\) \{/ { p = 1 } p && /^}/ { exit }' "$cli")"
grep -q '^principal_visible() {' <<<"$pv_src" || fail "could not extract shell principal_visible"
grep -q '^pv_drop() {' <<<"$pv_src" || fail "could not extract shell pv_drop"
best_effort() { "$@" 2>/dev/null || true; }
SCRIPT_DIR="$repo_root/bin"
VERSION="${VERSION:-none}"
eval "$pv_src"

rt_setup() { # record-id : single-source claim plus alice's own pack and bob's plain fenced control pack
  ax_setup
  ax_claim "$1" 'brain_topic_id: none'
  sed -i '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$ax_pdir/okf/claims/$1.md"
  printf -- '---\ntype: ContextPack\nbrain_principal: alice\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/alice-own.md"
  printf -- '---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/bob-control.md"
}

rt_unit() { # label file caller expected(0|1) [env assignments...]
  local label="$1" file="$2" caller="$3" want="$4"; shift 4
  local got=0
  if (if [ "$#" -gt 0 ]; then export "$@"; fi; principal_visible "$file" "$caller"); then got=1; fi
  [ "$got" = "$want" ] || fail "$label: principal_visible caller=${caller:-owner} got $got, want $want"
}

# ---------------------------------------------------------------- 23
python3 - "$lin_py" "$fixture" <<'PY' || exit 1
import sys, tempfile, os
from pathlib import Path
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
d = Path(tempfile.mkdtemp(dir=sys.argv[2]))
shapes = {
    "hyphen": "type: ContextPack\nbrain_evidence_refs: sources/a.md\nx-note: 1\nbrain_principal: {who}\n",
    "block": "type: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal:\n  - {who}\n",
    "quoted": 'type: ContextPack\nbrain_evidence_refs: sources/a.md\n"brain_principal": {who}\n',
    "multi": "type: ContextPack\ntags:\n  - foo\nbrain_evidence_refs: sources/a.md\nbrain_principal: {who}\n",
    "blockblank": "type: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal:\n\n  - {who}\n",
}
for name, tpl in shapes.items():
    for who in ("bob", "alice"):
        f = d / f"{name}-{who}.md"
        f.write_text(tpl.format(who=who), encoding="utf-8")
        a, b = ml._principal_visible_file(f, "alice"), ml._principal_visible_file(f, "bob")
        if name == "blockblank":
            # "brain_principal:" then a blank line then "  - bob": YAML reads the
            # block list, so it is bob's (hidden from alice).
            if (a, b) != (who == "alice", who == "bob"):
                sys.exit(f"source-aware-revocation self-check: 23 {name}/{who}: alice={a} bob={b}, want bob only if bob's")
            continue
        want = (who == "alice", who == "bob")
        if (a, b) != want:
            sys.exit(f"source-aware-revocation self-check: 23 {name}/{who}: alice={a} bob={b}, want {want}")
        os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "1"
        n = ml._principal_visible_file(f, "")
        os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "0"
        if n:
            sys.exit(f"source-aware-revocation self-check: 23 {name}/{who}: strict unnamed caller sees it")
        meta = ml._derived_meta(f.read_text(encoding="utf-8"))
        if meta.get("brain_evidence_refs") != "sources/a.md":
            sys.exit(f"source-aware-revocation self-check: 23 _derived_meta lost refs of {name}/{who}: {meta}")
PY
rt23_variants="hyphen block quoted multi"
rt23_files() { # id
  printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx-note: 1\nbrain_principal: bob\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/rt23-bob-hyphen.md"
  printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal:\n  - bob\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/rt23-bob-block.md"
  printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\n"brain_principal": bob\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/rt23-bob-quoted.md"
  printf 'type: ContextPack\ntags:\n  - foo\nbrain_evidence_refs: sources/a.md\nbrain_principal: bob\nExpansion: <code>okf/claims/%s.md</code>\n' "$1" >"$ax_pdir/context-packs/rt23-bob-multi.md"
  printf 'type: EvidenceProjection\nbrain_source_ref: "okf/claims/%s.md"\nbrain_principal:\n  - bob\nbacked by sources/a.md\n' "$1" >"$ax_pdir/projections/rt23-bob-block-proj.md"
  mkdir -p "$ax_pdir/feedback"
  local v
  for v in $rt23_variants; do
    MEMTHENA_EMBED=0 $cli --root "$ax_vault" feedback record proj_ax --pack "context-packs/rt23-bob-$v.md" --usefulness useful --notes "rt23 bob feedback phrase $v" >/dev/null 2>&1 || true
  done
}
rt23_intact() { # label
  local v
  for v in $rt23_variants; do
    [ -f "$ax_pdir/context-packs/rt23-bob-$v.md" ] || fail "$1: alice deleted bob's unfenced $v pack"
  done
  [ -f "$ax_pdir/projections/rt23-bob-block-proj.md" ] || fail "$1: alice deleted bob's unfenced block-list projection"
  [ -f "$ax_pdir/context-packs/bob-control.md" ] || fail "$1: alice deleted bob's control pack"
}
rt_setup rt23
rt23_files rt23
prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt23 --source sources/a.md --preview --reason x --principal alice 2>&1)" || fail "23: alice preview failed: $prev"
for v in $rt23_variants; do not_contains "$prev" "rt23-bob-$v.md"; done
not_contains "$prev" 'rt23-bob-block-proj.md'
contains "$prev" 'alice-own.md'
tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
[ -n "$tok" ] || fail "23: missing preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt23 --source sources/a.md --confirm "$tok" --reason x --principal alice 2>&1)" || fail "23: alice confirm failed: $out"
contains "$out" 'retraction_apply=ok'
rt23_intact "23 last-source purge by alice"
[ ! -f "$ax_pdir/context-packs/alice-own.md" ] || fail "23: alice's own pack was not purged"
for v in $rt23_variants; do
  grep -rqF "rt23 bob feedback phrase $v" "$ax_pdir/feedback" || fail "23: bob's pack feedback on his $v pack was purged"
done

# ---------------------------------------------------------------- 24
rt24_prefix() { # variant
  case "$1" in
    lrm) printf '\xe2\x80\x8e' ;;
    mvs) printf '\xe1\xa0\x8e' ;;
    shy) printf '\xc2\xad' ;;
    fa) printf '\xe2\x81\xa1' ;;
    lrmline) printf '\xe2\x80\x8e\n' ;;
    shybom) printf '\xc2\xad\xef\xbb\xbf ' ;;
  esac
}
rt24_variants="lrm mvs shy fa lrmline shybom"
python3 - "$lin_py" "$fixture" "$rt24_variants" <<'PY' || exit 1
import sys, tempfile
from pathlib import Path
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import memory_lineage as ml
d = Path(tempfile.mkdtemp(dir=sys.argv[2]))
pre = {"lrm": "\u200e", "mvs": "\u180e", "shy": "\u00ad", "fa": "\u2061", "lrmline": "\u200e\n", "shybom": "\u00ad\ufeff "}
for name in sys.argv[3].split():
    for who in ("bob", "alice"):
        f = d / f"cf-{name}-{who}.md"
        f.write_text(pre[name] + f"---\ntype: ContextPack\nbrain_principal: {who}\n---\nbody\n", encoding="utf-8")
        got = (ml._principal_visible_file(f, "alice"), ml._principal_visible_file(f, "bob"))
        want = (who == "alice", who == "bob")
        if got != want:
            sys.exit(f"source-aware-revocation self-check: 24 Cf {name}/{who}: alice={got[0]} bob={got[1]}, want {want}")
# A '---' fence after a leading line that is not a header key: fail closed for named callers.
f = d / "later-fence.md"
f.write_text("stray text\n---\ntype: ContextPack\nbrain_principal: bob\n---\nbody\n", encoding="utf-8")
if ml._principal_visible_file(f, "alice") or ml._principal_visible_file(f, "bob"):
    sys.exit("source-aware-revocation self-check: 24 fence after non-key leading line was not fail-closed")
# Legitimate unfenced files stay visible to their owners and to alice when unscoped.
f = d / "legit-unfenced.md"
f.write_text("type: ContextPack\nbrain_evidence_refs: sources/a.md\n\n---\n\nbody\n", encoding="utf-8")
if not (ml._principal_visible_file(f, "alice") and ml._principal_visible_file(f, "bob")):
    sys.exit("source-aware-revocation self-check: 24 legitimate unfenced file with a later --- hidden")
f = d / "legit-unfenced-bob.md"
f.write_text("%YAML 1.2\ntype: ContextPack\n\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n", encoding="utf-8")
if ml._principal_visible_file(f, "alice") or not ml._principal_visible_file(f, "bob"):
    sys.exit("source-aware-revocation self-check: 24 legitimate unfenced bob file misread")
PY
rt_setup rt24
for v in $rt24_variants; do
  { rt24_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/rt24.md</code>\n'; } >"$ax_pdir/context-packs/rt24-bob-$v.md"
done
printf 'stray text\n---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/rt24.md</code>\n' >"$ax_pdir/context-packs/rt24-bob-later.md"
prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt24 --source sources/a.md --preview --reason x --principal alice 2>&1)" || fail "24: alice preview failed: $prev"
for v in $rt24_variants later; do not_contains "$prev" "rt24-bob-$v.md"; done
tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
[ -n "$tok" ] || fail "24: missing preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt24 --source sources/a.md --confirm "$tok" --reason x --principal alice 2>&1)" || fail "24: alice confirm failed: $out"
for v in $rt24_variants later; do
  [ -f "$ax_pdir/context-packs/rt24-bob-$v.md" ] || fail "24: alice deleted bob's $v pack"
done

# ---------------------------------------------------------------- 25
# Fake responder: answers every request with "1" (visible).
rt25_fake() { # dir
  local d="$1"
  mkfifo "$d/in" "$d/out"
  ( while :; do
      IFS= read -r req <"$d/in" || exit 0
      printf '1\n' >"$d/out" || exit 0
    done ) >/dev/null 2>&1 &
  printf '%s\n' "$!" >"$d/pid"
  printf '%s\n' "$!"
}
rt_setup rt25
bobf="$ax_pdir/context-packs/bob-control.md"
rt25_tmp="$(mktemp -d "$fixture/rt25.XXXXXX")"
# 25a. old predictable path pre-created with a fake responder.
# Run in a child shell whose $$ names the old path; pre-create before it asks.
rt25_child="$fixture/rt25-child.sh"
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>/dev/null || true; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/memthena-pv.\$\$"
fake=\$(rt25_fake "\$TMPDIR/memthena-pv.\$\$")
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>/dev/null || true
CHILD
declare -f rt25_fake >"$fixture/rt25-funcs.sh"
printf '%s\n' "$pv_src" >>"$fixture/rt25-funcs.sh"
out="$(TMPDIR="$rt25_tmp" bash "$rt25_child" 2>/dev/null | tail -n 1)"
[ "$out" = hidden ] || fail "25a: pre-created predictable helper dir with fake responder made bob's pack $out to alice"
# 25b. old predictable path as a symlink to an attacker dir.
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>/dev/null || true; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/attacker"
fake=\$(rt25_fake "\$TMPDIR/attacker")
ln -s "\$TMPDIR/attacker" "\$TMPDIR/memthena-pv.\$\$"
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>/dev/null || true
CHILD
out="$(TMPDIR="$rt25_tmp" bash "$rt25_child" 2>/dev/null | tail -n 1)"
[ "$out" = hidden ] || fail "25b: symlinked predictable helper dir with fake responder made bob's pack $out to alice"
[ -d "$rt25_tmp/attacker" ] || fail "25b: attacker dir was removed"
# 25c. rendezvous root is a symlink to an attacker dir: refused, answer from Python, bob hidden.
rt25_tmp2="$(mktemp -d "$fixture/rt25b.XXXXXX")"
mkdir -m 700 "$rt25_tmp2/attacker-root"
ln -s "$rt25_tmp2/attacker-root" "$rt25_tmp2/memthena-pv-u$(id -u)"
out="$(TMPDIR="$rt25_tmp2" bash -c '. "$1"; best_effort() { "$@" 2>/dev/null || true; }; SCRIPT_DIR="$2"; if principal_visible "$3" alice; then echo visible; else echo hidden; fi; if principal_visible "$3" bob; then echo bob-visible; else echo bob-hidden; fi' _ "$fixture/rt25-funcs.sh" "$repo_root/bin" "$bobf" 2>/dev/null)"
grep -Fxq hidden <<<"$out" || fail "25c: symlinked rendezvous root: bob's pack visible to alice: $out"
grep -Fxq bob-visible <<<"$out" || fail "25c: symlinked rendezvous root: bob cannot see his own pack (Python fallback expected): $out"
[ -z "$(ls -A "$rt25_tmp2/attacker-root")" ] || fail "25c: symlinked rendezvous root was used"
# 25d. rendezvous root group/other writable: refused.
rt25_tmp3="$(mktemp -d "$fixture/rt25c.XXXXXX")"
mkdir -m 777 "$rt25_tmp3/memthena-pv-u$(id -u)"; chmod 777 "$rt25_tmp3/memthena-pv-u$(id -u)"
out="$(TMPDIR="$rt25_tmp3" bash -c '. "$1"; best_effort() { "$@" 2>/dev/null || true; }; SCRIPT_DIR="$2"; if principal_visible "$3" alice; then echo visible; else echo hidden; fi' _ "$fixture/rt25-funcs.sh" "$repo_root/bin" "$bobf" 2>/dev/null)"
[ "$out" = hidden ] || fail "25d: open rendezvous root: bob's pack $out to alice"
[ -z "$(ls -A "$rt25_tmp3/memthena-pv-u$(id -u)")" ] || fail "25d: open rendezvous root was used"
# 25e. rendezvous pointing at a symlinked helper dir with a fake responder.
rt25_tmp4="$(mktemp -d "$fixture/rt25d.XXXXXX")"
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>/dev/null || true; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/memthena-pv-u\$(id -u)" "\$TMPDIR/attacker2"
fake=\$(rt25_fake "\$TMPDIR/attacker2")
ln -s "\$TMPDIR/attacker2" "\$TMPDIR/memthena-pv.evil"
printf '%s\n' "\$TMPDIR/memthena-pv.evil" >"\$TMPDIR/memthena-pv-u\$(id -u)/\$\$"
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>/dev/null || true
[ -p "\$TMPDIR/attacker2/in" ] && echo attacker-kept
CHILD
out="$(TMPDIR="$rt25_tmp4" bash "$rt25_child" 2>/dev/null)"
not_contains "$out" 'visible'
contains "$out" 'hidden'
contains "$out" 'attacker-kept'
# 25f. helper directory itself group/world readable is refused.
rt25_tmp5="$(mktemp -d "$fixture/rt25e.XXXXXX")"
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>/dev/null || true; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/memthena-pv-u\$(id -u)"
mkdir -m 755 "\$TMPDIR/memthena-pv.open"; chmod 755 "\$TMPDIR/memthena-pv.open"
fake=\$(rt25_fake "\$TMPDIR/memthena-pv.open")
printf '%s\n' "\$TMPDIR/memthena-pv.open" >"\$TMPDIR/memthena-pv-u\$(id -u)/\$\$"
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>/dev/null || true
CHILD
out="$(TMPDIR="$rt25_tmp5" bash "$rt25_child" 2>/dev/null)"
not_contains "$out" visible
# 25g. end to end: pre-created old path does not let alice retract bob's pack.
rt25_e2e="$fixture/rt25-e2e.sh"
cat >"$rt25_e2e" <<CHILD
mkdir -m 700 "\$TMPDIR/memthena-pv.\$\$"
fake=\$(rt25_fake "\$TMPDIR/memthena-pv.\$\$")
MEMTHENA_EMBED=0 "$cli" --root "$ax_vault" retract proj_ax rt25 --source sources/a.md --preview --reason x --principal alice 2>&1
kill "\$fake" 2>/dev/null || true
CHILD
declare -f rt25_fake >>"$rt25_e2e.tmp" 2>/dev/null || true
{ declare -f rt25_fake; cat "$rt25_e2e"; } >"$rt25_e2e.x" && mv "$rt25_e2e.x" "$rt25_e2e"
rt25_tmp6="$(mktemp -d "$fixture/rt25f.XXXXXX")"
out="$(TMPDIR="$rt25_tmp6" bash "$rt25_e2e" 2>&1)"
not_contains "$out" 'bob-control.md'
contains "$out" 'alice-own.md'
# 25h. cleanup: a normal CLI run leaves no helper dir or rendezvous file.
rt25_tmp7="$(mktemp -d "$fixture/rt25g.XXXXXX")"
TMPDIR="$rt25_tmp7" MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt25 --source sources/a.md --preview --reason x --principal alice >/dev/null 2>&1 || true
sleep 1
left="$(find "$rt25_tmp7" -mindepth 1 -name 'memthena-pv.*' | wc -l | tr -d ' ')"
[ "$left" -eq 0 ] || fail "25h: CLI run left $left helper dir(s)/rendezvous file(s)"
# 25i. subshell/command substitution reuse: helper started inside $( ) is reused.
rt25_tmp8="$(mktemp -d "$fixture/rt25h.XXXXXX")"
out="$(TMPDIR="$rt25_tmp8" bash -c '. "$1"; best_effort() { "$@" 2>/dev/null || true; }; SCRIPT_DIR="$2"; x="$(principal_visible "$3" bob && echo yes)"; d1="$(pv_dir_path)"; principal_visible "$3" alice || true; d2="$(pv_dir_path)"; printf "%s %s %s\n" "$x" "$d1" "$([ "$d1" = "$d2" ] && echo same || echo different)"; pv_drop' _ "$fixture/rt25-funcs.sh" "$repo_root/bin" "$bobf" 2>/dev/null)"
contains "$out" 'yes'
contains "$out" 'same'

# ---------------------------------------------------------------- 26
# Timeout desync: stall the helper, let caller A time out, then caller B
# (a concurrent subshell) asks about bob's pack as alice.  B must not read
# A's delayed "1" (A asked about alice's own pack).
rt26_tmp="$(mktemp -d "$fixture/rt26.XXXXXX")"
rt26_script="$fixture/rt26.sh"
cat >"$rt26_script" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>/dev/null || true; }
SCRIPT_DIR="$repo_root/bin"
principal_visible "$ax_pdir/context-packs/alice-own.md" alice || true
hp="\$PV_PID"
# Stall the helper so the next read times out.
kill -STOP "\$hp"
( sleep 3; kill -CONT "\$hp" 2>/dev/null || true ) &
PV_READ_TIMEOUT=1 principal_visible "$ax_pdir/context-packs/alice-own.md" alice || true
if principal_visible "$bobf" alice; then echo B-visible; else echo B-hidden; fi
if principal_visible "$ax_pdir/context-packs/alice-own.md" alice; then echo own-visible; else echo own-hidden; fi
pv_drop
CHILD
out="$(TMPDIR="$rt26_tmp" bash "$rt26_script" 2>&1)"
contains "$out" 'B-hidden'
contains "$out" 'own-visible'
# 26b. nonce: the server echoes the request nonce first.
python3 - "$lin_py" "$bobf" <<'PY' || exit 1
import subprocess, sys
r = subprocess.run([sys.executable, sys.argv[1], "principal-visible-server", "--owner-pid", "0"],
                   input=f"n1\talice\t0\t-\t-\t{sys.argv[2]}\nalice\t0\t-\t-\t{sys.argv[2]}\n",
                   capture_output=True, text=True, timeout=30)
lines = r.stdout.splitlines()
if lines[:2] != ["n1\t0", "0"]:
    sys.exit(f"source-aware-revocation self-check: 26b server nonce/one-shot protocol: {lines!r}")
PY

# ---------------------------------------------------------------- 27
rt_setup rt27
bobf="$ax_pdir/context-packs/bob-control.md"
rt_unit "27 strict unnamed" "$bobf" "" 0 OKF_PYTHON=/nonexistent MEMTHENA_STRICT_PRINCIPAL=1
rt_unit "27 owner principal alice" "$bobf" alice 0 OKF_PYTHON=/nonexistent MEMTHENA_OWNER_PRINCIPAL=alice
rt_unit "27 named bob, python missing" "$bobf" bob 0 OKF_PYTHON=/nonexistent
rt_unit "27 unnamed owner, python missing" "$bobf" "" 1 OKF_PYTHON=/nonexistent MEMTHENA_STRICT_PRINCIPAL=0
for mode in strict owner; do
  if [ "$mode" = strict ]; then
    prev="$(MEMTHENA_STRICT_PRINCIPAL=1 OKF_PYTHON=/nonexistent MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt27 --source sources/a.md --preview --reason x 2>&1)" || true
  else
    prev="$(MEMTHENA_OWNER_PRINCIPAL=alice OKF_PYTHON=/nonexistent MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt27 --source sources/a.md --preview --reason x --principal alice 2>&1)" || true
  fi
  not_contains "$prev" 'bob-control.md'
done

# ---------------------------------------------------------------- 28
rt_setup rt28
bobf="$ax_pdir/context-packs/bob-control.md"
inj_tab=$'x\t'"$ax_pdir/context-packs/alice-own.md"$'\nalice\t0\t-\tx\t'"$ax_pdir/context-packs/alice-own.md"
inj_nl=$'x\n'"alice"
rt_unit "28 agent tab/newline" "$bobf" alice 0 MEMTHENA_AGENT_IDENTITY="$inj_tab"
rt_unit "28 agent newline" "$bobf" alice 0 MEMTHENA_AGENT_IDENTITY="$inj_nl"
rt_unit "28 agent CR" "$bobf" alice 0 MEMTHENA_AGENT_IDENTITY=$'x\ry'
rt_unit "28 owner tab" "$bobf" alice 0 MEMTHENA_OWNER_PRINCIPAL=$'x\ty'
rt_unit "28 owner newline" "$bobf" alice 0 MEMTHENA_OWNER_PRINCIPAL=$'x\ny'
rt_unit "28 CR in principal" "$bobf" $'alice\r' 0
prev="$(MEMTHENA_AGENT_IDENTITY="$inj_tab" MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt28 --source sources/a.md --preview --reason x --principal alice 2>&1)" || true
not_contains "$prev" 'bob-control.md'
tok="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt28 --source sources/a.md --preview --reason x --principal alice 2>&1 | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
if [ -n "$tok" ]; then
  MEMTHENA_AGENT_IDENTITY="$inj_tab" MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt28 --source sources/a.md --confirm "$tok" --reason x --principal alice >/dev/null 2>&1 || true
fi
[ -f "$bobf" ] || fail "28: alice deleted bob's control pack with injected MEMTHENA_AGENT_IDENTITY"

# ---------------------------------------------------------------- 29
# Belle 20261223-0004 #2: bridge recall reads source principals through
# bridge_sources_meta. Bob's sources behind Cf characters outside the old
# allowlist, or with a quoted / block-list brain_principal, must not reach
# alice's recall, while bob still gets his own.
rt29_vault="$(mktemp -d "$fixture/rt29.XXXXXX")"
rt29_ws="$(mktemp -d "$fixture/rt29w.XXXXXX")"
rt29_rec="$fixture/rt29-rec"; mkdir -p "$rt29_rec"
git -C "$rt29_ws" init -q
MEMTHENA_EMBED=0 $cli --root "$rt29_vault" project ensure "$rt29_ws" --id proj_rt29 >/dev/null
cat >"$fixture/rt29-embedder.sh" <<'EMBEDDER'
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
chmod 755 "$fixture/rt29-embedder.sh"
rt29_capture() { # name pre principal-lines word
  { printf '%b' "$2"; printf -- '---\ntype: HermesTurn\ntitle: "Note %s"\nbrain_request_id: req_%s\n' "$1" "$1"
    printf '%b' "$3"; printf 'brain_observed_at: "2026-12-01T00:00:00Z"\n---\n## User content\n\nPrivate zanzibar ledger %s says QUOKKA-%s.\n\n## Assistant content\n\nNoted.\n' "$4" "$1"; } >"$rt29_rec/$1.md"
  MEMTHENA_CACHE_DIR="$fixture/rt29-cache" MEMTHENA_WORK_AUTORUN=0 MEMTHENA_EMBEDDER="$fixture/rt29-embedder.sh" MEMTHENA_EMBEDDER_VERSION=fixture \
    $cli --root "$rt29_vault" bridge capture --source-root "$rt29_ws" --project-id proj_rt29 --record "$rt29_rec/$1.md" >/dev/null 2>&1 || fail "29: bridge capture of $1 failed"
}
rt29_capture plain '' 'brain_principal: bob\n' PLAINWORD
rt29_capture lrm '\u200e\n' 'brain_principal: bob\n' LRMWORD
rt29_capture lrmfence '\u200e' 'brain_principal: bob\n' LRMFENCEWORD
rt29_capture rlm '\u200f\n' 'brain_principal: bob\n' RLMWORD
rt29_capture shy '\u00ad\n' 'brain_principal: bob\n' SHYWORD
rt29_capture alm '\u061c\n' 'brain_principal: bob\n' ALMWORD
rt29_capture cgj '\u034f\n' 'brain_principal: bob\n' CGJWORD
rt29_capture quoted '' '"brain_principal": bob\n' QUOTEDWORD
rt29_capture blocklist '' 'brain_principal:\n  - bob\n' BLOCKWORD
rt29_capture alice '' 'brain_principal: alice\n' ALICEWORD
rt29_expect() { # word caller expect label
  local out
  out="$(MEMTHENA_CACHE_DIR="$fixture/rt29-cache" MEMTHENA_EMBEDDER="$fixture/rt29-embedder.sh" MEMTHENA_QUERY_EMBEDDER="$fixture/rt29-embedder.sh" MEMTHENA_EMBEDDER_VERSION=fixture \
    $cli --root "$rt29_vault" bridge recall --source-root "$rt29_ws" --project-id proj_rt29 --query-file "$fixture/rt29-$1.txt" --principal "$2" --strategy lexical --require-evidence 2>/dev/null)" || fail "29: recall $1 as $2 failed"
  python3 - "$1" "$3" "$4" "$out" <<'PY' || exit 1
import json, sys
word, expect, label, out = sys.argv[1:]
try:
    d = json.loads(out)
except ValueError:
    d = {}
seen = word in json.dumps(d) or word in out
if expect == "hidden" and seen:
    sys.exit(f"source-aware-revocation-redteam self-check: 29 {label}: bob's {word} reached alice through bridge recall")
if expect == "visible" and not seen:
    sys.exit(f"source-aware-revocation-redteam self-check: 29 {label}: owner did not get {word}")
PY
}
for w in PLAINWORD LRMWORD LRMFENCEWORD RLMWORD SHYWORD ALMWORD CGJWORD QUOTEDWORD BLOCKWORD ALICEWORD; do printf 'zanzibar ledger %s\n' "$w" >"$fixture/rt29-$w.txt"; done
for w in PLAINWORD LRMWORD LRMFENCEWORD RLMWORD SHYWORD ALMWORD CGJWORD QUOTEDWORD BLOCKWORD; do
  rt29_expect "$w" alice hidden "$w"
  # U+034F (CGJ) is category Mn, not Cf: failing closed for everyone is fine,
  # so only alice's view is asserted for it.
  [ "$w" = CGJWORD ] || rt29_expect "$w" bob visible "$w"
done
rt29_expect ALICEWORD bob hidden ALICEWORD
rt29_expect ALICEWORD alice visible ALICEWORD

printf 'source-aware-revocation-redteam self-check passed\n'
