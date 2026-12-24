#!/usr/bin/env bash
# v0.19.0 oracle. Extracts the tagged release once per process and runs its CLI.
# Callers set V019_ROOT or let this helper create one. The extracted tree is
# not part of the shipped product.
v019_prepare() {
  local repo_root="$1"
  if [ -n "${V019_ROOT:-}" ] && [ -x "$V019_ROOT/bin/memthena" ]; then
    return 0
  fi
  V019_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/memthena-v019.XXXXXX")"
  git -C "$repo_root" archive v0.19.0 | tar -x -C "$V019_ROOT"
  [ -x "$V019_ROOT/bin/memthena" ] || return 1
}

v019() {
  "$V019_ROOT/bin/memthena" "$@"
}
