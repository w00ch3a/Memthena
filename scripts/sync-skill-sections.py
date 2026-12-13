#!/usr/bin/env python3
"""Copy the shared memory-features block of SKILL.md into skills/llm-brain/SKILL.md.

SKILL.md is the source of truth. The skill copy is loaded on its own (plugin
and Hermes archive), so it needs the text rather than a link.

  python3 scripts/sync-skill-sections.py          rewrite the copy
  python3 scripts/sync-skill-sections.py --check  exit 1 if the copy is stale
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "SKILL.md"
TARGET = ROOT / "skills" / "llm-brain" / "SKILL.md"
BEGIN = "<!-- >>> shared: memory-features (edit in SKILL.md, then run scripts/sync-skill-sections.py) -->"
END = "<!-- <<< shared: memory-features -->"
BLOCK = re.compile(re.escape(BEGIN) + r".*?" + re.escape(END), re.S)


def block(text: str, name: str) -> str:
    found = BLOCK.findall(text)
    if len(found) != 1:
        raise SystemExit(f"sync-skill-sections: {name} has {len(found)} shared blocks, expected 1")
    return found[0]


def main(argv: list[str]) -> int:
    source = block(SOURCE.read_text(encoding="utf-8"), "SKILL.md")
    target_text = TARGET.read_text(encoding="utf-8")
    block(target_text, "skills/llm-brain/SKILL.md")
    new = BLOCK.sub(lambda _: source, target_text)
    if new == target_text:
        return 0
    if argv == ["--check"]:
        print("sync-skill-sections: skills/llm-brain/SKILL.md is stale; edit the block in SKILL.md, "
              "then run: python3 scripts/sync-skill-sections.py", file=sys.stderr)
        return 1
    TARGET.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
