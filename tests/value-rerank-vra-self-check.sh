#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
core="${MEMTHENA_CORE_BIN:-$repo_root/bin/memthena-core}"
[ -x "$core" ] || core="$repo_root/core/target/release/memthena-core"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'value-rerank-vra self-check: %s\n' "$*" >&2; exit 1; }

vault="$fixture/vault"
work="$fixture/work"
mkdir -p "$vault" "$work"
git -C "$work" init -q
pid="$($cli --root "$vault" project ensure "$work" --id proj_vam | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

# Two records with close lexical relevance; B will get strong positive trajectory utility, A gets negative
for g in a b; do
  printf -- '---\ntype: Claim\ntitle: Deploy guide %s\nstatus: stable\ngenerated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}\nbrain_project_id: proj_vam\nbrain_review_state: approved\nbrain_schema_version: 3\n---\n# Deploy guide %s\n\nDeploy guide %s checklist.\n' "$g" "$g" "$g" >"$pdir/okf/claims/guide-$g.md"
done
rate() { # name record usefulness hour
  printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$2" >"$pdir/context-packs/pack-$1.md"
  printf -- '---\ntype: RetrievalFeedback\nbrain_project_id: proj_vam\nbrain_pack_ref: context-packs/pack-%s.md\nbrain_usefulness: %s\nbrain_recorded_at: "2026-12-20T%s:00:00Z"\nbrain_schema_version: 3\n---\n' "$1" "$3" "$4" >"$pdir/feedback/fb-$1.md"
}

ranked="$fixture/ranked.tsv"
printf 'okf/claims/guide-a.md\t1.000000\tClaim\tcurrent\tstable\tunverified\n' >"$ranked"
printf 'okf/claims/guide-b.md\t0.920000\tClaim\tcurrent\tstable\tunverified\n' >>"$ranked"

# 1. Zero feedback -> VRA unreliable -> strictly neutral (exact byte-for-byte identity)
out_empty="$("$core" value-rerank --project-dir "$pdir" --ranked "$ranked")"
[ "$out_empty" = "$(cat "$ranked")" ] || fail "VRA was not neutral with zero feedback"

# 2. Only 3 feedback files (< min_samples=5) -> VRA unreliable -> strictly neutral
mkdir -p "$pdir/feedback" "$pdir/context-packs"
for i in 1 2 3; do rate "$i" b useful "0$i"; done
out_low="$("$core" value-rerank --project-dir "$pdir" --ranked "$ranked")"
[ "$out_low" = "$(cat "$ranked")" ] || fail "VRA was not neutral below min_samples=5"

# 3. Six samples across six packs: guide-b useful, guide-a not-useful -> guide-b promoted.
for i in 4 5 6; do rate "$i" b useful "0$i"; done
for i in 1 2 3 4 5; do rate "a-$i" a not-useful "1$i"; done

out_rel="$("$core" value-rerank --project-dir "$pdir" --ranked "$ranked")"
top="$(printf '%s\n' "$out_rel" | head -n 1 | cut -f1)"
[ "$top" = "okf/claims/guide-b.md" ] || fail "VRA did not promote proven high-utility guide-b: $out_rel"

# 4. End-to-end CLI search with MEMTHENA_VALUE_RERANK=1 vs 0
MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null
s_off="$(MEMTHENA_EMBED=0 MEMTHENA_VALUE_RERANK=0 $cli --root "$vault" search "$pid" "deploy guide checklist")"
s_on="$(MEMTHENA_EMBED=0 MEMTHENA_VALUE_RERANK=1 $cli --root "$vault" search "$pid" "deploy guide checklist")"
[ -n "$s_off" ] && [ "$s_off" != "$s_on" ] || fail "CLI search did not rerank"

