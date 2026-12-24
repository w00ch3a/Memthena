"""Frontmatter parse through memthena-core.

One resident core process serves every parse in this Python process, so a
vault walk does not start a parser per record. A missing binary fails closed.
"""

from __future__ import annotations

import atexit
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any


class CoreYamlError(Exception):
    pass


_PROC: subprocess.Popen[bytes] | None = None


def _binary() -> str:
    override = os.environ.get("MEMTHENA_CORE_BIN", "")
    if override:
        if os.access(override, os.X_OK):
            return override
        raise CoreYamlError("memthena-core is not executable")
    here = Path(__file__).resolve().parent
    names = ["memthena-core"]
    system = sys.platform
    machine = os.uname().machine
    if system.startswith("linux") and machine in ("x86_64", "amd64"):
        names.insert(0, "memthena-core-linux-x86_64")
    elif system.startswith("linux") and machine in ("aarch64", "arm64"):
        names.insert(0, "memthena-core-linux-arm64")
    elif system == "darwin" and machine in ("arm64", "aarch64"):
        names.insert(0, "memthena-core-macos-arm64")
    elif system == "darwin" and machine == "x86_64":
        names.insert(0, "memthena-core-macos-x86_64")
    for directory in (here.parent / "bin", here, here.parent):
        for name in names:
            candidate = directory / name
            if candidate.is_file() and os.access(candidate, os.X_OK):
                return str(candidate)
    raise CoreYamlError("memthena-core is missing")


def _stop() -> None:
    global _PROC
    proc = _PROC
    _PROC = None
    if proc is None:
        return
    try:
        if proc.stdin:
            proc.stdin.close()
    except OSError:
        proc.kill()
    try:
        proc.wait(timeout=2)
    except Exception:
        proc.kill()


def _reset_after_fork() -> None:
    global _PROC
    _PROC = None


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_reset_after_fork)
atexit.register(_stop)


def _process() -> subprocess.Popen[bytes]:
    global _PROC
    if _PROC is not None and _PROC.poll() is None:
        return _PROC
    _PROC = subprocess.Popen(
        [_binary(), "parse-json"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    return _PROC


def available() -> bool:
    try:
        _binary()
    except CoreYamlError:
        return False
    return True


def parse_text(text: str) -> tuple[dict[str, Any], str]:
    raw = text.encode("utf-8")
    proc = _process()
    if proc.stdin is None or proc.stdout is None:
        raise CoreYamlError("memthena-core parse pipe is closed")
    try:
        proc.stdin.write(b"text\t%d\n" % len(raw) + raw)
        proc.stdin.flush()
        line = proc.stdout.readline()
    except OSError as exc:
        _stop()
        raise CoreYamlError("memthena-core parse failed") from exc
    if not line:
        _stop()
        raise CoreYamlError("memthena-core parse failed")
    try:
        payload = json.loads(line)
    except json.JSONDecodeError as exc:
        raise CoreYamlError("memthena-core parse returned invalid JSON") from exc
    if not payload.get("ok"):
        raise CoreYamlError(str(payload.get("error") or "malformed YAML"))
    fields = payload.get("fields")
    body = payload.get("body")
    if not isinstance(fields, dict) or not isinstance(body, str):
        raise CoreYamlError("frontmatter must be a YAML mapping")
    if not all(isinstance(key, str) for key in fields):
        raise CoreYamlError("frontmatter keys must be strings")
    return fields, body


def parse_lines(text: str) -> tuple[dict[str, str], str]:
    """Raw single-line header values, after the YAML reader accepts the header."""
    raw = text.encode("utf-8")
    proc = _process()
    if proc.stdin is None or proc.stdout is None:
        raise CoreYamlError("memthena-core parse pipe is closed")
    try:
        proc.stdin.write(b"text\t%d\n" % len(raw) + raw)
        proc.stdin.flush()
        line = proc.stdout.readline()
    except OSError as exc:
        _stop()
        raise CoreYamlError("memthena-core parse failed") from exc
    if not line:
        _stop()
        raise CoreYamlError("memthena-core parse failed")
    try:
        payload = json.loads(line)
    except json.JSONDecodeError as exc:
        raise CoreYamlError("memthena-core parse returned invalid JSON") from exc
    if not payload.get("ok"):
        raise CoreYamlError(str(payload.get("error") or "malformed YAML"))
    lines = payload.get("lines")
    body = payload.get("body")
    if not isinstance(lines, dict) or not isinstance(body, str):
        raise CoreYamlError("frontmatter must be a YAML mapping")
    out: dict[str, str] = {}
    for key, value in lines.items():
        if not isinstance(key, str) or not isinstance(value, str):
            raise CoreYamlError("frontmatter keys must be strings")
        out[key] = value
    return out, body
