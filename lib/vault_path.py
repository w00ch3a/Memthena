"""One vault-relative path rule for the Python helpers.

Root and file are both resolved with os.path.realpath, so a symlinked
prefix (macOS /var -> /private/var) or a doubled slash cannot make the
prefix check fail. A path that is not inside the root raises ValueError
instead of returning the absolute path.
"""

from __future__ import annotations

import os


def vault_real(path: str | os.PathLike[str]) -> str:
    return os.path.realpath(os.fspath(path))


def vault_same(left: str | os.PathLike[str], right: str | os.PathLike[str]) -> bool:
    """True when both paths name the same file after the same realpath."""
    return vault_real(left) == vault_real(right)


def vault_rel(root: str | os.PathLike[str], path: str | os.PathLike[str]) -> str:
    root_real = vault_real(root)
    path_real = vault_real(path)
    rel = os.path.relpath(path_real, root_real)
    if rel == os.pardir or rel.startswith(os.pardir + os.sep) or os.path.isabs(rel):
        raise ValueError(f"{path_real} is outside {root_real}")
    return rel.replace(os.sep, "/")
