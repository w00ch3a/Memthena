"""One vault-relative path rule for the Python helpers.

Root and file are both resolved with os.path.realpath, so a symlinked
prefix (macOS /var -> /private/var) or a doubled slash cannot make the
prefix check fail. The resolved path is then rewritten to the directory
entry names on disk, so a case or Unicode spelling variant of the same
file cannot become a second identity. A path that is not inside the root
raises ValueError instead of returning the absolute path.
"""

from __future__ import annotations

import os


def _same_file(left: str, right: str) -> bool:
    try:
        return os.path.samefile(left, right)
    except OSError:
        return False


def _entry_name(directory: str, part: str) -> str | None:
    """Directory entry for part. Exact name wins. Otherwise one entry that
    is the same file, which is how a case-insensitive volume spells an alias.
    Two hard links with different names stay distinct: the requested name
    matches exactly and is returned before the same-file scan."""
    try:
        names = os.listdir(directory)
    except OSError:
        return None
    if part in names:
        return part
    candidate = os.path.join(directory, part)
    hits = [name for name in names if _same_file(candidate, os.path.join(directory, name))]
    if len(hits) == 1:
        return hits[0]
    return None


def _ondisk_spelling(path: str) -> str:
    """Rewrite an existing absolute path to the names stored in each directory."""
    if not os.path.lexists(path):
        return path
    path = os.path.abspath(path)
    drive, rest = os.path.splitdrive(path)
    if rest.startswith(os.sep):
        current = drive + os.sep
        parts = [part for part in rest.split(os.sep) if part]
    else:
        current = drive or os.curdir
        parts = [part for part in rest.split(os.sep) if part]
    for part in parts:
        name = _entry_name(current, part)
        if name is None:
            return path
        current = os.path.join(current, name)
    return current


def vault_real(path: str | os.PathLike[str]) -> str:
    return _ondisk_spelling(os.path.realpath(os.fspath(path)))


def vault_same(left: str | os.PathLike[str], right: str | os.PathLike[str]) -> bool:
    """True when both paths name the same existing file.

    Spelling variants count only when the filesystem says they are the same
    file. A missing variant is not treated as the other path."""
    left_real = vault_real(left)
    right_real = vault_real(right)
    if left_real == right_real:
        return True
    return _same_file(left_real, right_real)


def vault_rel(root: str | os.PathLike[str], path: str | os.PathLike[str]) -> str:
    root_real = vault_real(root)
    path_real = vault_real(path)
    if not os.path.isdir(root_real) or not os.path.exists(path_real):
        raise ValueError(f"{path_real} does not exist under {root_real}")
    rel = os.path.relpath(path_real, root_real)
    if rel in ("", os.curdir, os.pardir) or rel.startswith(os.pardir + os.sep) or os.path.isabs(rel):
        raise ValueError(f"{path_real} is outside {root_real}")
    return rel.replace(os.sep, "/")
