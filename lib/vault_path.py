"""Vault-relative path identity through memthena-core.

The Python helpers keep this module name. The path rules live in the core:
realpath, then the directory entry names on disk.
"""

from __future__ import annotations

import os
import subprocess

import core_yaml


def _core(args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [core_yaml._binary(), *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def vault_real(path: str | os.PathLike[str]) -> str:
    proc = _core(["vault-real", os.fspath(path)])
    if proc.returncode != 0:
        raise ValueError(proc.stderr.strip() or "vault-real failed")
    return proc.stdout.strip()


def vault_same(left: str | os.PathLike[str], right: str | os.PathLike[str]) -> bool:
    proc = _core(["vault-same", os.fspath(left), os.fspath(right)])
    return proc.stdout.strip() == "1"


def vault_rel(root: str | os.PathLike[str], path: str | os.PathLike[str]) -> str:
    proc = _core(["vault-rel", os.fspath(root), os.fspath(path)])
    if proc.returncode == 0:
        return proc.stdout.strip()
    root_real = vault_real(root)
    path_real = vault_real(path)
    if not os.path.isdir(root_real) or not os.path.exists(path_real):
        raise ValueError(f"{path_real} does not exist under {root_real}")
    raise ValueError(f"{path_real} is outside {root_real}")
