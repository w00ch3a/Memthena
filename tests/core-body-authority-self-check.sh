#!/usr/bin/env bash
# The listed fixtures are the body disagreements between the retired line
# scanner and memthena-core body. Core is authoritative.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/bin/memthena-core"
fail() { printf 'core body authority self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$core" ] || fail "memthena-core is not built"
list="$repo_root/tests/fixtures/core-body-authoritative.txt"
[ -f "$list" ] || fail "difference list is missing"
python3 - "$repo_root" "$core" "$list" <<'PY'
import subprocess
import sys
from pathlib import Path

repo, core, listing = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
expected = [line.strip() for line in listing.read_text(encoding="utf-8").splitlines() if line.strip() and not line.startswith("#")]

def frontmatter_open_index(lines):
    for index, raw in enumerate(lines):
        line = raw.rstrip("\r\n")
        while True:
            before = line
            line = line.strip().strip("\ufeff\u200b\u200c\u200d\u2060")
            if line == before:
                break
        stripped = line
        if (not stripped or stripped.startswith("#") or stripped.startswith("%")
                or stripped == "..." or stripped.startswith("...#")
                or (stripped.startswith("...") and stripped[3:4] in (" ", "\t"))):
            continue
        return index if stripped.startswith("---") else None
    return None

def scanner_body(text):
    lines = text.splitlines(True)
    start = frontmatter_open_index(lines)
    if start is None:
        return text
    for index in range(start + 1, len(lines)):
        if lines[index].rstrip("\r\n") == "---":
            return "".join(lines[index + 1:])
    return text

found = []
roots = [
    repo / "tests/fixtures/frontmatter-fuzz",
    repo / "tests/fixtures/visibility-shapes",
    repo / "tests/fixtures/privacy-redteam",
]
for root in roots:
    for path in sorted(root.rglob("*.md")):
        text = path.read_bytes().decode("utf-8")
        proc = subprocess.run([core, "body", str(path)], capture_output=True)
        core_body = proc.stdout.decode("utf-8") if proc.returncode == 0 else None
        if scanner_body(text) != core_body:
            found.append(path.relative_to(repo).as_posix())
if found != expected:
    print("core body authority self-check: difference list drifted", file=sys.stderr)
    print("expected", expected, file=sys.stderr)
    print("found", found, file=sys.stderr)
    sys.exit(1)
print("core body authority self-check passed")
PY
