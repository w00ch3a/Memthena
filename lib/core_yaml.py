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
_VISIBLE: subprocess.Popen[bytes] | None = None
_HEADER: subprocess.Popen[bytes] | None = None
_VAULT: subprocess.Popen[bytes] | None = None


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


def _stop_proc(proc: subprocess.Popen[bytes] | None) -> None:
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


def _stop() -> None:
    global _PROC, _VISIBLE, _HEADER, _VAULT
    proc = _PROC
    visible = _VISIBLE
    header = _HEADER
    vault = _VAULT
    _PROC = None
    _VISIBLE = None
    _HEADER = None
    _VAULT = None
    _stop_proc(proc)
    _stop_proc(visible)
    _stop_proc(header)
    _stop_proc(vault)


def _reset_after_fork() -> None:
    global _PROC, _VISIBLE, _HEADER, _VAULT
    _PROC = None
    _VISIBLE = None
    _HEADER = None
    _VAULT = None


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


def _visible_process() -> subprocess.Popen[bytes]:
    global _VISIBLE
    if _VISIBLE is not None and _VISIBLE.poll() is None:
        return _VISIBLE
    _VISIBLE = subprocess.Popen(
        [_binary(), "visible-serve"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    return _VISIBLE


def visible_file(path: str, principal: str, strict: bool, owner: str, agent: str) -> bool:
    """One visibility verdict from the resident core. A missing core hides the file."""
    global _VISIBLE
    for value in (path, principal, owner, agent):
        if "\t" in value or "\n" in value or "\r" in value:
            return False
    try:
        proc = _visible_process()
    except CoreYamlError:
        return False
    if proc.stdin is None or proc.stdout is None:
        return False
    request = "\t".join((
        principal or "-",
        "1" if strict else "0",
        owner or "-",
        agent or "-",
        path,
    )) + "\n"
    try:
        proc.stdin.write(request.encode("utf-8"))
        proc.stdin.flush()
        line = proc.stdout.readline()
    except OSError:
        _stop_proc(proc)
        _VISIBLE = None
        return False
    return line.strip() == b"1"


def _header_process() -> subprocess.Popen[bytes]:
    global _HEADER
    if _HEADER is not None and _HEADER.poll() is None:
        return _HEADER
    _HEADER = subprocess.Popen(
        [_binary(), "header-serve"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    return _HEADER


def header_text(text: str) -> tuple[bool, dict[str, Any], dict[str, Any]]:
    """(ambiguous, sources fields, derived fields) from the resident core."""
    global _HEADER
    raw = text.encode("utf-8")
    try:
        proc = _header_process()
    except CoreYamlError as exc:
        raise CoreYamlError("memthena-core is missing") from exc
    if proc.stdin is None or proc.stdout is None:
        raise CoreYamlError("memthena-core header pipe is closed")
    try:
        proc.stdin.write(b"text\t%d\n" % len(raw) + raw)
        proc.stdin.flush()
        line = proc.stdout.readline()
    except OSError as exc:
        _stop_proc(proc)
        _HEADER = None
        raise CoreYamlError("memthena-core header read failed") from exc
    if not line:
        _stop_proc(proc)
        _HEADER = None
        raise CoreYamlError("memthena-core header read failed")
    try:
        payload = json.loads(line)
    except json.JSONDecodeError as exc:
        raise CoreYamlError("memthena-core header returned invalid JSON") from exc
    fields = payload.get("fields")
    derived = payload.get("derived")
    if not isinstance(fields, dict) or not isinstance(derived, dict):
        raise CoreYamlError("frontmatter must be a YAML mapping")
    return bool(payload.get("ambiguous")), fields, derived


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


def _vault_process() -> subprocess.Popen[bytes]:
    global _VAULT
    if _VAULT is not None and _VAULT.poll() is None:
        return _VAULT
    _VAULT = subprocess.Popen(
        [_binary(), "vault-serve"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    return _VAULT


def _vault_call(request: str) -> str:
    if "\n" in request or "\r" in request:
        raise ValueError("vault path contains a newline")
    proc = _vault_process()
    if proc.stdin is None or proc.stdout is None:
        raise CoreYamlError("memthena-core vault pipe is closed")
    try:
        proc.stdin.write(request.encode("utf-8") + b"\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
    except OSError as exc:
        _stop()
        raise CoreYamlError("memthena-core vault call failed") from exc
    if not line:
        _stop()
        raise CoreYamlError("memthena-core vault call failed")
    text = line.decode("utf-8").rstrip("\n")
    if text == "err" or not text.startswith("ok\t"):
        raise ValueError(text)
    return text[3:]


def vault_real(path: str | os.PathLike[str]) -> str:
    try:
        return _vault_call("real\t" + os.fspath(path))
    except CoreYamlError as exc:
        raise ValueError(str(exc)) from exc


def vault_same(left: str | os.PathLike[str], right: str | os.PathLike[str]) -> bool:
    try:
        return _vault_call("same\t" + os.fspath(left) + "\t" + os.fspath(right)) == "1"
    except (CoreYamlError, ValueError):
        return False


def vault_rel(root: str | os.PathLike[str], path: str | os.PathLike[str]) -> str:
    try:
        return _vault_call("rel\t" + os.fspath(root) + "\t" + os.fspath(path))
    except CoreYamlError as exc:
        raise ValueError(str(exc)) from exc
