#!/usr/bin/env bash
# v0.19.0 oracle. Extracts the tagged release once per process and runs its CLI.
# Callers set V019_ROOT or let this helper create one. The extracted tree is
# not part of the shipped product.
# V019_ROOT_OWNED is 1 only when this helper created the tree. A caller-supplied
# V019_ROOT is never removed by v019_cleanup.
V019_ROOT_OWNED=0

v019_prepare() {
  local repo_root="$1"
  if [ -n "${V019_ROOT:-}" ] && [ -x "$V019_ROOT/bin/memthena" ]; then
    return 0
  fi
  V019_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/memthena-v019.XXXXXX")"
  V019_ROOT_OWNED=1
  git -C "$repo_root" archive v0.19.0 | tar -x -C "$V019_ROOT"
  [ -x "$V019_ROOT/bin/memthena" ] || return 1
}

v019_cleanup() {
  if [ "${V019_ROOT_OWNED:-0}" = 1 ] && [ -n "${V019_ROOT:-}" ]; then
    rm -rf "$V019_ROOT"
  fi
}

v019() {
  "$V019_ROOT/bin/memthena" "$@"
}
