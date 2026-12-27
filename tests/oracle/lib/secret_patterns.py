#!/usr/bin/env python3
"""The one secret detector. Edit it here, then run scripts/sync-secret-patterns.py.

review_policy and memthena_s1 import it. bin/memthena, lib/okf.py and
lib/replication.py get generated blocks instead, because releases before 0.15
upgrade by installing only bin + okf.py + replication.py, and search must keep
working in that tree. tests/secret-patterns-self-check.sh fails on a stale
block or on any hand-written copy.

Line based, like `grep -Ei`: whitespace never crosses a newline. Key-prefix
detectors match only at a token start, never inside a hyphenated word.
"""

from __future__ import annotations

import re

_TOKEN_START = {"py": "(?<![A-Za-z0-9_])", "ere": "(^|[^A-Za-z0-9_])", "py_multiline": "(?<![A-Za-z0-9_])"}
_SPACE = {"py": r"[ \t\r\f\v]", "ere": "[[:space:]]", "py_multiline": r"\s"}

# name, pattern ("WS" is a whitespace class), token-start anchor, re flags for the named detector
_DETECTORS = (
    ("private-key", "-----BEGIN [A-Z ]*PRIVATE KEY-----", False, 0),
    ("openai-key", "sk-(proj-)?[A-Za-z0-9_-]{16,}", True, 0),
    ("aws-key", "AKIA[0-9A-Z]{16}", True, 0),
    ("github-token", "gh[pousr]_[A-Za-z0-9_]{20,}", True, 0),
    ("slack-token", "xox[baprs]-[A-Za-z0-9-]{10,}", True, 0),
    ("assignment", '(api[_-]?key|secret|password|token)WS*[:=]WS*"?[A-Za-z0-9_./+=-]{16,}', False, re.I),
)


def _render(dialect: str, pattern: str, anchored: bool) -> str:
    return (_TOKEN_START[dialect] if anchored else "") + pattern.replace("WS", _SPACE[dialect])


SECRET_SOURCE = "|".join(_render("py", p, a) for _, p, a, _ in _DETECTORS)
SECRET = re.compile(SECRET_SOURCE, re.I)
SECRET_BYTES = re.compile(SECRET_SOURCE.encode("ascii"), re.I)
# Same detectors, but a key and its value may be split across lines (for example
# "password:" then the value on the next line). replication and the batch capture
# path use this one: a secret-bearing record must never replicate or be captured
# just because its value sits on the line after the key.
SECRET_MULTILINE_SOURCE = "|".join(_render("py_multiline", p, a) for _, p, a, _ in _DETECTORS)
SECRET_MULTILINE = re.compile(SECRET_MULTILINE_SOURCE, re.I)
SECRET_ERE = "|".join(_render("ere", p, a) for _, p, a, _ in _DETECTORS)
DETECTORS = tuple((name, re.compile(_render("py", p, a), flags)) for name, p, a, flags in _DETECTORS)
# Over-blocking variant for gates where a false positive is free (System One
# never sends a match to a model): no token-start anchor, whitespace crosses lines.
SECRET_ANY_POSITION = re.compile("|".join(p.replace("WS", r"\s") for _, p, _, _ in _DETECTORS), re.I)
