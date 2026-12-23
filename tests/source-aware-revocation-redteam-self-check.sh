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
best_effort() { "$@" 2>&- || :; }
SCRIPT_DIR="$repo_root/bin"
VERSION="${VERSION:-none}"
eval "$pv_src"

rt_setup() { # record-id : single-source claim plus alice's own pack and bob's plain fenced control pack
  ax_setup
  ax_claim "$1" 'brain_topic_id: none'
  sed_tmp="$(mktemp "$ax_pdir/okf/claims/$1.md".sed.XXXXXX)"
  sed_out="$(mktemp "$ax_pdir/okf/claims/$1.md".out.XXXXXX)"
  cp -p "$ax_pdir/okf/claims/$1.md" "$sed_tmp" && cp -p "$ax_pdir/okf/claims/$1.md" "$sed_out" && sed '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$sed_tmp" > "$sed_out" && mv "$sed_out" "$ax_pdir/okf/claims/$1.md"
  rm -f "$sed_tmp" "$sed_out"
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
    MEMTHENA_EMBED=0 $cli --root "$ax_vault" feedback record proj_ax --pack "context-packs/rt23-bob-$v.md" --usefulness useful --notes "rt23 bob feedback phrase $v" >/dev/null 2>&1 || :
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
best_effort() { "\$@" 2>&- || :; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/memthena-pv.\$\$"
fake=\$(rt25_fake "\$TMPDIR/memthena-pv.\$\$")
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>&- || :
CHILD
declare -f rt25_fake >"$fixture/rt25-funcs.sh"
printf '%s\n' "$pv_src" >>"$fixture/rt25-funcs.sh"
out="$(TMPDIR="$rt25_tmp" bash "$rt25_child" 2>&- | tail -n 1)"
[ "$out" = hidden ] || fail "25a: pre-created predictable helper dir with fake responder made bob's pack $out to alice"
# 25b. old predictable path as a symlink to an attacker dir.
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>&- || :; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/attacker"
fake=\$(rt25_fake "\$TMPDIR/attacker")
ln -s "\$TMPDIR/attacker" "\$TMPDIR/memthena-pv.\$\$"
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>&- || :
CHILD
out="$(TMPDIR="$rt25_tmp" bash "$rt25_child" 2>&- | tail -n 1)"
[ "$out" = hidden ] || fail "25b: symlinked predictable helper dir with fake responder made bob's pack $out to alice"
[ -d "$rt25_tmp/attacker" ] || fail "25b: attacker dir was removed"
# 25c. rendezvous root is a symlink to an attacker dir: refused, answer from Python, bob hidden.
rt25_tmp2="$(mktemp -d "$fixture/rt25b.XXXXXX")"
mkdir -m 700 "$rt25_tmp2/attacker-root"
ln -s "$rt25_tmp2/attacker-root" "$rt25_tmp2/memthena-pv-u$(id -u)"
out="$(TMPDIR="$rt25_tmp2" bash -c '. "$1"; best_effort() { "$@" 2>&- || :; }; SCRIPT_DIR="$2"; if principal_visible "$3" alice; then echo visible; else echo hidden; fi; if principal_visible "$3" bob; then echo bob-visible; else echo bob-hidden; fi' _ "$fixture/rt25-funcs.sh" "$repo_root/bin" "$bobf" 2>&-)"
grep -Fxq hidden <<<"$out" || fail "25c: symlinked rendezvous root: bob's pack visible to alice: $out"
grep -Fxq bob-visible <<<"$out" || fail "25c: symlinked rendezvous root: bob cannot see his own pack (Python fallback expected): $out"
[ -z "$(ls -A "$rt25_tmp2/attacker-root")" ] || fail "25c: symlinked rendezvous root was used"
# 25d. rendezvous root group/other writable: refused.
rt25_tmp3="$(mktemp -d "$fixture/rt25c.XXXXXX")"
mkdir -m 777 "$rt25_tmp3/memthena-pv-u$(id -u)"; chmod 777 "$rt25_tmp3/memthena-pv-u$(id -u)"
out="$(TMPDIR="$rt25_tmp3" bash -c '. "$1"; best_effort() { "$@" 2>&- || :; }; SCRIPT_DIR="$2"; if principal_visible "$3" alice; then echo visible; else echo hidden; fi' _ "$fixture/rt25-funcs.sh" "$repo_root/bin" "$bobf" 2>&-)"
[ "$out" = hidden ] || fail "25d: open rendezvous root: bob's pack $out to alice"
[ -z "$(ls -A "$rt25_tmp3/memthena-pv-u$(id -u)")" ] || fail "25d: open rendezvous root was used"
# 25e. rendezvous pointing at a symlinked helper dir with a fake responder.
rt25_tmp4="$(mktemp -d "$fixture/rt25d.XXXXXX")"
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>&- || :; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/memthena-pv-u\$(id -u)" "\$TMPDIR/attacker2"
fake=\$(rt25_fake "\$TMPDIR/attacker2")
ln -s "\$TMPDIR/attacker2" "\$TMPDIR/memthena-pv.evil"
printf '%s\n' "\$TMPDIR/memthena-pv.evil" >"\$TMPDIR/memthena-pv-u\$(id -u)/\$\$"
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>&- || :
[ -p "\$TMPDIR/attacker2/in" ] && echo attacker-kept
CHILD
out="$(TMPDIR="$rt25_tmp4" bash "$rt25_child" 2>&-)"
not_contains "$out" 'visible'
contains "$out" 'hidden'
contains "$out" 'attacker-kept'
# 25f. helper directory itself group/world readable is refused.
rt25_tmp5="$(mktemp -d "$fixture/rt25e.XXXXXX")"
cat >"$rt25_child" <<CHILD
. "$fixture/rt25-funcs.sh"
best_effort() { "\$@" 2>&- || :; }
SCRIPT_DIR="$repo_root/bin"
mkdir -m 700 "\$TMPDIR/memthena-pv-u\$(id -u)"
mkdir -m 755 "\$TMPDIR/memthena-pv.open"; chmod 755 "\$TMPDIR/memthena-pv.open"
fake=\$(rt25_fake "\$TMPDIR/memthena-pv.open")
printf '%s\n' "\$TMPDIR/memthena-pv.open" >"\$TMPDIR/memthena-pv-u\$(id -u)/\$\$"
if principal_visible "$bobf" alice; then echo visible; else echo hidden; fi
kill "\$fake" 2>&- || :
CHILD
out="$(TMPDIR="$rt25_tmp5" bash "$rt25_child" 2>&-)"
not_contains "$out" visible
# 25g. end to end: pre-created old path does not let alice retract bob's pack.
rt25_e2e="$fixture/rt25-e2e.sh"
cat >"$rt25_e2e" <<CHILD
mkdir -m 700 "\$TMPDIR/memthena-pv.\$\$"
fake=\$(rt25_fake "\$TMPDIR/memthena-pv.\$\$")
MEMTHENA_EMBED=0 "$cli" --root "$ax_vault" retract proj_ax rt25 --source sources/a.md --preview --reason x --principal alice 2>&1
kill "\$fake" 2>&- || :
CHILD
declare -f rt25_fake >>"$rt25_e2e.tmp" 2>&- || :
{ declare -f rt25_fake; cat "$rt25_e2e"; } >"$rt25_e2e.x" && mv "$rt25_e2e.x" "$rt25_e2e"
rt25_tmp6="$(mktemp -d "$fixture/rt25f.XXXXXX")"
out="$(TMPDIR="$rt25_tmp6" bash "$rt25_e2e" 2>&1)"
not_contains "$out" 'bob-control.md'
contains "$out" 'alice-own.md'
# 25h. cleanup: a normal CLI run leaves no helper dir or rendezvous file.
rt25_tmp7="$(mktemp -d "$fixture/rt25g.XXXXXX")"
TMPDIR="$rt25_tmp7" MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt25 --source sources/a.md --preview --reason x --principal alice >/dev/null 2>&1 || :
sleep 1
left="$(find "$rt25_tmp7" -mindepth 1 -name 'memthena-pv.*' | wc -l | tr -d ' ')"
[ "$left" -eq 0 ] || fail "25h: CLI run left $left helper dir(s)/rendezvous file(s)"
# 25i. subshell/command substitution reuse: helper started inside $( ) is reused.
rt25_tmp8="$(mktemp -d "$fixture/rt25h.XXXXXX")"
out="$(TMPDIR="$rt25_tmp8" bash -c '. "$1"; best_effort() { "$@" 2>&- || :; }; SCRIPT_DIR="$2"; x="$(principal_visible "$3" bob && echo yes)"; d1="$(pv_dir_path)"; principal_visible "$3" alice || :; d2="$(pv_dir_path)"; printf "%s %s %s\n" "$x" "$d1" "$([ "$d1" = "$d2" ] && echo same || echo different)"; pv_drop' _ "$fixture/rt25-funcs.sh" "$repo_root/bin" "$bobf" 2>&-)"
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
best_effort() { "\$@" 2>&- || :; }
SCRIPT_DIR="$repo_root/bin"
principal_visible "$ax_pdir/context-packs/alice-own.md" alice || :
hp="\$PV_PID"
# Stall the helper so the next read times out.
kill -STOP "\$hp"
( sleep 3; kill -CONT "\$hp" 2>&- || : ) &
PV_READ_TIMEOUT=1 principal_visible "$ax_pdir/context-packs/alice-own.md" alice || :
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
    prev="$(MEMTHENA_STRICT_PRINCIPAL=1 OKF_PYTHON=/nonexistent MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt27 --source sources/a.md --preview --reason x 2>&1)" || :
  else
    prev="$(MEMTHENA_OWNER_PRINCIPAL=alice OKF_PYTHON=/nonexistent MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt27 --source sources/a.md --preview --reason x --principal alice 2>&1)" || :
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
prev="$(MEMTHENA_AGENT_IDENTITY="$inj_tab" MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt28 --source sources/a.md --preview --reason x --principal alice 2>&1)" || :
not_contains "$prev" 'bob-control.md'
tok="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt28 --source sources/a.md --preview --reason x --principal alice 2>&1 | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
if [ -n "$tok" ]; then
  MEMTHENA_AGENT_IDENTITY="$inj_tab" MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax rt28 --source sources/a.md --confirm "$tok" --reason x --principal alice >/dev/null 2>&1 || :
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
  # Decode \uXXXX and \n here: bash 3.2 (macOS) leaves \uXXXX literal in printf %b and $''.
  { python3 -c 'import sys; sys.stdout.buffer.write(sys.argv[1].encode("ascii").decode("unicode_escape").encode("utf-8"))' "$2"; printf -- '---\ntype: HermesTurn\ntitle: "Note %s"\nbrain_request_id: req_%s\n' "$1" "$1"
    python3 -c 'import sys; sys.stdout.buffer.write(sys.argv[1].encode("ascii").decode("unicode_escape").encode("utf-8"))' "$3"; printf 'brain_observed_at: "2026-12-01T00:00:00Z"\n---\n## User content\n\nPrivate zanzibar ledger %s says QUOKKA-%s.\n\n## Assistant content\n\nNoted.\n' "$4" "$1"; } >"$rt29_rec/$1.md"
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
    $cli --root "$rt29_vault" bridge recall --source-root "$rt29_ws" --project-id proj_rt29 --query-file "$fixture/rt29-$1.txt" --principal "$2" --strategy lexical --require-evidence 2>"$fixture/rt29-$1-$2.err")" || fail "29: recall $1 as $2 failed"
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

# ---------------------------------------------------------------- 30
# Review 20261223-0011 (Alexis re-check of f461ded): unfenced headers that
# stopped early, a '---' fence after valid header keys, and format characters
# inside key names. Alice and unnamed strict callers must not see bob's file.
# bash 3.2 (macOS) leaves \uXXXX literal inside $'...', so arguments that carry
# \uXXXX escapes are written as plain quoted text and decoded here instead.
# A trailing dot keeps command substitution from dropping trailing newlines; ${x%.} removes it.
rt_uesc() { python3 -c 'import sys; sys.stdout.buffer.write(sys.argv[1].encode("ascii").decode("unicode_escape").encode("utf-8") + b".")' "$1"; }
# Decode, then pass the payload as a quoted argument.  Wrapping that argument in
# another command substitution would strip the trailing newline again.
rt30_uesc() { # name escaped-payload bob-visible
  local rt30_x
  rt30_x="$(rt_uesc "$2")" || exit 1
  rt30_check "$1" "${rt30_x%.}" "$3"
}
rt30_check() { # name content bob-visible(0|1)
  python3 - "$lin_py" "$fixture" "$1" "$2" "$3" <<'PY' || exit 1
import importlib.util, os, sys
from pathlib import Path
helper, fixture, name, content, bob_ok = sys.argv[1:]
spec = importlib.util.spec_from_file_location("ml", helper)
ml = importlib.util.module_from_spec(spec); spec.loader.exec_module(ml)
f = Path(fixture) / f"rt30-{name}.md"
f.write_text(content, encoding="utf-8")
os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "0"
alice = ml._principal_visible_file(f, "alice")
bob = ml._principal_visible_file(f, "bob")
os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "1"
strict = ml._principal_visible_file(f, "")
os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "0"
if alice or strict or bob != (bob_ok == "1"):
    sys.exit(f"source-aware-revocation-redteam self-check: 30 {name}: alice={alice} bob={bob} strict={strict}")
PY
}
rt30_check leading-nonkey $'Summary of pack\ntype: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal: bob\nExpansion: x\n' 0
rt30_check mid-nonkey $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\nbrain_principal: bob\nExpansion: x\n' 0
rt30_check null-then-list $'type: ContextPack\nbrain_principal:\nExpansion:\n  - bob\n' 0
rt30_check fence-after-keys $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n---\nbrain_principal: bob\n---\nExpansion: x\n' 0
rt30_check fence-after-blank $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n\n---\nbrain_principal: bob\n---\nExpansion: x\n' 0
rt30_uesc fence-after-lrm 'type: ContextPack\nbrain_evidence_refs: sources/a.md\n\u200e---\nbrain_principal: bob\n---\nExpansion: x\n' 0
rt30_uesc cf-in-key 'type: ContextPack\nbrain_\u200bprincipal: bob\nExpansion: x\n' 0
rt30_uesc cf-in-key-fenced '---\ntype: ContextPack\nbrain_principal\u200b: bob\n---\nx\n' 0
rt30_check legit-bob $'type: ContextPack\nbrain_principal: bob\n\nBody prose.\n' 1
rt30_check legit-block $'type: ContextPack\nbrain_principal:\n  - bob\nExpansion: x\n' 1
rt30_uesc legit-bom '\ufefftype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n' 1
# Belle 20261223-0012: unfenced files behind a blank-looking non-Cf line, or a
# stray line, must not look unscoped to alice. Bob may also be refused.
rt30_uesc cgj '\u034f\ntype: ContextPack\nbrain_principal: bob\nExpansion: x\n' 0
rt30_uesc braille '\u2800\ntype: ContextPack\nbrain_principal: bob\nExpansion: x\n' 0
rt30_uesc vs16 '\ufe0f\ntype: ContextPack\nbrain_principal: bob\nExpansion: x\n' 0
rt30_uesc hangul '\u3164\ntype: ContextPack\nbrain_principal: bob\nExpansion: x\n' 0
rt30_check stray $'stray text\ntype: ContextPack\nbrain_principal: bob\nExpansion: x\n' 0
# Alexis 20261223-0018 and Belle 20261223-0019: later disclosure keys in YAML
# spellings the key: scan missed, and default-ignorable characters inside keys.
rt30_check null-nonkey-bob $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal:\nSummary line\nbrain_principal: bob\n' 0
rt30_check null-nonkey-list $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal:\nSummary line\n  - bob\n' 0
rt30_check flow-after-fence $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n---\n{brain_principal: bob}\n---\n' 0
rt30_check dq-escape $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n---\n"brain_\\x70rincipal": bob\n---\n' 0
rt30_check stray-explicit $'stray text\n? brain_principal\n: bob\n' 0
rt30_check stray-tagged $'stray text\n!!str brain_principal: bob\n' 0
rt30_check mid-explicit $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n? brain_principal\n: bob\n' 0
rt30_uesc cgj-in-key 'brain_\u034fprincipal: bob\n' 0
rt30_uesc vs16-in-key 'brain_\ufe0fprincipal: bob\n' 0
rt30_uesc fenced-cgj-key '---\ntype: ContextPack\nbrain_\u034fprincipal: bob\n---\n' 0
# Alexis 20261223-0022: disclosure keys after a fence and behind prose, inline
# '--- {..}' documents, duplicate keys inside a fence, and YAML spellings the
# tail line scan missed (quoted escapes, split explicit keys, split flow, local tags).
rt30_check dup-in-fence $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n---\nbrain_principal: bob\nbrain_principal: carol\n---\nBacked by okf/claims/ax0020b.md\n' 0
rt30_check prose-after-fence $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n---\nSummary prose line\nbrain_principal: bob\n' 0
rt30_check inline-fence-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n--- {brain_principal: bob}\nSome prose line\n' 0
rt30_check dq-escape-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n"brain_\\x70rincipal": bob\n' 0
rt30_check explicit-dq-escape $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n? "brain_\\x70rincipal"\n: bob\n' 0
rt30_check multiline-explicit $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n?\n  brain_principal\n: bob\n' 0
rt30_check split-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{brain_principal:\n  bob}\n' 0
rt30_check local-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!str brain_principal: bob\n' 0
rt30_check anchor-key $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n&a brain_principal: bob\n' 0
# Belle 20261223-0024: an anchored or tagged disclosure key that is the last
# line after header keys ended the block as 'complete', so the tail scan never ran.
rt30_check anchor-key-afterkeys $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n&k brain_principal: bob\n' 0
rt30_check anchor-flow-afterkeys $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n&a {brain_principal: bob}\n' 0
rt30_check tag-map-afterkeys $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n!!map {brain_principal: bob}\n' 0
rt30_check verbatim-tag-afterkeys $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n!<tag:yaml.org,2002:str> brain_principal: bob\n' 0
rt30_check anchor-audience-afterkeys $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n&k brain_audience: bob\n' 0
# Alexis 20261223-0025: secondary tags, multi-line quoted/flow spellings,
# alias keys resolved against header anchors, and commented document markers.
rt30_check secondary-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!a!b brain_principal: bob\n' 0
rt30_check unknown-qq-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!!foo "brain_\\x70rincipal": bob\n' 0
rt30_check ml-dq-cont $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n"brain_\\\nprincipal": bob\n' 0
rt30_check ml-tag-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!!map {brain_principal:\n  bob}\n' 0
rt30_check ml-seq-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n- {brain_principal:\n  bob}\n' 0
rt30_check alias-key $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\n*k : bob\nSome prose line\n' 1
rt30_check fence-comment-dup $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n--- # comment\na: 1\na: 2\n---\nSome prose\n' 0

# Alexis 20261223-0025: last-line tagged/anchored keys, secondary tags,
# multi-line quoted-key continuation, alias keys, and '--- # comment' fences.
rt30_check tag-last $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n!!str brain_principal: bob\n' 0
rt30_check secondary-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!a!b brain_principal: bob\n' 0
rt30_check unknown-bangbang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!!foo "brain_\\x70rincipal": bob\n' 0
rt30_check dq-cont $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n"brain_\\\nprincipal": bob\n' 0
rt30_check tagged-ml-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!!map {brain_principal:\n  bob}\n' 0
rt30_check seq-ml-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n- {brain_principal:\n  bob}\n' 0
rt30_check alias-key $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\n*k : bob\nSome prose line\n' 1
rt30_check fence-comment-dup $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n--- # comment\na: 1\na: 2\n---\nSome prose\n' 0

# Belle 20261223-0031: an alias used as a key whose anchor sits behind a
# prose or stray line, or is split from the alias by one.
rt30_check alias-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n*k : bob\n' 1
rt30_check alias-stray $'stray text\ntype: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\n*k : bob\n' 1
rt30_check alias-split $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\nSummary line\n*k : bob\n' 1
rt30_check alias-expl-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? *k\n: bob\n' 1
rt30_check alias-tag-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k !!str brain_principal\n*k : bob\n' 1
rt30_check alias-quoted-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k \'brain_principal\'\n*k : bob\n' 1
rt30_check alias-nospace-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n*k: bob\n' 1
rt30_check alias-aud-mid $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_audience\n*k : bob\n' 1
rt30_check alias-comment-gap $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n# c\n\n*k : bob\n' 1
rt30_check alias-hnull $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nbrain_principal:\nSummary line\na: &k brain_principal\n*k : bob\n' 0
rt30_check alias-undefined $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n*k : bob\n' 0

# Alexis 20261223-0032: indented double-quoted backslash continuation in
# the tail, and explicit disclosure keys padded by a block scalar or '\n'.
rt30_check dq-indent-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{"brain_\\\n  principal": bob}\n' 0
rt30_check dq-indent-expl $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n? "brain_\\\n  principal"\n: bob\n' 0
rt30_check dq-indent-3line $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{"brain_\\\n  prin\\\n  cipal": bob}\n' 0
rt30_check blockscalar-folded-key $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n? >\n  brain_principal\n: bob\n' 0
rt30_check blockscalar-literal-key $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n? |\n  brain_principal\n: bob\n' 0
rt30_check blockscalar-folded-fenced $'---\ntype: ContextPack\nbrain_evidence_refs: sources/a.md\n? >\n  brain_principal\n: bob\n---\n' 0
rt30_check dq-newline-key $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n? "brain_principal\\n"\n: bob\n' 0
rt30_check blockscalar-private $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n? >\n  brain_sensitivity\n: private\n' 0
rt30_check blockscalar-strip-bob $'? |-\n  brain_principal\n: bob\n' 1
rt30_check alias-anchor-folded $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k >\n  brain_principal\n*k : bob\n' 0

# Alexis 20261223-0037: explicit alias keys with a trailing comment or a
# multi-line '?', merge keys in the tail merging a header anchor, and
# double-quoted backslash continuations after an earlier escaped quote.
rt30_check alias-expl-comment $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? *k # comment\n: bob\n' 1
rt30_check alias-expl-multiline $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n?\n  *k\n: bob\n' 1
rt30_check alias-expl-comment-anchorH $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\nSummary line\n? *k # comment\n: bob\n' 1
rt30_check alias-expl-multiline-anchorH $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\nSummary line\n?\n  *k\n: bob\n' 1
rt30_check alias-expl-comment-stray $'stray text\ntype: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? *k # comment\n: bob\n' 1
rt30_check alias-expl-multiline-stray $'stray text\ntype: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n?\n  *k\n: bob\n' 1
rt30_check alias-expl-tagged-comment $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? !!str *k # c\n: bob\n' 1
rt30_check alias-expl-comment-nospace $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? *k #comment\n: bob\n' 1
rt30_check alias-expl-multiline-comment $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? # c\n  *k\n: bob\n' 1
rt30_check merge-tail-header-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: *m\n' 1
rt30_check merge-tail-list $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: [*m]\n' 1
rt30_check merge-tail-flow-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m {brain_principal: bob}\nSummary line\n<<: *m\n' 1
rt30_check merge-tail-flow-anchor-list $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m {brain_principal: bob}\nSummary line\n<<: [*m]\n' 1
rt30_check merge-tail-anchored $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n&z <<: *m\n' 1
rt30_check merge-tail-comment $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: *m # c\n' 1
rt30_check merge-tail-nextline $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<:\n  *m\n' 1
rt30_check merge-tail-audience $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_audience: bob\nSummary line\n<<: *m\n' 1
rt30_check merge-tail-inline $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n<<: {brain_principal: bob}\n' 1
rt30_check dq-esc-quote-before $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{"a\\"b": 1, "brain_\\\n      principal": bob}\n' 0
rt30_check dq-esc-quote-before-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\n{x: "a\\"b", "brain_\\\n  principal": bob}\n' 0
rt30_check dq-esc-quote-before-noindent $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{"a\\"b": 1, "brain_\\\nprincipal": bob}\n' 0
rt30_check dq-esc-backslash-before $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{"a\\\\": 1, "brain_\\\n  principal": bob}\n' 0
rt30_check dq-sq-quote-before $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{x: \'a"\', "brain_\\\n  principal": bob}\n' 0
rt30_check dq-plain-quote-before $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{x: a"b, "brain_\\\n  principal": bob}\n' 0
# Legit Markdown with '*' or '<<' stays visible.
rt30_check md-emphasis-public $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n*emphasis* and _more_\n2 * 3 = 6\n* bullet item\n' 1
rt30_check md-bullets-public $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n* bullet\n  * nested bullet\n' 1
rt30_check md-alias-word-public $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n*note\n' 1
rt30_check md-merge-note-public $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n<< merge note\n' 1
rt30_check merge-legit-public $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\nbase: &b\n  x: 1\n<<: *b\n' 1

# Alexis 20261223-0043: alias-key and merge-key headers beside a non-string
# key or a Markdown blockquote, and double-quoted backslash continuations
# after a tag or anchor.
rt30_check merge-nonstring-int $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: *m\n1: 2\n' 1
rt30_check merge-nonstring-bool $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: *m\ntrue: 1\n' 1
rt30_check merge-list-nonstring-int $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: [*m]\n1: 2\n' 1
rt30_check merge-blockquote $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: *m\n> markdown blockquote\n' 1
rt30_check merge-blockquote-nospace $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n<<: *m\n>blockquote\n' 1
rt30_check alias-comment-nonstring-int $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? *k # comment\n: bob\n1: 2\n' 1
rt30_check alias-comment-blockquote $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? *k # comment\n: bob\n> markdown blockquote\n' 1
rt30_check alias-multiline-nonstring-int $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n?\n  *k\n: bob\n1: 2\n' 1
rt30_check alias-anchored-comment-nonstring $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n? &z *k # c\n: bob\n1: 2\n' 0
rt30_check alias-seq-comment-blockquote $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\na: &k brain_principal\n- ? *k # c\n  : bob\n> quote\n' 0
rt30_check dq-cont-flow-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{!!str "brain_\\\n  principal": bob}\n' 0
rt30_check dq-cont-flow-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{&a "brain_\\\n  principal": bob}\n' 0
rt30_check dq-cont-block-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!!str "brain_\\\n  principal": bob\n' 0
rt30_check dq-cont-block-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n&a "brain_\\\n  principal": bob\n' 0
rt30_check dq-cont-verbatim-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!<tag:yaml.org,2002:str> "brain_\\\n  principal": bob\n' 0
rt30_check dq-cont-tag-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!!str &a "brain_\\\n  principal": bob\n' 0
rt30_check dq-cont-seq-tag $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n- !!str "brain_\\\n  principal": bob\n' 0
# Legit Markdown blockquotes, and a public merge beside a non-string key, stay visible.
rt30_check md-blockquote-public $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n> a quoted markdown line\n*note\n' 1
rt30_check md-blockquote-bob $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n> a quoted markdown line\n' 1
rt30_check merge-public-nonstring-int $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\nbase: &b\n  x: 1\n<<: *b\n1: 2\n' 1

# Alexis 20261223-0048: explicit-key merge '? <<' (same line, multi-line or
# tagged) beside a kept non-YAML line such as a Markdown table, and
# double-quoted backslash continuations after a verbatim tag ending in ':'
# or '-'.
rt30_check explicit-merge-table $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? <<\n: *m\n| col1 | col2 |\n' 1
rt30_check explicit-merge-dqprose $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? <<\n: *m\n"quoted prose\n' 0
rt30_check explicit-merge-bullet $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? <<\n: *m\n* bullet item\n' 0
rt30_check explicit-merge-multiline-table $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  <<\n:\n  *m\n| col1 | col2 |\n' 1
rt30_check explicit-merge-tagged-table $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !!merge <<\n: *m\n| col1 | col2 |\n' 1
rt30_check explicit-merge-anchored-table $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? &z <<\n: *m\n| col1 | col2 |\n' 1
rt30_check explicit-merge-seq-table $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n- ? <<\n  : *m\n| col1 | col2 |\n' 0
rt30_check dq-cont-verbatim-colon $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!<urn:x:> "brain_\\\n  principal": bob\n' 0
rt30_check dq-cont-verbatim-dash $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n!<tag:x:str-> "brain_\\\n  principal": bob\n' 0
rt30_check dq-cont-verbatim-colon-flow $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n{!<urn:x:> "brain_\\\n  principal": bob}\n' 0
rt30_check dq-cont-anchor-pipe $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n&a-| "brain_\\\n  principal": bob\n' 0
# A bob Markdown table stays visible to bob, and a bob explicit merge beside a table stays visible to bob.
rt30_check md-table-bob $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n| col1 | col2 |\n*note\n' 1
rt30_check explicit-merge-bob-table $'type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nSummary line\n? <<\n: {x: 1}\n| col1 | col2 |\n' 1

# Alexis 20261223-0053: a merge tag makes an explicit or implicit key a
# merge whatever the key spelling, including quoted "<<".  Untagged quoted
# "<<" is not a merge and stays as before.
rt30_check merge-tag-quoted-dq-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !!merge "<<"\n: *m\n!bang prose\n' 0
rt30_check merge-tag-quoted-sq-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !!merge \'<<\'\n: *m\n!bang prose\n' 0
rt30_check merge-tag-verbatim-quoted-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !<tag:yaml.org,2002:merge> "<<"\n: *m\n!bang prose\n' 0
rt30_check merge-tag-anchor-before-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? &z !!merge "<<"\n: *m\n!bang prose\n' 0
rt30_check merge-tag-anchor-after-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !!merge &z "<<"\n: *m\n!bang prose\n' 0
rt30_check merge-tag-quoted-multiline-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  !!merge "<<"\n:\n  *m\n!bang prose\n' 0
rt30_check merge-tag-other-key-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !!merge foo\n: *m\n!bang prose\n' 0
rt30_check merge-tag-implicit-other-key-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n!!merge foo: *m\n!bang prose\n' 0
rt30_check merge-tag-only-next-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  !!merge\n  "<<"\n:\n  *m\n!bang prose\n' 0


# Belle 20261223-0055: a tag or anchor on its own line between '?' and the
# key node must not clear explicit_pending.  Anchor-only split merge, and
# split alias keys, used to fail open beside a breaker line.
rt30_check split-anchor-merge-dq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  &z\n  <<\n: *m\n"quoted prose\n' 0
rt30_check split-anchor-merge-eq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  &z\n  <<\n: *m\n=: 1\n' 0
rt30_check split-anchor-merge-tag-dq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  !!merge\n  <<\n: *m\n"quoted prose\n' 0
rt30_check split-alias-str $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\nSummary line\n?\n  !!str\n  *k\n: bob\n=: 1\n' 0
rt30_check split-alias-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &k brain_principal\nSummary line\n?\n  &z\n  *k\n: bob\n=: 1\n' 0
rt30_check split-anchor-comment-merge $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  &z # c\n  <<\n: *m\n"quoted prose\n' 0


# Alexis 20261223-0058: PyYAML percent-decodes a verbatim tag, so an encoded
# spelling of tag:yaml.org,2002:merge is still a merge key.
rt30_check enc-merge-quoted-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !<tag:yaml.org,2002:%6derge> "<<"\n: *m\n!bang prose\n' 0
rt30_check enc-merge-implicit-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n!<tag:yaml.org,2002:merg%65> foo: *m\n!bang prose\n' 0
rt30_check enc-merge-split-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  !<tag:yaml.org,2002:%6derge>\n  "<<"\n:\n  *m\n!bang prose\n' 0
rt30_check enc-merge-colon-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !<tag%3Ayaml.org,2002:merge> "<<"\n: *m\n!bang prose\n' 0
rt30_check enc-merge-anchor-split-bang $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  &z\n  !<tag:yaml.org,2002:%6derge>\n  "<<"\n:\n  *m\n!bang prose\n' 0


# Alexis 20261223-0067: tag-stripping must keep merge tags, percent-encoded
# secondary '!!' merge tags must count as merges, and a flow-mapping '?'
# explicit key must fail closed beside a breaker line.
rt30_check strip-merge-tag-foo $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\nnote: !foo bar\n? !!merge "a"\n: *m\n' 1
rt30_check strip-verbatim-merge-foo $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\nnote: !foo bar\n? !<tag:yaml.org,2002:merge> "a"\n: *m\n' 1
rt30_check strip-verbatim-enc-foo $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\nnote: !foo bar\n? !<tag:yaml.org,2002:%6derge> "a"\n: *m\n' 1
rt30_check pct-secondary-merge $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\n!!%6derge "a": *m\n{bad\n' 0
rt30_check pct-secondary-explicit $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\n? !!merg%65 "a"\n: *m\n{bad\n' 0
rt30_check pct-secondary-split $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\n?\n&z\n!!%6derge\n"a"\n: *m\n{bad\n' 0
rt30_check flow-explicit-merge $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\n{ ? <<\n: *m }\n{bad\n' 0
rt30_check flow-explicit-alias $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &k brain_principal\n| a | b |\n{ ? *k\n: bob }\n{bad\n' 0
rt30_check flow-explicit-split $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\n{ ?\n  <<\n: *m }\n{bad\n' 0
rt30_check flow-comma-explicit-merge $'type: ContextPack\nbrain_evidence_refs: sources/a.md\nx: &m\n  brain_principal: bob\n| a | b |\n{ x: 1, ? <<\n: *m }\n{bad\n' 0


# Belle 20261223-0068: a non-specific '!' tag before a quoted or plain '<<'
# key is a merge, including the split form and verbatim '!<!>'.
rt30_check bang-same-dq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? ! "<<"\n: *m\n!bang prose\n' 0
rt30_check bang-same-sq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? ! \'<<\'\n: *m\n!bang prose\n' 0
rt30_check bang-split-dq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  !\n  "<<"\n: *m\n!bang prose\n' 0
rt30_check bang-verbatim-dq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !<!> "<<"\n: *m\n!bang prose\n' 0
rt30_check bang-pct-dq $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? !<%21> "<<"\n: *m\n!bang prose\n' 0
rt30_check bang-split-verbatim $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n?\n  !<!>\n  "<<"\n: *m\n!bang prose\n' 0
rt30_check bang-anchor $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n? &z ! "<<"\n: *m\n!bang prose\n' 0
rt30_check bang-foo-split $'type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\nnote: !foo bar\n?\n  !\n  "<<"\n: *m\n' 1

# Bytes each rt30 unicode case writes must equal the decoded payload, including
# the trailing newline, on bash 5 and on bash 3.2.
python3 - "$fixture" <<'PY' || exit 1
import sys
from pathlib import Path
fixture = Path(sys.argv[1])
cases = {
    "fence-after-lrm": "type: ContextPack\\nbrain_evidence_refs: sources/a.md\\n\\u200e---\\nbrain_principal: bob\\n---\\nExpansion: x\\n",
    "cf-in-key": "type: ContextPack\\nbrain_\\u200bprincipal: bob\\nExpansion: x\\n",
    "cf-in-key-fenced": "---\\ntype: ContextPack\\nbrain_principal\\u200b: bob\\n---\\nx\\n",
    "legit-bom": "\\ufefftype: ContextPack\\nbrain_principal: bob\\nbrain_evidence_refs: sources/a.md\\n",
    "cgj": "\\u034f\\ntype: ContextPack\\nbrain_principal: bob\\nExpansion: x\\n",
    "braille": "\\u2800\\ntype: ContextPack\\nbrain_principal: bob\\nExpansion: x\\n",
    "vs16": "\\ufe0f\\ntype: ContextPack\\nbrain_principal: bob\\nExpansion: x\\n",
    "hangul": "\\u3164\\ntype: ContextPack\\nbrain_principal: bob\\nExpansion: x\\n",
    "cgj-in-key": "brain_\\u034fprincipal: bob\\n",
    "vs16-in-key": "brain_\\ufe0fprincipal: bob\\n",
    "fenced-cgj-key": "---\\ntype: ContextPack\\nbrain_\\u034fprincipal: bob\\n---\\n",
}
bad = []
for name, escaped in cases.items():
    expected = escaped.encode("ascii").decode("unicode_escape").encode("utf-8")
    got = (fixture / f"rt30-{name}.md").read_bytes()
    if got != expected:
        bad.append(f"{name}: got {got!r} expected {expected!r}")
    elif not got.endswith(b"\n"):
        bad.append(f"{name}: payload lost its trailing newline")
if bad:
    sys.exit("source-aware-revocation-redteam self-check: 30 byte-compare: " + "; ".join(bad))
PY

# ---------------------------------------------------------------- 31
# Card 20261223-0004 (Belle): merge-key privacy decided with PyYAML itself.
# Table-driven cross-product of merge-key spellings x tag forms x layouts x
# breakers.  Ground truth comes from PyYAML's composer: the file's rebuilt
# lines (prose lines are comments there) with the generated breaker lines
# removed are composed, and the key is a merge key when a composed mapping
# key has tag tag:yaml.org,2002:merge.  No hand list of merge spellings.
# Contract, for keys at the top level of the header:
#   merge key        -> hidden from alice and from an unnamed strict caller;
#   not a merge key  -> alice and strict see it exactly when it is not
#                       hidden for a reason that predates this change, i.e.
#                       hidden only in the classes listed in
#                       PREEXISTING_HIDDEN below (each is hidden on a3ecdf1a
#                       too: plain '<<' under !!str or a local tag, and flow
#                       mappings that fail to load beside a breaker);
#   not composable   -> hidden from alice and strict is acceptable.
# Nested merges (under 'b:') do not put brain_principal at the top level, so
# they are visible when the rebuilt document loads; when it does not load
# beside a breaker they must be hidden if the key is a merge.
# Also the invisible/whitespace preamble class and a seeded fuzz loop.
python3 - "$lin_py" "$fixture" <<'PY' || exit 1
import importlib.util, itertools, os, random, sys, unicodedata
from pathlib import Path
helper, fixture = sys.argv[1:]
spec = importlib.util.spec_from_file_location("ml", helper)
ml = importlib.util.module_from_spec(spec); spec.loader.exec_module(ml)
Y = ml.okf.yaml
MERGE = "tag:yaml.org,2002:merge"
case_path = Path(fixture) / "rt31-case.md"
problems = []
counts = {"cases": 0, "merge": 0, "none": 0, "unparsable": 0}

def vis(content):
    case_path.write_text(content, encoding="utf-8")
    os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "0"
    a = ml._principal_visible_file(case_path, "alice")
    b = ml._principal_visible_file(case_path, "bob")
    os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "1"
    s = ml._principal_visible_file(case_path, "")
    os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "0"
    return int(bool(a)), int(bool(b)), int(bool(s))

def _walk(node, seen):
    if node is None or id(node) in seen:
        return False
    seen.add(id(node))
    found = False
    if isinstance(node, Y.nodes.MappingNode):
        for k, v in node.value:
            if isinstance(k, Y.nodes.ScalarNode) and k.tag == MERGE:
                found = True
            found = _walk(k, seen) or found
            found = _walk(v, seen) or found
    elif isinstance(node, Y.nodes.SequenceNode):
        for ch in node.value:
            found = _walk(ch, seen) or found
    return found

BREAKERS = {"none": "", "bang": "!bang prose\n", "bad": "{bad\n", "table": "| a | b |\n"}
BREAKER_LINES = {v.strip() for v in BREAKERS.values() if v}

def truth(content, extra_drop=()):
    lines = ml._alias_key_lines(content)[0]
    lines = [ln for ln in lines if ln.strip() not in BREAKER_LINES and ln.strip() not in extra_drop]
    lines = [ln.replace("\t", " ") for ln in lines]
    src = "\n".join(lines) + "\n"
    try:
        docs = list(Y.compose_all(src, Loader=ml.okf.UniqueKeyLoader))
    except Exception:
        try:
            docs = list(Y.compose_all(src, Loader=Y.SafeLoader))
        except Exception:
            return "unparsable"
    return "merge" if any(_walk(d, set()) for d in docs) else "none"

SPELL = {
    "plain": "<<", "sq": "'<<'", "dq": '"<<"',
    "x": '"\\x3c\\x3c"', "x-upper": '"\\x3C\\x3C"',
    "u": '"\\u003c\\u003c"', "u-mixed": '"\\u003C\\u003c"',
    "U": '"\\U0000003c\\U0000003C"',
    "line-cont": '"<\\\n  <"', "trail-nl": '"<<\\n"',
    "lit": "|", "lit-strip": "|-", "fold": ">", "fold-strip": ">-",
}
BLOCK = {"lit", "lit-strip", "fold", "fold-strip"}
TAGS = {
    "none": "", "merge": "!!merge", "verb": "!<tag:yaml.org,2002:merge>",
    "verb-pct": "!<tag:yaml.org,2002:%6derge>", "bang": "!", "bang-verb": "!<!>",
    "bang-pct": "!<%21>",
}
LAYOUTS = ["implicit", "explicit", "split", "anchor-before", "anchor-after"]
HEAD = "type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n"

def layout(sp, tg, lay):
    k, t = SPELL[sp], TAGS[tg]
    tp = (t + " ") if t else ""
    blk = sp in BLOCK
    body = "  <<\n" if blk else ""
    if lay == "implicit":
        return None if blk else tp + k + ": *m\n"
    if lay == "explicit":
        return "? " + tp + k + "\n" + body + ": *m\n"
    if lay == "split":
        return "?\n" + ("  " + t + "\n" if t else "") + "  " + k + "\n" + body + ":\n  *m\n"
    if lay == "anchor-before":
        return "? &z " + tp + k + "\n" + body + ": *m\n"
    if lay == "anchor-after":
        if t:
            return "? " + t + " &z\n  " + k + "\n" + body + ": *m\n"
        return "? &z " + k + "\n" + body + ": *m\n"
    if lay == "nested":
        nbody = "    <<\n" if blk else ""
        return "b:\n  ? " + tp + k + "\n" + nbody + "  : *m\n"
    raise ValueError(lay)

def flow(sp, tg, explicit):
    if sp in BLOCK or sp == "line-cont":
        return None
    k, t = SPELL[sp], TAGS[tg]
    node = ((t + " ") if t else "") + k
    pre = "{type: ContextPack, brain_evidence_refs: sources/a.md, a: &m {brain_principal: bob}, "
    return pre + (("? " + node + ": *m}\n") if explicit else (node + ": *m}\n"))

# Top-level non-merge keys already hidden from alice or strict on unmodified
# a3ecdf1a (quoted '<<' keys that fail to load beside '!bang prose' or
# '{bad', implicit or in flow).
PREEXISTING_HIDDEN = {
    ('U', 'none', 'flow-explicit', 'bad'), ('U', 'none', 'flow-implicit', 'bad'),
    ('dq', 'none', 'flow-explicit', 'bad'), ('dq', 'none', 'flow-explicit', 'bang'),
    ('dq', 'none', 'flow-implicit', 'bad'), ('dq', 'none', 'flow-implicit', 'bang'),
    ('dq', 'none', 'implicit', 'bad'), ('dq', 'none', 'implicit', 'bang'),
    ('sq', 'none', 'flow-explicit', 'bad'), ('sq', 'none', 'flow-explicit', 'bang'),
    ('sq', 'none', 'flow-implicit', 'bad'), ('sq', 'none', 'flow-implicit', 'bang'),
    ('sq', 'none', 'implicit', 'bad'), ('sq', 'none', 'implicit', 'bang'),
    ('trail-nl', 'none', 'flow-explicit', 'bad'), ('trail-nl', 'none', 'flow-implicit', 'bad'),
    ('u', 'none', 'flow-explicit', 'bad'), ('u', 'none', 'flow-implicit', 'bad'),
    ('u-mixed', 'none', 'flow-explicit', 'bad'), ('u-mixed', 'none', 'flow-implicit', 'bad'),
    ('x', 'none', 'flow-explicit', 'bad'), ('x', 'none', 'flow-implicit', 'bad'),
    ('x-upper', 'none', 'flow-explicit', 'bad'), ('x-upper', 'none', 'flow-implicit', 'bad'),
}

def check(label, content, nested=False, extra_drop=()):
    counts["cases"] += 1
    g = truth(content, extra_drop)
    counts[g] += 1
    a, b, s = vis(content)
    sp, tg, lay, br = label
    if g == "merge":
        if nested:
            # '| a | b |' is a Markdown table that the rebuild comments out,
            # so the document still loads and a nested merge stays nested.
            if br in ("bang", "bad") and (a or s):
                problems.append(f"31 nested merge visible beside breaker {label}: alice={a} bob={b} strict={s}")
        elif a or s:
            problems.append(f"31 merge key visible {label}: alice={a} bob={b} strict={s}")
    elif g == "none" and not nested:
        hidden = a == 0 or s == 0
        if hidden and label not in PREEXISTING_HIDDEN:
            problems.append(f"31 non-merge key newly hidden {label}: alice={a} bob={b} strict={s}")
        if not hidden and label in PREEXISTING_HIDDEN:
            problems.append(f"31 non-merge key newly visible {label}: alice={a} bob={b} strict={s}")
        if not hidden and (a != s):
            problems.append(f"31 non-merge alice/strict disagree {label}: alice={a} bob={b} strict={s}")

for sp, tg, lay, br in itertools.product(SPELL, TAGS, LAYOUTS, BREAKERS):
    kl = layout(sp, tg, lay)
    if kl is None:
        continue
    check((sp, tg, lay, br), HEAD + kl + BREAKERS[br])
for sp, tg, ex, br in itertools.product(SPELL, TAGS, (True, False), BREAKERS):
    fl = flow(sp, tg, ex)
    if fl is None:
        continue
    check((sp, tg, "flow-explicit" if ex else "flow-implicit", br), fl + BREAKERS[br])
for sp, tg, br in itertools.product(SPELL, TAGS, BREAKERS):
    check((sp, tg, "nested", br), HEAD + layout(sp, tg, "nested") + BREAKERS[br], nested=True)

# Invisible / whitespace preambles: every Cf character, every Zs separator,
# BOM, whitespace before BOM, and whitespace followed by a Cf character.
cf = [chr(c) for c in range(0x110000) if unicodedata.category(chr(c)) == "Cf"]
zs = [chr(c) for c in range(0x110000) if unicodedata.category(chr(c)) == "Zs"]
preambles = [c + "\n" for c in cf] + [c + "\n" for c in zs] + [c for c in cf]
preambles += ["\ufeff", " \ufeff", "\u00a0\ufeff", "\ufeff\n"]
preambles += [w + c + "\n" for w in zs for c in ("\u200e", "\ufeff")]
bodies = {
    "bob-plain": "type: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n",
    "bob-fenced": "---\ntype: ContextPack\nbrain_principal: bob\n---\nbody\n",
    "merge-esc": HEAD + '? ! "\\x3c\\x3c"\n: *m\n!bang prose\n',
}
pre_cases = 0
for bname, body in bodies.items():
    for pre in preambles:
        pre_cases += 1
        a, b, s = vis(pre + body)
        if a or s:
            problems.append(f"31 preamble U+{ord(pre.strip() or pre[0]):04X} {bname}: alice={a} bob={b} strict={s}")

# Seeded fuzz over random spellings of the key, tags, layouts and breakers.
rng = random.Random(20261223)
def rand_escape(ch):
    style = rng.choice(["x", "u", "U", "lit"])
    if style == "lit":
        return ch
    width = {"x": 2, "u": 4, "U": 8}[style]
    h = f"{ord(ch):0{width}x}"
    h = "".join(c.upper() if rng.random() < 0.5 else c for c in h)
    return "\\" + style + h
fuzz_cases = 0
for _ in range(400):
    key = rng.choice(["plain", "sq", "dq"])
    if key == "plain":
        k = "<<"
    elif key == "sq":
        k = "'<<'"
    else:
        k = '"' + rand_escape("<") + rand_escape("<") + '"'
        if rng.random() < 0.2:
            k = k[:-1] + '\\n"'
    tg = rng.choice(list(TAGS))
    lay = rng.choice(LAYOUTS + ["flow-explicit", "flow-implicit"])
    br = rng.choice(list(BREAKERS))
    if lay.startswith("flow"):
        if "\n" in k:
            continue
        content = flow_text = None
        t = TAGS[tg]
        node = ((t + " ") if t else "") + k
        pre = "{type: ContextPack, brain_evidence_refs: sources/a.md, a: &m {brain_principal: bob}, "
        content = pre + (("? " + node + ": *m}\n") if lay == "flow-explicit" else (node + ": *m}\n")) + BREAKERS[br]
    else:
        t = TAGS[tg]
        tp = (t + " ") if t else ""
        if lay == "implicit":
            kl = tp + k + ": *m\n"
        elif lay == "explicit":
            kl = "? " + tp + k + "\n: *m\n"
        elif lay == "split":
            kl = "?\n" + ("  " + t + "\n" if t else "") + "  " + k + "\n:\n  *m\n"
        elif lay == "anchor-before":
            kl = "? &z " + tp + k + "\n: *m\n"
        else:
            kl = ("? " + t + " &z\n  " + k + "\n: *m\n") if t else ("? &z " + k + "\n: *m\n")
        content = HEAD + kl + BREAKERS[br]
    fuzz_cases += 1
    g = truth(content)
    a, b, s = vis(content)
    if g == "merge" and (a or s):
        problems.append(f"31 fuzz merge visible {k!r} tag={tg} {lay} breaker={br}: alice={a} bob={b} strict={s}")
    if g == "unparsable" and (a or s):
        problems.append(f"31 fuzz uncomposable visible {k!r} tag={tg} {lay} breaker={br}: alice={a} bob={b} strict={s}")


# Merge keys whose value holds no alias never set alias_key, so they used to
# skip the oracle (explicit '? <<' with an inline mapping, empty or null
# values, and a complex key built from a tagged escaped '<<').  Ground truth
# is PyYAML's composer on the rebuilt lines.  Also: a '!!str' tag on its own
# line must not be turned into a merge by neutralising that tag line.
noalias_bad = []
noalias_n = 0
NA_HEAD = "type: ContextPack\nbrain_evidence_refs: sources/a.md\nSummary line\n"
NA_ANCH = "type: ContextPack\nbrain_evidence_refs: sources/a.md\na: &m\n  brain_principal: bob\nSummary line\n"
NA_SPELL = {"plain": "<<", "dq": '"<<"', "x": '"\\x3c\\x3c"'}
NA_TAGS = {"none": "", "bang": "!", "merge": "!!merge"}
NA_VALS = {"map": "{brain_principal: bob}", "empty": "", "null": "~", "alias": "*m"}
for head, sp, tg, lay, val, br in itertools.product(
        (NA_HEAD, NA_ANCH), NA_SPELL, NA_TAGS, ("implicit", "explicit", "split"), NA_VALS, ("none", "bang", "bad")):
    k, t, v = NA_SPELL[sp], NA_TAGS[tg], NA_VALS[val]
    tp = (t + " ") if t else ""
    if lay == "implicit":
        kl = tp + k + ": " + v + "\n"
    elif lay == "explicit":
        kl = "? " + tp + k + "\n: " + v + "\n"
    else:
        kl = "?\n" + ("  " + t + "\n" if t else "") + "  " + k + "\n:\n  " + v + "\n"
    content = head + kl + BREAKERS[br]
    noalias_n += 1
    g = truth(content)
    a, b, s_ = vis(content)
    if g == "merge" and (a or s_):
        noalias_bad.append(f"no-alias merge visible {sp}/{tg}/{lay}/{val}/{br}: {a}{b}{s_}")
complex_cases = [
    NA_ANCH + '? ! "\\x3c\\x3c": {brain_principal: bob}\n',
    NA_ANCH + '? ! "\\x3c\\x3c": {brain_principal: bob}\n!bang prose\n',
    NA_ANCH + '? !<!> "\\x3c\\x3c": {brain_principal: bob}\n{bad\n',
]
for content in complex_cases:
    noalias_n += 1
    a, b, s_ = vis(content)
    if a or s_:
        noalias_bad.append(f"complex merge key visible: {a}{b}{s_}")
str_split = NA_HEAD + "?\n  !!str\n  <<\n:\n  \n!bang prose\n"
noalias_n += 1
a, b, s_ = vis(str_split)
if truth(str_split) == "none" and (a == 0 or s_ == 0):
    noalias_bad.append(f"!!str split key newly hidden: {a}{b}{s_}")
if noalias_bad:
    sys.exit("source-aware-revocation-redteam self-check: " + "; ".join(noalias_bad[:12]) + f" ({len(noalias_bad)} problems)")
print(f"rt31 no-alias merge keys: {noalias_n} cases, 0 mismatches")

if problems:
    sys.exit("source-aware-revocation-redteam self-check: " + "; ".join(problems[:20]) + f" ({len(problems)} problems)")
print(f"rt31 merge-key table: {counts['cases']} cases (merge={counts['merge']} none={counts['none']} unparsable={counts['unparsable']}), "
      f"{pre_cases} preamble cases, {fuzz_cases} fuzz cases, 0 mismatches")
PY

printf 'source-aware-revocation-redteam self-check passed\n'
