#!/usr/bin/env python3
"""Ratchet on code that swallows errors. Counts may go down, never up.

Counted per tracked file (docs, fixtures, the frozen tests/oracle copy and the bin/llm-brain copy excluded):
  or-true     `|| true`
  devnull     `2>/dev/null`
  probe-chain a line with two or more `2>/dev/null`, the shape of the lock_mtime
              bug fixed in 0a06ea6 (`stat -f ... 2>/dev/null || stat -c ... 2>/dev/null`)
  except-pass an `except ...:` whose whole body is `pass`

To ignore a failure on purpose, call `best_effort CMD ARGS` in shell or
`with okf.best_effort(OSError):` in Python.

  python3 scripts/silent-error-ratchet.py --check [--baseline FILE]
  python3 scripts/silent-error-ratchet.py --update     lower the committed baseline
  python3 scripts/silent-error-ratchet.py --counts     print current counts
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "tests" / "baselines" / "silent-errors.tsv"
SKIP = re.compile(r"(^|/)(fixtures/|dist/|oracle/)|\.(md|json|jsonl|svg|png|bin|onnx|lock)$|^bin/llm-brain$|^scripts/silent-error-ratchet\.py$|^tests/silent-error-ratchet-self-check\.sh$|^tests/baselines/")
EXCEPT_LINE = re.compile(r"^\s*except\b[^:]*:\s*(pass)?\s*(#.*)?$")


def count_text(text: str) -> dict[str, int]:
    lines = text.split("\n")
    counts = {"or-true": 0, "devnull": 0, "probe-chain": 0, "except-pass": 0}
    for i, line in enumerate(lines):
        counts["or-true"] += line.count("|| true")
        n = line.count("2>/dev/null")
        counts["devnull"] += n
        counts["probe-chain"] += n >= 2
        m = EXCEPT_LINE.match(line)
        if m and (m.group(1) or (i + 1 < len(lines) and lines[i + 1].strip() == "pass")):
            counts["except-pass"] += 1
    return counts


def count_tree(read) -> dict[tuple[str, str], int]:
    out: dict[tuple[str, str], int] = {}
    for path in tracked():
        if SKIP.search(path):
            continue
        try:
            text = read(path)
        except (OSError, UnicodeDecodeError):
            continue
        for kind, n in count_text(text).items():
            if n:
                out[(path, kind)] = n
    return out


def tracked() -> list[str]:
    return subprocess.run(["git", "-C", str(ROOT), "ls-files"], check=True, capture_output=True, text=True).stdout.split()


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
        BASELINE.write_text("# file, kind, count. Regenerate with: python3 scripts/silent-error-ratchet.py --update\n" + "\n".join(rows) + "\n", encoding="utf-8")
        return 0
    baseline_path = BASELINE
    if argv[:1] == ["--check"] and argv[1:2] == ["--baseline"]:
        baseline_path = Path(argv[2])
    elif argv != ["--check"]:
        print(__doc__, file=sys.stderr)
        return 64
    baseline = read_baseline(baseline_path)
    over = [(f, k, baseline.get((f, k), 0), n) for (f, k), n in sorted(current.items()) if n > baseline.get((f, k), 0)]
    for file, kind, was, now in over:
        print(f"silent-error ratchet: {file}: {kind} went {was} -> {now}", file=sys.stderr)
    if over:
        print("Swallowing an error on purpose: use `best_effort CMD ARGS` (bin/memthena) or "
              "`with okf.best_effort(OSError):` (lib/okf.py). Otherwise handle the failure. "
              "Never chain probes with 2>/dev/null ||: capture each result and validate it, as file_mtime does.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
