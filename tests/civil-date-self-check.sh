#!/usr/bin/env bash
# civil_from_days lives only in core/src/civil.rs. It was copied into four
# core modules before; a second definition anywhere in core/src fails here.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
shared=core/src/civil.rs
fail() { printf 'civil-date self-check: %s\n' "$*" >&2; exit 1; }

[ -d core/src ] || fail 'core/src is missing'
[ -f "$shared" ] || fail "missing $shared"

# Per file: remove // and /* */ comments (strings and char literals are kept,
# so a "/*" inside one hides nothing), join all whitespace, then count every
# "fn civil_from_days", whatever qualifiers or attributes come before it.
# find -L follows symlinks; an unreadable file or directory fails the check.
scan='
import re, sys
tok = re.compile(r"""(?P<c>//[^\n]*|/\*.*?(?:\*/|\Z))|(?<!\w)[bc]?r(?P<h>#*)".*?"(?P=h)"""
                 r"""|"(?:\\.|[^"\\])*"|\x27(?:\\(?:u\{\w+\}|x..|.)|[^\\\x27\n])\x27""", re.S)
for f in sys.argv[1:]:
    src = open(f, encoding="utf-8", errors="replace").read()
    code = " ".join(tok.sub(lambda m: " " if m["c"] else m[0], src).split())
    if re.search(r"# ?\[ ?path ?=", code):
        sys.exit(f"{f}: #[path] can pull in code from outside core/src")
    sys.stdout.write(f"{f}\n" * len(re.findall(r"\bfn (?:r#)?civil_from_days\b", code)))
'
defs="$(find -L core/src -type f -name '*.rs' -exec python3 -c "$scan" {} +)" || fail "could not scan core/src"
[ "$defs" = "$shared" ] || fail "need exactly one civil_from_days(), in $shared; delete any copy and call crate::civil::civil_from_days. Found:
${defs:-(none)}"
printf 'civil-date self-check passed\n'
