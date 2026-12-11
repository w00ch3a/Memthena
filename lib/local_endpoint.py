#!/usr/bin/env python3
"""Memthena local endpoint policy (0.17): one rule for every model address.

The bundled local reflector and local embedder only talk to an
OpenAI-compatible server on this machine unless the operator names the host
in an allow-list environment variable.  `MEMTHENA_OFFLINE=1` overrides every
allow-list: only loopback addresses are used.  The check runs before any
connection is attempted.

Standard library only; Python 3.8+.
"""
from __future__ import annotations

import ipaddress
import os
import sys
import urllib.parse

DEFAULT_LLM_URL = "http://localhost:11434/v1"


def offline() -> bool:
    return os.environ.get("MEMTHENA_OFFLINE", "").strip().lower() in ("1", "true", "yes", "on")


def is_loopback_host(host: str) -> bool:
    host = (host or "").strip().strip("[]").lower()
    if not host:
        return False
    if host == "localhost" or host.endswith(".localhost"):
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def allow_list(env_name: str) -> list[str]:
    raw = os.environ.get(env_name, "") if env_name else ""
    return [item.strip().strip("[]").lower() for item in raw.replace(";", ",").replace(" ", ",").split(",") if item.strip()]


def classify(url: str, allow_env: str = "") -> tuple[str, str]:
    """Return (verdict, detail). verdict: loopback | allowed | refused."""
    try:
        parts = urllib.parse.urlsplit(url)
        host = parts.hostname or ""
        _ = parts.port  # raises on a malformed port
    except ValueError:
        return "refused", "malformed URL"
    if parts.scheme not in ("http", "https"):
        return "refused", "URL must be http or https"
    if parts.username or parts.password:
        return "refused", "URL must not carry credentials; use the *_KEY_ENV setting"
    if not host:
        return "refused", "URL has no host"
    if is_loopback_host(host):
        return "loopback", host
    if offline():
        return "refused", "MEMTHENA_OFFLINE=1 allows loopback addresses only"
    if host.lower() in allow_list(allow_env):
        return "allowed", host
    return "refused", f"non-loopback host is not allowed; name it in {allow_env or 'the allow list'} to use it"


def describe(url: str) -> str:
    """URL without path/query, for reports (never includes credentials)."""
    try:
        parts = urllib.parse.urlsplit(url)
        host = parts.hostname or ""
        port = f":{parts.port}" if parts.port else ""
    except ValueError:
        return "malformed"
    if ":" in host:
        host = f"[{host}]"
    return f"{parts.scheme}://{host}{port}"


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if len(args) < 2 or args[0] != "check":
        print("usage: local_endpoint.py check URL [ALLOW_ENV]", file=sys.stderr)
        return 64
    verdict, detail = classify(args[1], args[2] if len(args) > 2 else "")
    print(f"endpoint={verdict} url={describe(args[1])}")
    if verdict == "refused":
        print(f"local-endpoint: {detail}", file=sys.stderr)
        return 69
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