# 5. The distinct-pack threshold counts packs, not feedback files: six feedback
#    files that all rate one pack are one pack, so VRA stays neutral.
rp_vault="$fixture/repeat-vault"; mkdir -p "$rp_vault/feedback" "$rp_vault/context-packs" "$rp_vault/okf/claims"
for g in a b; do
  printf -- '---\ntype: Claim\ntitle: Deploy guide %s\nstatus: stable\nbrain_review_state: approved\nbrain_schema_version: 3\n---\n# Deploy guide %s\n\nDeploy guide %s checklist.\n' "$g" "$g" "$g" >"$rp_vault/okf/claims/guide-$g.md"
  u=useful; [ "$g" = a ] && u=not-useful
  printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$g" >"$rp_vault/context-packs/pack-$g.md"
  for i in 1 2 3 4 5 6; do
    printf -- '---\ntype: RetrievalFeedback\nbrain_pack_ref: context-packs/pack-%s.md\nbrain_usefulness: %s\nbrain_schema_version: 3\n---\n' "$g" "$u" >"$rp_vault/feedback/fb-$g-$i.md"
  done
done
out_repeat="$("$core" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$out_repeat" = "$(cat "$ranked")" ] || fail "repeated feedback on one pack passed the distinct-pack threshold: $out_repeat"
# Same packs named with a ./ prefix are still the same packs.
for x in "$rp_vault"/feedback/fb-*-{1,2,3}.md; do sed -i.bak 's#brain_pack_ref: context-packs/#brain_pack_ref: ./context-packs/#' "$x"; rm -f "$x.bak"; done
out_repeat="$("$core" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$out_repeat" = "$(cat "$ranked")" ] || fail "./ prefix made one pack count as two: $out_repeat"
# Other spellings of the same path (doubled slash, /./ segment, trailing slash)
# are still the same pack.
for sp in 'context-packs//:1' 'context-packs/./:2' './context-packs/:3'; do
  sed -i.bak "s#^brain_pack_ref: .*context-packs/\(.*\)\$#brain_pack_ref: ${sp%:*}\1#" "$rp_vault"/feedback/fb-*-"${sp#*:}".md
  rm -f "$rp_vault"/feedback/*.bak
done
sed -i.bak 's#^brain_pack_ref: \(.*pack-b\.md\)$#brain_pack_ref: \1/#' "$rp_vault"/feedback/fb-b-2.md; rm -f "$rp_vault/feedback/fb-b-2.md.bak"
out_repeat="$("$core" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$out_repeat" = "$(cat "$ranked")" ] || fail "other spellings (//, /./, trailing slash) made one pack count as several: $out_repeat"
# Six distinct packs spelled with redundant separators still count as six.
for g in a b; do
  for i in 1 2 3 4 5 6; do
    printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$g" >"$rp_vault/context-packs/pack-$g-$i.md"
    printf -- '---\ntype: RetrievalFeedback\nbrain_pack_ref: context-packs//pack-%s-%s.md\nbrain_usefulness: %s\nbrain_schema_version: 3\n---\n' "$g" "$i" "$([ "$g" = a ] && echo not-useful || echo useful)" >"$rp_vault/feedback/fb-$g-$i.md"
  done
done
out_distinct="$("$core" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$(printf '%s\n' "$out_distinct" | head -n 1 | cut -f1)" = "okf/claims/guide-b.md" ] || fail "six distinct packs with // spelling did not pass the distinct-pack threshold: $out_distinct"

# 6. Non-numeric MEMTHENA_VRA_MIN_SAMPLES: CLI search exits 0, prints no stderr
#    noise, and falls back to 5 like Python (reranks here, where 5 is met).
vr_vault="$fixture/cli-vault"; vr_work="$fixture/cli-work"
mkdir -p "$vr_vault" "$vr_work"; git -C "$vr_work" init -q
vr_pid="$($cli --root "$vr_vault" project ensure "$vr_work" --id proj_vam_cli | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
vr_dir="$vr_vault/projects/$vr_pid"; mkdir -p "$vr_dir/feedback" "$vr_dir/context-packs"
for g in a b; do
  printf -- '---\ntype: Claim\ntitle: Deploy guide %s\nstatus: stable\nbrain_project_id: %s\nbrain_review_state: approved\nbrain_schema_version: 3\n---\n# Deploy guide %s\n\nDeploy guide %s checklist.\n' "$g" "$vr_pid" "$g" "$g" >"$vr_dir/okf/claims/guide-$g.md"
  u=useful; [ "$g" = a ] && u=not-useful
  for i in 1 2 3 4 5; do
    printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$g" >"$vr_dir/context-packs/pack-$g-$i.md"
    printf -- '---\ntype: RetrievalFeedback\nbrain_pack_ref: context-packs/pack-%s-%s.md\nbrain_usefulness: %s\nbrain_schema_version: 3\n---\n' "$g" "$i" "$u" >"$vr_dir/feedback/fb-$g-$i.md"
  done
done
MEMTHENA_EMBED=0 "$cli" --root "$vr_vault" index build "$vr_pid" >/dev/null
vr_off="$(MEMTHENA_EMBED=0 MEMTHENA_VALUE_RERANK=0 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist")"
vr_default="$(MEMTHENA_EMBED=0 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist")"
[ "$vr_default" != "$vr_off" ] || fail "fixture: default VRA should rerank with 5 samples across 5 packs"
for bad in abc 5x ''; do
  vr_bad="$(MEMTHENA_EMBED=0 MEMTHENA_VRA_MIN_SAMPLES="$bad" "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist" 2>"$fixture/vr.err")" || fail "search failed with MEMTHENA_VRA_MIN_SAMPLES='$bad'"
  [ ! -s "$fixture/vr.err" ] || fail "MEMTHENA_VRA_MIN_SAMPLES='$bad' wrote stderr: $(cat "$fixture/vr.err")"
  [ "$vr_bad" = "$vr_default" ] || fail "MEMTHENA_VRA_MIN_SAMPLES='$bad' did not fall back to 5"
done
vr_octal="$(MEMTHENA_EMBED=0 MEMTHENA_VRA_MIN_SAMPLES=08 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist" 2>"$fixture/vr.err")" || fail "search failed with MEMTHENA_VRA_MIN_SAMPLES=08"
[ ! -s "$fixture/vr.err" ] || fail "MEMTHENA_VRA_MIN_SAMPLES=08 wrote stderr: $(cat "$fixture/vr.err")"
[ "$vr_octal" = "$vr_off" ] || fail "MEMTHENA_VRA_MIN_SAMPLES=08 was not read as 8"

# The explicit lexical snapshot path ranks the same way.
[ "$(MEMTHENA_EMBED=0 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist" --strategy lexical)" = "$vr_default" ] || fail "--strategy lexical skipped value rerank"

# The early lexical dispatch is skipped only when the lookup-service socket exists.
# Force that socket absent, and keep the index cache, so the snapshot exit is the one under test.
vr_lex_nosock="$(MEMTHENA_EMBED=0 MEMTHENA_SERVICE_SOCKET="$fixture/no-such-service.sock" "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist" --strategy lexical)"
[ "$vr_lex_nosock" = "$vr_default" ] || fail "--strategy lexical skipped value rerank with lookup-service socket absent"

# 7. Hidden or malformed ranking inputs cannot affect a non-owner reader.
MEMTHENA_EMBED=0 MEMTHENA_OWNER_PRINCIPAL=owner MEMTHENA_SERVICE_SOCKET=/dev/null/none \
python3 - "$cli" "$core" "$fixture" "$vr_vault" "$vr_pid" "$vr_work" <<'PY' || fail "principal isolation regression"
import os, sys, json, subprocess, shutil
from pathlib import Path
cli, core, fixture, vault, pid, work = sys.argv[1:]
d=Path(vault)/"projects"/pid
def run(args, inp=None, env=None, ok=True):
    p=subprocess.run(args,input=inp,text=True,capture_output=True,env={**os.environ,**(env or {})})
    assert not ok or p.returncode==0,(args,p.returncode,p.stdout,p.stderr)
    return p
def c(*args,**kw): return run([cli,"--root",vault,*args],**kw)
def doc(path,fields,body=""):
    Path(path).write_text("---\n"+"".join(f"{k}: {v}\n" for k,v in fields.items() if v is not None)+"---\n"+body)
def add(fb={},pack={},hidden=False):
    for sub in ("feedback","context-packs"):
        shutil.rmtree(d/sub); (d/sub).mkdir()
    (d/"audit/retrieval-receipts.jsonl").unlink(missing_ok=True)
    if fb is None: return
    for g in ("a","b"):
        for i in range(9):
            n=f"{g}-{i}"
            refs=f"Expansion: <code>okf/claims/guide-{g}.md</code>\n"
            doc(d/f"context-packs/{n}.md",dict(type="ContextPack",**{"brain_principal":"reader",**pack}),refs)
            doc(d/f"feedback/{n}.md",dict(type="RetrievalFeedback",brain_pack_ref=f"context-packs/{n}.md",brain_usefulness="useful" if g=="b" else "not-useful",**{"brain_principal":"reader",**fb}))
def search(who="reader",*extra,**kw):
    return c("search",pid,"deploy guide checklist","--strategy","lexical","--principal",who,*extra,**kw)
def mcp():
    req=[dict(jsonrpc="2.0",id=0,method="initialize",params=dict(protocolVersion="2025-06-18"))]
    for i,name in enumerate(("brain_search","brain_recall"),1):
        args=dict(project_id=pid,source_root=work,query="deploy guide checklist",principal="reader")
        req.append(dict(jsonrpc="2.0",id=i,method="tools/call",params=dict(name=name,arguments=args)))
    out=c("mcp","serve",inp="".join(json.dumps(x)+"\n" for x in req)).stdout
    res=[m["result"] for m in map(json.loads,out.splitlines()) if m.get("id") in (1,2)]
    assert len(res)==2 and not any(x["isError"] for x in res),res
    return [res[0]["content"],[(r.get("path"),r.get("score")) for r in json.loads(res[1]["content"][0]["text"])["results"]]]
add(None); base=search().stdout; boost=search("reader","--usage-boost").stdout; mb=mcp()
assert base.splitlines()[1].split("\t")[0]=="okf/claims/guide-a.md",base
cases=[(dict(brain_owner_only="true"),{}),(dict(brain_principal="other-team"),{}),(dict(brain_share_scope="bogus"),{}),({},dict(brain_owner_only="true")),({},dict(brain_audience="[]")),({},dict(brain_principal="{invalid"))]
for fb,pack in cases:
    add(fb,pack)
    (d/"audit").mkdir(exist_ok=True)
    (d/"audit/retrieval-receipts.jsonl").write_text(json.dumps(dict(principal="owner",selected=["okf/claims/guide-b.md"]))+"\n")
    got=search().stdout
    assert got==base,(fb,pack,base,got)
    assert search("reader","--usage-boost").stdout==boost,(fb,pack,"usage boost changed")
    assert mcp()==mb,(fb,pack,"MCP changed")
add(dict(brain_owner_only="true",brain_principal="owner"),dict(brain_principal="owner"))
assert search("owner").stdout.splitlines()[1].split("\t")[0]=="okf/claims/guide-b.md"
add()
assert search().stdout.splitlines()[1].split("\t")[0]=="okf/claims/guide-b.md"
assert mcp()!=mb
# A hidden record inside the reader's own history carries no signal.
doc(d/"okf/claims/hidden.md",dict(type="Claim",brain_owner_only="true"))
for f in (d/"context-packs").iterdir(): f.write_text(f.read_text().replace("guide-b.md","hidden.md"))
ranked=Path(fixture)/"principal-ranked"
ranked.write_text("okf/claims/hidden.md\t2.0\n")
assert run([core,"value-rerank","--project-dir",str(d),"--principal","reader","--ranked",str(ranked)]).stdout==ranked.read_text()
w=Path(fixture)/"missing-rerank"
for code in (64,65):
    w.write_text('#!/usr/bin/env bash\nif [ "$1" = value-rerank ]; then exit '+str(code)+'; fi\nexec "'+core+'" "$@"\n'); w.chmod(0o755)
    p=search("reader",ok=False,env=dict(MEMTHENA_CORE_BIN=str(w)))
    assert p.returncode and "okf/claims/" not in p.stdout and "value-rerank failed" in p.stderr,(code,p)
print("principal isolation and fail-closed checks passed")

# 8. Rerank keeps exactly what search admits (expected sets are base behaviour).
off=dict(MEMTHENA_VALUE_RERANK="0")
add(None)
claim=dict(type="Claim",status="stable",brain_project_id=pid,brain_review_state="approved",brain_schema_version="3")
expect={"public":(1,1),"internal":(1,1),"private":(1,0),"restricted":(0,0)}
for s in expect: doc(d/f"okf/claims/s-{s}.md",dict(claim,title=f"Quartz {s}",brain_sensitivity=s),"Quartz ledger.\n")
doc(d/"okf/claims/s-odd.md",dict(claim,title="Quartz odd",sensitivity="normal",brain_owner_only="n"),"Quartz ledger.\n")
c("project","topic","add",pid,"Quartz ledger topic","--id","topic_pub","--sensitivity","public")
for i,who in enumerate(("","reader")):
    q=("search",pid,"quartz ledger","--principal",who)
    before=c(*q,env=off).stdout
    for s,want in expect.items(): assert (f"s-{s}.md" in before)==bool(want[i]),(who,s,before)
    assert "topic_pub.md" in before and "s-odd.md" in before,before
    assert c(*q).stdout==before and c(*q,"--usage-boost").stdout==before,(who,before)

# 9. Real pack build and feedback record output; "none" is unattributed owner history.
one=dict(MEMTHENA_VRA_MIN_SAMPLES="1",MEMTHENA_VRA_MIN_PACKS="1")
def moved(who,flag=()):
    q=("search",pid,"deploy guide checklist","--principal",who)
    return c(*q,*flag,env=one).stdout!=c(*q,env=off).stdout
def receipts(who): return json.loads(run([core,"usage","--project-dir",str(d),"--principal",who,"--json"]).stdout)["receipts"]
for author,allowed in (("",{"","owner"}),("none",{"","owner"}),("owner",{"","owner"}),("reader",{"","reader"})):
    add(None)
    out=c("pack","build",pid,"--task","deploy guide checklist","--budget-tokens","2000","--principal",author).stdout
    pack=out.split("file=")[1].split()[0]
    c("feedback","record",pid,"--pack",str(Path(pack).relative_to(d)),"--usefulness","useful","--used","okf/claims/guide-b.md","--principal",author)
    search(author,"--receipt")
    for who in ("","owner","reader","none"):
        assert moved(who)==(who in allowed) and moved(who,("--usage-boost",))==(who in allowed),(author,who)
        assert receipts(who)==int(who in allowed),(author,who)
assert c("search",pid,"deploy guide checklist","--usage-boost",env=dict(one,MEMTHENA_STRICT_PRINCIPAL="1")).stdout==c("search",pid,"deploy guide checklist",env=dict(off,MEMTHENA_STRICT_PRINCIPAL="1")).stdout
for padded in ("  "," owner","reader "):
    for args in (("search",pid,"deploy"),("pack","build",pid,"--task","deploy"),("feedback","record",pid)):
        p=c(*args,"--principal",padded,ok=False)
        assert p.returncode and "whitespace" in p.stderr,(args,padded,p)
add(dict(brain_principal="owner"),dict(brain_principal="owner"))
ranked.write_text("okf/claims/guide-b.md\t1.0\n")
for padded in ("  "," owner"):
    assert run([core,"value-rerank","--project-dir",str(d),"--principal",padded,"--ranked",str(ranked)]).stdout==ranked.read_text()
print("sensitivity and principal sentinel checks passed")
PY
