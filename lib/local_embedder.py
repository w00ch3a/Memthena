#!/usr/bin/env python3
"""Bring-your-own embedding adapter (0.17): OpenAI-compatible /embeddings.

Not the recommended path: `MEMTHENA_EMBED=local` (or `1`) uses Memthena's own
embedder.  `MEMTHENA_EMBED=openai-compatible` makes this the index and query
embedder; MEMTHENA_LOCAL_EMBED_MODEL is required (there is no default model).  Contract
(the same as any embedder executable): `local_embedder.py FILE` prints

    model: local:<model>
    dimensions: <n>
    vector: <n floats>

Settings (environment):
  MEMTHENA_LOCAL_EMBED_URL         base URL (default MEMTHENA_LOCAL_LLM_URL,
                                   else http://localhost:11434/v1)
  MEMTHENA_LOCAL_EMBED_MODEL       model id (required; no default)
  MEMTHENA_LOCAL_EMBED_DIMENSIONS  optional; asked of the server and checked
  MEMTHENA_LOCAL_EMBED_MAX_BYTES   input bytes sent (default 8000)
  MEMTHENA_LOCAL_EMBED_TIMEOUT     seconds (default 30)
  MEMTHENA_LOCAL_LLM_ALLOW_HOSTS   non-loopback hosts that may be used
  MEMTHENA_LOCAL_LLM_KEY_ENV       NAME of an env var holding a bearer key
Loopback only by default; MEMTHENA_OFFLINE=1 refuses any other address.  On
any failure it exits non-zero and prints nothing on stdout, so search falls
back (lexical, reported as degraded) exactly as for any failed embedder.

Standard library only; Python 3.8+.
"""
from __future__ import annotations

import json
import math
import os
import re
import sys
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import local_endpoint  # noqa: E402



def settings() -> dict:
    url = (os.environ.get("MEMTHENA_LOCAL_EMBED_URL", "").strip()
           or os.environ.get("MEMTHENA_LOCAL_LLM_URL", "").strip()
           or local_endpoint.DEFAULT_LLM_URL).rstrip("/")
    model = os.environ.get("MEMTHENA_LOCAL_EMBED_MODEL", "").strip()
    dims = os.environ.get("MEMTHENA_LOCAL_EMBED_DIMENSIONS", "").strip()
    return {"url": url, "model": model, "dims": int(dims) if dims.isdigit() and int(dims) > 0 else 0}


def version_tag() -> str:
    """The embedder version: model and dimensions, so a change rebuilds vectors."""
    cfg = settings()
    tag = f"local-{cfg['model']}" + (f"-d{cfg['dims']}" if cfg["dims"] else "")
    return re.sub(r"[^A-Za-z0-9._-]+", "-", tag)[:120]


def embed(text: str) -> list[float]:
    cfg = settings()
    if not cfg["model"]:
        raise RuntimeError("MEMTHENA_LOCAL_EMBED_MODEL is not set (bring-your-own embedder has no default model)")
    verdict, detail = local_endpoint.classify(cfg["url"], "MEMTHENA_LOCAL_LLM_ALLOW_HOSTS")
    if verdict == "refused":
        raise RuntimeError(f"refused {local_endpoint.describe(cfg['url'])}: {detail}")
    payload = {"model": cfg["model"], "input": text}
    if cfg["dims"]:
        payload["dimensions"] = cfg["dims"]
    request = urllib.request.Request(cfg["url"] + "/embeddings", data=json.dumps(payload).encode("utf-8"), method="POST")
    request.add_header("Content-Type", "application/json")
    key_env = os.environ.get("MEMTHENA_LOCAL_LLM_KEY_ENV", "").strip()
    if key_env and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", key_env) and os.environ.get(key_env):
        request.add_header("Authorization", "Bearer " + os.environ[key_env])
    timeout = os.environ.get("MEMTHENA_LOCAL_EMBED_TIMEOUT", "30").strip()
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(request, timeout=int(timeout) if timeout.isdigit() and int(timeout) > 0 else 30) as response:
            body = json.loads(response.read(32 * 1024 * 1024).decode("utf-8"))
    except (urllib.error.URLError, OSError, ValueError) as exc:
        raise RuntimeError(f"embedding server unavailable at {local_endpoint.describe(cfg['url'])}: {getattr(exc, 'reason', exc)}") from exc
    try:
        vector = body["data"][0]["embedding"]
    except (KeyError, IndexError, TypeError) as exc:
        raise RuntimeError("embedding reply has no data[0].embedding") from exc
    if not isinstance(vector, list) or not vector or not all(isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v) for v in vector):
        raise RuntimeError("embedding reply is not a list of finite numbers")
    if cfg["dims"] and len(vector) != cfg["dims"]:
        raise RuntimeError(f"server returned {len(vector)} dimensions, expected {cfg['dims']}")
    return [float(v) for v in vector]


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if args == ["--version-tag"]:
        print(version_tag())
        return 0
    if len(args) != 1:
        print("usage: local_embedder.py FILE | --version-tag", file=sys.stderr)
        return 64
    limit = os.environ.get("MEMTHENA_LOCAL_EMBED_MAX_BYTES", "8000").strip()
    limit_bytes = int(limit) if limit.isdigit() and int(limit) > 0 else 8000
    try:
        with open(args[0], "rb") as handle:
            text = handle.read(limit_bytes).decode("utf-8", errors="ignore")
    except OSError as exc:
        print(f"local-embedder: cannot read input: {exc}", file=sys.stderr)
        return 66
    if not text.strip():
        text = " "
    try:
        vector = embed(text)
    except RuntimeError as exc:
        print(f"local-embedder: {exc}", file=sys.stderr)
        return 69
    sys.stdout.write(f"model: local:{settings()['model']}\ndimensions: {len(vector)}\nvector: {' '.join('%.6f' % v for v in vector)}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
