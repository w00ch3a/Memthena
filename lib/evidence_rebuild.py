#!/usr/bin/env python3
"""Rebuild evidence-vectors.tsv in one pass.

The row text matches bridge_rebuild_evidence_index: same source order, view
bytes, claim files, embedding files, and field values.
"""

from __future__ import annotations

import claim_projection
import hashlib
import os
import re
import subprocess
import sys
from pathlib import Path

from vault_path import vault_real, vault_rel

sys.dont_write_bytecode = True

NUMBER = re.compile(r"^-?[0-9]+([.][0-9]+)?([eE][+-]?[0-9]+)?$")
MODEL = re.compile(r"^model:[ \t\r\n\v\f]+[^ \t\r\n\v\f].*$")
DIMENSIONS = re.compile(r"^dimensions:[ \t\r\n\v\f]+[1-9][0-9]*$")
VECTOR = re.compile(r"^vector:[ \t\r\n\v\f]+")
CHUNK = re.compile(r"^chunk:[ \t\r\n\v\f]+")
USER = re.compile(r"^## User content[ \t\r\n\v\f]*$")
ASSISTANT = re.compile(r"^## Assistant content[ \t\r\n\v\f]*$")


def slug(value: str) -> str:
    lowered = "".join(ch.lower() if "A" <= ch <= "Z" else ch for ch in value)
    text = re.sub(r"[^a-z0-9]+", "-", lowered)
    text = re.sub(r"^-+", "", text)
    text = re.sub(r"-+$", "", text)
    return text or "item"


def valid_embedding(text: str) -> bool:
    lines = text.splitlines()
    if len(lines) < 3:
        return False
    if not MODEL.match(lines[0]):
        return False
    if not DIMENSIONS.match(lines[1]):
        return False
    dimensions = re.sub(r"^dimensions:[ \t\r\n\v\f]+", "", lines[1])
    if not VECTOR.match(lines[2]):
        return False
    vector = VECTOR.sub("", lines[2], count=1).split()
    if len(vector) != int(dimensions) or not all(NUMBER.match(token) for token in vector):
        return False
    for line in lines[3:]:
        if not CHUNK.match(line):
            return False
        chunk = CHUNK.sub("", line, count=1).split()
        if len(chunk) != int(dimensions) or not all(NUMBER.match(token) for token in chunk):
            return False
    return True


def embedding_field(text: str, field: str) -> str:
    lines = text.splitlines()
    index = {"model": 0, "dimensions": 1, "vector": 2}[field]
    if index >= len(lines):
        return ""
    prefix = field + ":"
    line = lines[index]
    if not line.startswith(prefix):
        return ""
    return line[len(prefix):].lstrip(" \t\r\n\v\f")


def source_files(project: Path) -> list[Path]:
    directory = project / "sources"
    found = []
    try:
        entries = list(directory.iterdir())
    except OSError:
        return []
    for path in entries:
        if path.is_file() and not path.is_symlink() and path.name.endswith(".md"):
            found.append(path)
    found.sort(key=lambda path: os.fsencode(path))
    return found


def load_fields(core: str, paths: list[Path]) -> dict[str, dict[str, str]]:
    fields: dict[str, dict[str, str]] = {}
    for start in range(0, len(paths), 200):
        chunk = paths[start:start + 200]
        proc = subprocess.run(
            [core, "fields", "--with-path", *[str(path) for path in chunk]],
            capture_output=True,
            text=True,
        )
        if proc.returncode != 0:
            raise SystemExit(1)
        for line in proc.stdout.splitlines():
            parts = line.split("\t")
            if len(parts) >= 2 and parts[1] == "err":
                # In --with-path mode the core reports an unreadable or
                # unparsable source as "path\terr" and still exits 0. Treat
                # it as a failed read so no row is published with empty fields.
                raise SystemExit(1)
            if len(parts) < 3:
                continue
            bucket = fields.setdefault(parts[0], {})
            bucket.setdefault(parts[1], parts[2])
    return fields


def load_bodies(core: str, paths: list[Path], scratch: Path) -> dict[str, bytes]:
    if not paths:
        return {}
    listing = scratch / "body-paths.txt"
    listing.write_text("".join(f"{path}\n" for path in paths), encoding="utf-8")
    proc = subprocess.run([core, "bodies", "--list", str(listing)], capture_output=True)
    if proc.returncode != 0:
        raise SystemExit(1)
    data = proc.stdout
    bodies = {}
    offset = 0
    while offset < len(data):
        newline = data.find(b"\n", offset)
        if newline < 0:
            raise SystemExit(1)
        header = data[offset:newline].decode("utf-8")
        path, length_text = header.rsplit("\t", 1)
        length = int(length_text)
        start = newline + 1
        bodies[path] = data[start:start + length]
        offset = start + length
    return bodies


def user_content(raw: str) -> str | None:
    lines = raw.splitlines()
    if not any(USER.match(line) for line in lines):
        return None
    out = []
    in_user = False
    for line in lines:
        if USER.match(line):
            in_user = True
            continue
        if ASSISTANT.match(line):
            break
        if in_user:
            out.append(line)
    return "".join(line + "\n" for line in out)


