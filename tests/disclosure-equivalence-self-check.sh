#!/usr/bin/env bash
# One disclosure rule: okf.disclosed (every Python path) and
# bin/memthena principal_visible (every shell path) must give the same
# answer for every record and caller.  A seeded matrix of share scope,
# owner-only, sensitivity, principal/audience scoping and secret-bearing
# records is judged for every caller (principal, strict mode, agent identity,
# owner principal); then CLI search, the graph resolver and the fast path in
# memory_signals are checked against the same rule end to end, and the
# shell's record_disclosed adds only the restricted screen.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-disclosure.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'disclosure-equivalence: %s\n' "$*" >&2; exit 1; }
unset MEMTHENA_STRICT_PRINCIPAL MEMTHENA_OWNER_PRINCIPAL MEMTHENA_AGENT_IDENTITY MAINT_FIELDS_CACHE_DIR
export MEMTHENA_CACHE_DIR="$fixture/cache" XDG_CACHE_HOME="$fixture/xdg"
py="${MEMTHENA_OKF_PYTHON:-python3}"

vault="$fixture/vault"; src="$fixture/src"; mkdir -p "$src"
git -C "$src" init -q
"$cli" --root "$vault" project ensure "$src" --id proj_disc >/dev/null
project="$vault/projects/proj_disc"
claims="$project/okf/claims"; mkdir -p "$claims"

# Seeded matrix (plus fixed edge cases) written as approved claims.
"$py" - "$claims" <<'PY'
import itertools, random, sys
from pathlib import Path
out = Path(sys.argv[1])
dims = dict(
    share=["", "all-agents", "this-owner", "this-agent", "bogus", "This-Owner"],
    share_owner=["", "alice", "\"alice\""],
    share_agent=["", "codex", "Codex"],
    owner_only=["", "true", "false", "TRUE", "\"True\"", "' true '"],
    sens=["internal", "private"],
    principal=["", "alice", "[alice, bob]", "[\"bob\"]"],
    audience=["", "bob", "carol, alice"],
    secret=[0, 1],
)
combos = list(itertools.product(*dims.values()))
random.Random(1130).shuffle(combos)
picked = combos[:240] + [
    ("this-owner", "alice", "", "", "internal", "", "", 0),
    ("this-agent", "alice", "codex", "", "internal", "", "", 0),
    ("all-agents", "", "", "", "private", "bob", "", 0),
    ("", "", "", "true", "internal", "", "", 0),
    ("", "", "", "", "private", "", "", 0),
    ("", "", "", "", "internal", "", "", 1),
    ("", "", "", "", "internal", "bob", "", 1),
    ("", "", "", "", "internal", "", "", 0),
    ("", "alice", "", "true", "internal", "", "", 0),
    ("all-agents", "alice", "", "", "private", "", "bob", 0),
]
for n, (share, sowner, sagent, oonly, sens, principal, audience, secret) in enumerate(picked):
    lines = ["---", "type: Claim", f'title: "Disclosure probe {n:03d}"', "status: stable",
             "brain_project_id: proj_disc", f"brain_claim_id: disc{n:03d}", "brain_review_state: approved",
             "brain_schema_version: 3", f"brain_sensitivity: {sens}", f"brain_state_key: disclosure/{n:03d}"]
    for key, value in (("brain_share_scope", share), ("brain_share_owner", sowner), ("brain_share_agent", sagent),
                       ("brain_owner_only", oonly), ("brain_principal", principal), ("brain_audience", audience)):
        if value:
            lines.append(f"{key}: {value}")
    body = f"Zephyrine disclosure probe {n:03d}."
    if secret:
        body += " api_key = ABCDEFGHIJKLMNOPQRSTUV123456"
    lines += ["---", f"# Disclosure probe {n:03d}", "", body, ""]
    (out / f"disc{n:03d}.md").write_text("\n".join(lines))
PY
count="$(find "$claims" -name 'disc*.md' | wc -l | tr -d ' ')"
[ "$count" -ge 240 ] || fail "matrix not written ($count)"

# Shell verdicts, straight from the CLI's own functions.
# awk, not sed "/^fn() {/,/^}/p": bash 3.2 brace-expands {/,/^} inside "$(...)".
fn_source() { awk -v head="$1() {" 'index($0, head) == 1 { on = 1 } on { print } on && /^}/ { exit }' "$cli"; }
SCRIPT_DIR="$repo_root/bin"
for fn in core_platform core_parser_bin frontmatter_field fm_get reference_lines visibility_matches owner_only_flag share_scope_visible best_effort vault_ondisk pv_python pv_stat_owner_mode pv_root pv_dir_ok pv_rendezvous_path pv_dir_path pv_rendezvous_set pv_rendezvous_clear pv_helper_path pv_start pv_oneshot pv_owner_fallback pv_fallback pv_pid_alive pv_drop principal_visible secret_scan_file; do
  eval "$(fn_source "$fn")"
  declare -F "$fn" >/dev/null || fail "missing shell function $fn"
