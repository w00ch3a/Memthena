#!/usr/bin/env bash
# The shared test helpers live only in tests/lib/self-check-helpers.sh.
# A test that defines one of them again, under any name, fails here; source
# that file instead. Helpers that only share a name but do something else (for
# example the workspace-scoped b(), or rec() with another signature) pass.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
export shared=tests/lib/self-check-helpers.sh
die() { printf 'test-helpers self-check: %s\n' "$*" >&2; exit 1; }
[ -f "$shared" ] || die "missing $shared"

# name|text found in the shared helper's body. "; cmd ;" must be a whole statement.
export rules='
b|; "$cli" --root "$vault" "$@" ;
rec|"brain_project_id: $pid" "brain_claim_id: $1"
episode|ingest-source "$pid"
cand|brain_provider_id: memthena-extractor
submit|fail "submit failed: $out"
rec_for|grep -rlF -- "$1" "$pdir/okf/claims"
remove_test_fixture|; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture" ;
contains|grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"
not_contains|! grep -Fq -- "$2" <<<"$1" || fail "unexpected: $2"
pe_prefix|comment) printf # note\n
pe_capture|prefixed-comment:comment:bob:COMMENTWORD
pe_reset|rm -rf "$pe_vault" "$fixture/pe-cache"
pe_expect|bridge recall --source-root "$pe_ws" --project-id proj_pe
'
for n in $(printf '%s\n' "$rules" | cut -d'|' -f1); do
  grep -qE "^$n\(\)" "$shared" || die "$shared no longer defines $n()"
done

# One listing rule in and out of git: every *.sh under tests, following symlinks.
# Quotes, comments and heredocs are blanked to find each definition, wherever
# it sits, and the } or ) that closes it. An unclosed body runs to the end.
python3 - <<'PY' || die "shared test helpers redefined or tests unreadable; delete the copy and source $shared"
import os, re, sys

def norm(s, sep=""):
    s = re.sub(r"\$\{(\w+)\}", r"$\1", re.sub(r"\\\n|[\"']", "", s))
    s = s.replace("[[", "[").replace("]]", "]").replace("==", "=")
    return re.sub(r"\s", "", re.sub(r"\s*[;\n][\s;]*", sep, s))

def blank(t): return re.sub(r"[^\n]", " ", t)
rules = [(n, norm(s, ";")) for n, s in (r.split("|", 1) for r in os.environ["rules"].splitlines() if r)]
tok = re.compile(r"""\\.|\$'(?:\\.|[^'\\])*'|'[^']*'|"|(?<![^\s;&|(])#[^\n]*|(?<!<)<<(?!<)-?[ \t]*['"\\]?([A-Za-z_][\w.-]*)['"]?|[()\n]""", re.S)
dq = re.compile(r'(?:\\.|[^"\\$]|\$(?!\())*("?)(?:\$\()?', re.S)
defn = re.compile(r"(?<![\w$.:-])(?:function\s+([\w.:-]+)(?:\s*\(\s*\))?|([\w.:-]+)\s*\(\s*\))\s*([{(])")

def scan(src):
    code, text, i, docs, stack = list(src), list(src), 0, [], []
    while i < len(src):
        if stack and stack[-1] == '"':
            m = dq.match(src, i)
            code[i:m.end()] = blank(m[0])
            if m[1]: stack.pop()
            else: stack.append(0)
            i = m.end()
            continue
        m = tok.search(src, i)
        if not m: break
        t, i = m[0], m.end()
        if t == "\n":
            for d in docs:
                e = re.compile(r"^\t*" + re.escape(d) + r"$", re.M).search(src, i)
                if e: code[i:e.end()] = blank(src[i:e.end()]); i = e.end()
            docs = []
        elif t in "()":
            if stack and t == ")" and not stack[-1]: stack.pop()
            elif stack: stack[-1] += 1 if t == "(" else -1
        else:
            if t == '"': stack.append('"')
            if m[1]: docs.append(m[1])
            code[m.start():i] = blank(t)
            if t[0] == "#": text[m.start():i] = blank(t)
    return "".join(code), "".join(text)

def unreadable(e): raise e
bad = []
files = sorted(os.path.join(r, n) for r, _, ns in os.walk("tests", onerror=unreadable, followlinks=True) for n in ns)
for f in (f for f in files if f.endswith(".sh") and f != os.environ["shared"] and os.path.isfile(f)):
    code, text = scan(open(f, encoding="utf-8", errors="replace").read())
    for d in defn.finditer(code):
        depth, end = 1, len(code)
        for b in re.compile(r"[{}]" if d[3] == "{" else r"[()]").finditer(code, d.end()):
            depth += 1 if b[0] == d[3] else -1
            if not depth: end = b.start(); break
        stmts = ";" + norm(text[d.end():end], ";").strip(";") + ";"
        flat = stmts.replace(";", "")
        bad += [f"  {f} defines {d[1] or d[2]}(), a copy of the shared {n}()" for n, s in rules if s in (stmts if s[0] == ";" else flat)]
if bad: sys.exit("\n".join(bad))
PY
printf 'test-helpers self-check passed\n'