def main(argv: list[str]) -> int:
    if len(argv) != 10:
        sys.stderr.write(
            "usage: evidence_rebuild.py PROJECT IX EMBEDDER VERSION VIEW CLAIMS CORE HEADER OUT\n"
        )
        return 64
    project = Path(argv[1])
    ix = Path(argv[2])
    embedder = argv[3]
    version = argv[4]
    view_version = argv[5]
    claims_version = argv[6]
    core = argv[7]
    header = argv[8]
    out = Path(argv[9])
    sources = source_files(project)
    fields = load_fields(core, sources)
    view_dir = ix / "indexes" / "evidence-text"
    claims_dir = ix / "indexes" / "evidence-claims"
    embed_dir = ix / "indexes" / "embeddings"
    view_dir.mkdir(parents=True, exist_ok=True)
    claims_dir.mkdir(parents=True, exist_ok=True)
    embed_dir.mkdir(parents=True, exist_ok=True)
    missing_bodies = []
    for source in sources:
        kind = fields.get(str(source), {}).get("type", "")
        raw = source.read_text(encoding="utf-8")
        if kind == "HermesTurn" and user_content(raw) is not None:
            continue
        view = view_dir / f"{source.name.split('-', 1)[0]}-{view_version}.txt"
        if not view.is_file():
            missing_bodies.append(source)
    bodies = load_bodies(core, missing_bodies, out.parent)
    rows = []
    pending_views = []
    prepared = []
    for source in sources:
        source_hash = source.name.split("-", 1)[0]
        view = view_dir / f"{source_hash}-{view_version}.txt"
        if not view.is_file():
            kind = fields.get(str(source), {}).get("type", "")
            raw = source.read_text(encoding="utf-8")
            extracted = user_content(raw) if kind == "HermesTurn" else None
            tmp = view.with_name(view.name + f".tmp.{os.getpid()}")
            if extracted is not None:
                tmp.write_text(extracted, encoding="utf-8")
            else:
                body = bodies.get(str(source))
                if body is None:
                    return 1
                tmp.write_bytes(body)
            tmp.replace(view)
        claims = claims_dir / f"{source_hash}-{claims_version}.txt"
        if not claims.is_file():
            tmp = claims.with_name(claims.name + f".tmp.{os.getpid()}")
            claim_projection.project(str(view), str(tmp))
            tmp.replace(claims)
        view_hash = hashlib.sha256(view.read_bytes()).hexdigest()
        vector = embed_dir / f"{source_hash}-{view_version}-{view_hash}-{slug(version)}.txt"
        prepared.append((source, source_hash, view, view_hash, vector))
        if not vector.is_file() or not valid_embedding(vector.read_text(encoding="utf-8")):
            pending_views.append(vector)
    if pending_views:
        # Embed the views that have no current vector. lbembed --batch writes
        # the same text as one file at a time.
        need = []
        for source, source_hash, view, view_hash, vector in prepared:
            if vector in pending_views:
                need.append(view)
        if embedder.endswith("lbembed.py"):
            listing = out.parent / "evidence-embed-paths.txt"
            listing.write_text("".join(f"{path}\n" for path in need), encoding="utf-8")
            proc = subprocess.run([embedder, "--batch", str(listing)], capture_output=True, text=True)
            if proc.returncode != 0:
                return 1
            blocks = {}
            current = None
            buf = []
            for line in proc.stdout.splitlines():
                if line.startswith("path: "):
                    current = vault_real(line[6:])
                    buf = []
                elif line == "end:":
                    if current is not None:
                        blocks[current] = "\n".join(buf) + "\n"
                    current = None
                elif current is not None:
                    buf.append(line)
            for source, source_hash, view, view_hash, vector in prepared:
                if vector not in pending_views:
                    continue
                text = blocks.get(vault_real(view), "")
                if not valid_embedding(text):
                    return 1
                tmp = vector.with_name(vector.name + f".tmp.{os.getpid()}")
                tmp.write_text(text, encoding="utf-8")
                tmp.replace(vector)
        else:
            for source, source_hash, view, view_hash, vector in prepared:
                if vector not in pending_views:
                    continue
                proc = subprocess.run([embedder, str(view)], capture_output=True, text=True)
                if proc.returncode != 0 or not valid_embedding(proc.stdout):
                    return 1
                tmp = vector.with_name(vector.name + f".tmp.{os.getpid()}")
                tmp.write_text(proc.stdout, encoding="utf-8")
                tmp.replace(vector)
    for source, source_hash, view, view_hash, vector in prepared:
        text = vector.read_text(encoding="utf-8")
        if not valid_embedding(text):
            return 1
        info = fields.get(str(source), {})
        rel = vault_rel(project, source)
        view_rel = vault_rel(ix, view)
        rows.append("\t".join((
            rel,
            source_hash,
            view_version,
            view_hash,
            view_rel,
            embedding_field(text, "model"),
            embedding_field(text, "dimensions"),
            info.get("brain_principal", ""),
            info.get("brain_observed_at", ""),
            info.get("title", ""),
            embedding_field(text, "vector"),
            claims_version,
        )))
    rows.sort(key=lambda row: row.encode("utf-8"))
    # sort -u drops duplicate lines.
    unique = []
    for row in rows:
        if not unique or unique[-1] != row:
            unique.append(row)
    out.write_text(header + "\n" + "".join(row + "\n" for row in unique), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