done
contexts="$fixture/contexts.tsv"; : >"$contexts"
for who in - alice bob; do for strict in 0 1; do for agent in - codex; do for owner in - alice; do
  printf '%s\t%s\t%s\t%s\n' "$who" "$strict" "$agent" "$owner" >>"$contexts"
done; done; done; done
shell_out="$fixture/shell.tsv"; : >"$shell_out"
while IFS=$'\t' read -r who strict agent owner; do
  w="${who#-}"; a="${agent#-}"; o="${owner#-}"
  for file in "$claims"/disc*.md; do
    if MEMTHENA_STRICT_PRINCIPAL="$strict" MEMTHENA_AGENT_IDENTITY="$a" MEMTHENA_OWNER_PRINCIPAL="$o" principal_visible "$file" "$w"; then v=1; else v=0; fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$who" "$strict" "$agent" "$owner" "${file##*/}" "$v" >>"$shell_out"
  done
done <"$contexts"

# Python verdicts: okf.disclosed, the memthena-core visibility path, and the graph
# resolver (which adds only its internal-only traversal screen).
py_out="$fixture/python.tsv"
PYTHONPATH="$repo_root/lib" "$py" - "$claims" "$contexts" "$project" >"$py_out" <<'PY'
import os, sys
from pathlib import Path
import okf, core_yaml
claims, contexts, project = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
files = sorted(claims.glob("disc*.md"))
def field_of(meta):
    def field(name):
        value = meta.get(name)
        return str(value).lower() if isinstance(value, bool) else value
    return field
def raw_field(raw):
    head = raw.split(b"\n---", 1)[0]
    values = {}
    for line in head.splitlines()[1:]:
        if b":" in line:
            k, v = line.split(b":", 1)
            v = v.strip()
            if v.startswith(b'"') and v.endswith(b'"') and len(v) >= 2:
                v = v[1:-1]
            values[k.decode()] = v.decode()
    return lambda name: values.get(name, "")
for line in contexts.read_text().splitlines():
    who, strict, agent, owner = line.split("\t")
    w = "" if who == "-" else who
    os.environ["MEMTHENA_STRICT_PRINCIPAL"] = strict
    os.environ["MEMTHENA_AGENT_IDENTITY"] = "" if agent == "-" else agent
    os.environ["MEMTHENA_OWNER_PRINCIPAL"] = "" if owner == "-" else owner
    resolver = okf.LifecycleResolver(project, w)
    for f in files:
        raw = f.read_bytes()
        verdict = okf.disclosed(raw_field(raw), w, secret=okf.secret_bearing(raw), strict=strict == "1")
        owner = os.environ.get("MEMTHENA_OWNER_PRINCIPAL", "")
        agent_id = os.environ.get("MEMTHENA_AGENT_IDENTITY", "")
        fast = core_yaml.visible_file(str(f), w, strict == "1", owner, agent_id)
        graph = resolver.visible(f, strict_principal=False)
        internal = b"brain_sensitivity: internal" in raw
        graph_ok = graph == (verdict and internal)
        print("\t".join([who, strict, agent, owner, f.name, "1" if verdict else "0", "1" if fast else "0", "1" if graph_ok else "0"]))
PY
paste <(cut -f1-6 "$shell_out") <(cut -f6- "$py_out") >"$fixture/joined.tsv"
mism="$(awk -F '\t' '$6 != $7 || $7 != $8 || $9 != 1' "$fixture/joined.tsv" | wc -l | tr -d ' ')"
if [ "$mism" != 0 ]; then
  awk -F '\t' '$6 != $7 || $7 != $8 || $9 != 1' "$fixture/joined.tsv" | head -20 >&2
  fail "$mism shell/python disclosure disagreements"
fi
rows="$(wc -l <"$fixture/joined.tsv" | tr -d ' ')"
shown="$(awk -F '\t' '$6 == 1' "$fixture/joined.tsv" | wc -l | tr -d ' ')"
[ "$shown" -gt 0 ] && [ "$shown" -lt "$rows" ] || fail "degenerate matrix (shown=$shown of $rows)"

# End to end: CLI search returns exactly the records the rule discloses.
for who in - alice bob; do for strict in 0 1; do
  w="${who#-}"; args=(); [ -z "$w" ] || args=(--principal "$w")
  got="$(MEMTHENA_STRICT_PRINCIPAL="$strict" "$cli" --root "$vault" search proj_disc Zephyrine --limit 1000 --strategy lexical ${args[@]+"${args[@]}"} | awk -F '\t' 'NR > 1 && $1 ~ /disc[0-9]+\.md$/ { sub(/.*\//, "", $1); print $1 }' | LC_ALL=C sort)"
  want="$(awk -F '\t' -v w="$who" -v s="$strict" '$1 == w && $2 == s && $3 == "-" && $4 == "-" && $6 == 1 { print $5 }' "$fixture/joined.tsv" | LC_ALL=C sort)"
  [ "$got" = "$want" ] || { diff <(printf '%s\n' "$want") <(printf '%s\n' "$got") >&2 || true; fail "search disclosure differs for principal=$who strict=$strict"; }
done; done
printf 'disclosure-equivalence-self-check=ok records=%s verdicts=%s shown=%s\n' "$count" "$rows" "$shown"
