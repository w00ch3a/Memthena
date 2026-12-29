#!/usr/bin/env bash
# Differential check: v0.19/#21 Python visibility vs memthena-core.
# Synthetic files only. Deliberate fail-closed differences are listed in
# tests/fixtures/core-fail-closed.txt.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/bin/memthena-core"
[ -x "$core" ] || core="$repo_root/core/target/release/memthena-core"
fail() { printf 'core differential self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$core" ] || fail "memthena-core is not built"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-core-diff.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
corpus="$repo_root/tests/fixtures/frontmatter-fuzz"
[ -d "$corpus" ] || fail "missing fuzz corpus $corpus"
shapes="$repo_root/tests/fixtures/visibility-shapes"
[ -d "$shapes" ] || fail "missing visibility shapes $shapes"

python3 - "$repo_root" "$core" "$corpus" "$fixture" <<'PY'
import os, subprocess, sys
from pathlib import Path

root, core, corpus, fixture = sys.argv[1:]
shapes = Path(root) / "tests/fixtures/visibility-shapes"
# The shipped reader is migrating to memthena-core. Compare against the
# frozen pre-migration copy, not the live library.
sys.path.insert(0, str(Path(root) / "tests" / "oracle" / "lib"))
import memory_lineage

listed = set()
fail_closed = Path(root) / "tests/fixtures/core-fail-closed.txt"
if fail_closed.exists():
    listed = {line.strip() for line in fail_closed.read_text().splitlines() if line.strip() and not line.startswith("#")}

principals = ["", "alice", "bob", "owner"]
mismatches = []
checked = 0
paths = sorted(Path(corpus).glob("*.md")) + sorted(shapes.glob("*.md"))
for path in paths:
    for principal in principals:
        os.environ["MEMTHENA_STRICT_PRINCIPAL"] = "0"
        os.environ.pop("MEMTHENA_OWNER_PRINCIPAL", None)
        try:
            old = bool(memory_lineage._principal_visible_file(path, principal))
        except Exception:
            old = False
        proc = subprocess.run(
            [core, "visible", "--principal", principal, str(path)],
            capture_output=True, text=True, check=False,
        )
        line = proc.stdout.strip().splitlines()[-1] if proc.stdout.strip() else ""
        new = line.endswith("\t1")
        checked += 1
        if old != new:
            key = f"{path.name}|{principal or '-'}|old={int(old)}|new={int(new)}"
            if path.name in listed or key in listed:
                continue
            mismatches.append(key)

print(f"checked={checked} mismatches={len(mismatches)}")
if mismatches:
    print("\n".join(mismatches[:40]))
    sys.exit(1)
PY
printf 'core differential self-check passed\n'
