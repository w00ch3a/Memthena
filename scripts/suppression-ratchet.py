#!/usr/bin/env python3
"""Ratchet on lint suppressions: noqa, type: ignore, shellcheck disable.

Counts may go down, never up. The linters run in scripts/lint-gate.sh, which also
fails when a suppression no longer suppresses anything. A new suppression needs
the baseline raised in the same change, which a reviewer will see.

  python3 scripts/suppression-ratchet.py --check [--baseline FILE]
  python3 scripts/suppression-ratchet.py --update
  python3 scripts/suppression-ratchet.py --counts
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "tests" / "baselines" / "suppressions.tsv"
SKIP = re.compile(r"(^|/)(fixtures/|dist/|oracle/)|\.(md|json|jsonl|svg|png|bin|onnx|lock|toml|ini|txt)$|^bin/llm-brain$|^scripts/suppression-ratchet\.py$|^scripts/lint-gate\.sh$|^tests/suppression-ratchet|^tests/baselines/")
KINDS = {
    "noqa": re.compile(r"#\s*noqa\b"),
    "type-ignore": re.compile(r"#\s*type:\s*ignore\b"),
    "shellcheck-disable": re.compile(r"#\s*shellcheck\s+disable="),
}


def count_tree(read) -> dict[tuple[str, str], int]:
    out: dict[tuple[str, str], int] = {}
    files = subprocess.run(["git", "-C", str(ROOT), "ls-files"], check=True, capture_output=True, text=True).stdout.split()
    for path in files:
        if SKIP.search(path):
            continue
        try:
            text = read(path)
        except (OSError, UnicodeDecodeError):
            continue
        for kind, rx in KINDS.items():
            n = len(rx.findall(text))
            if n:
                out[(path, kind)] = n
    return out


def read_baseline(path: Path) -> dict[tuple[str, str], int]:
    out = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            file, kind, n = line.split("\t")
            out[(file, kind)] = int(n)
    return out


def main(argv: list[str]) -> int:
    current = count_tree(lambda p: (ROOT / p).read_text(encoding="utf-8"))
    if argv == ["--counts"]:
        for (file, kind), n in sorted(current.items()):
            print(f"{file}\t{kind}\t{n}")
        return 0
    if argv == ["--update"]:
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        rows = [f"{file}\t{kind}\t{n}" for (file, kind), n in sorted(current.items())]
        BASELINE.write_text("# file, kind, count. Regenerate with: python3 scripts/suppression-ratchet.py --update\n" + "\n".join(rows) + "\n", encoding="utf-8")
        return 0
    path = BASELINE
    if argv[:2] == ["--check", "--baseline"] and len(argv) == 3:
        path = Path(argv[2])
    elif argv != ["--check"]:
        print(__doc__, file=sys.stderr)
        return 64
    baseline = read_baseline(path)
    over = [(f, k, baseline.get((f, k), 0), n) for (f, k), n in sorted(current.items()) if n > baseline.get((f, k), 0)]
    for file, kind, was, now in over:
        print(f"suppression ratchet: {file}: {kind} went {was} -> {now}", file=sys.stderr)
    if over:
        print("Fix the code instead of suppressing the linter. If the suppression is justified, raise the number in "
              "tests/baselines/suppressions.tsv in the same change and say why in the commit message.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
