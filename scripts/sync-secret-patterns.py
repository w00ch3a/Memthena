#!/usr/bin/env python3
"""Write lib/secret_patterns.py into the generated blocks that cannot import it.

  python3 scripts/sync-secret-patterns.py          rewrite the blocks
  python3 scripts/sync-secret-patterns.py --check  exit 1 if any block is stale
"""

from __future__ import annotations

import importlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "lib"))
sp = importlib.import_module("secret_patterns")

BEGIN = "# >>> generated: secret-patterns (edit lib/secret_patterns.py, then run scripts/sync-secret-patterns.py)"
END = "# <<< generated: secret-patterns"
BEGIN_RS = "// >>> generated: secret-patterns (edit lib/secret_patterns.py, then run scripts/sync-secret-patterns.py)"
END_RS = "// <<< generated: secret-patterns"


def _sh_quote(text: str) -> str:
    assert "'" not in text
    return "'" + text + "'"


BLOCKS = {
    "bin/memthena": [
        f"local pattern={_sh_quote(sp.SECRET_ERE)}",
        f"secret = re.compile({sp.SECRET_MULTILINE_SOURCE!r}, re.I)",
    ],
    "lib/okf.py": [f"SECRET_BEARING = re.compile({sp.SECRET_SOURCE.encode('ascii')!r}, re.I)"],
    "core/src/replication.rs": [
        f'const SECRET_MULTILINE_SOURCE: &str = r#"{sp.SECRET_MULTILINE_SOURCE}"#;'
    ],
    "core/src/secret_patterns.rs": [
        f'const SECRET_SOURCE: &str = r#"{sp.SECRET_SOURCE}"#;\nconst SECRET_ANY_POSITION_SOURCE: &str = r#"{sp.SECRET_ANY_POSITION.pattern}"#;',
    ],
}


def _markers(path: str) -> tuple[str, str]:
    if path.endswith(".rs"):
        return BEGIN_RS, END_RS
    return BEGIN, END


def render(path: str, text: str) -> str:
    begin, end = _markers(path)
    block_re = re.compile(r"^([ \t]*)" + re.escape(begin) + r"\n(.*?)^[ \t]*" + re.escape(end) + r"$", re.M | re.S)
    bodies = iter(BLOCKS[path])
    found = 0

    def one(match: re.Match[str]) -> str:
        nonlocal found
        found += 1
        indent = match.group(1)
        return f"{indent}{begin}\n{indent}{next(bodies)}\n{indent}{end}"

    out = block_re.sub(one, text)
    if found != len(BLOCKS[path]):
        raise SystemExit(f"sync-secret-patterns: {path} has {found} generated blocks, expected {len(BLOCKS[path])}")
    return out


def main(argv: list[str]) -> int:
    check = argv == ["--check"]
    stale = []
    for path in BLOCKS:
        file = ROOT / path
        text = file.read_text(encoding="utf-8")
        new = render(path, text)
        if new != text:
            stale.append(path)
            if not check:
                file.write_text(new, encoding="utf-8")
    if check and stale:
        print("sync-secret-patterns: stale generated block in " + ", ".join(stale)
              + "; edit lib/secret_patterns.py, then run: python3 scripts/sync-secret-patterns.py", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
