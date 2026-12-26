#!/usr/bin/env bash
# Shift-left: macOS search must not try the Linux memthena-core and print
# "cannot execute binary file". Every shipped filename of this CLI must be
# the patched selector, or a wrapper that reaches that selector.
# Covers bin/memthena, bin/llm-brain, scripts/memthena, scripts/llm-brain,
# and the packaged plugin paths skills/llm-brain/scripts/{memthena,llm-brain}.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fail() { printf 'macos core exec self-check: %s\n' "$*" >&2; exit 1; }

# bash 3.2: no associative arrays.
alias_rels="bin/memthena
bin/llm-brain
scripts/memthena
scripts/llm-brain
skills/llm-brain/scripts/memthena
skills/llm-brain/scripts/llm-brain"

is_full_cli() {
  # A packaged alias is the full CLI (hundreds of KB). Wrappers are tiny.
  local f="$1" sz
  [ -f "$f" ] || return 1
  sz="$(wc -c < "$f" | tr -d ' ')"
  [ "$sz" -gt 10000 ]
}

check_full_cli() {
  local cli="$1"
  grep -q 'core_host_can_exec' "$cli" || fail "$cli is missing core_host_can_exec"
  grep -q 'memthena-core-\$CORE_HOST_PLAT' "$cli" || fail "$cli does not consider the platform core"
  if grep -n 'for _lookup_candidate in "\$SCRIPT_DIR/memthena-core"' "$cli" >/dev/null; then
    fail "$cli lookup-service still starts from the unsuffixed memthena-core"
  fi
  bash -n "$cli" || fail "$cli is not valid bash"
}

# Resolve a wrapper to the file it execs. Depth-limited, bash 3.2.
resolve_alias() {
  local f="$1" depth=0 dir target
  while [ "$depth" -lt 6 ]; do
    [ -e "$f" ] || fail "alias target missing: $f"
    if [ -L "$f" ]; then
      dir="$(cd "$(dirname "$f")" && pwd -P)"
      target="$(readlink "$f")"
      case "$target" in
        /*) f="$target" ;;
        *) f="$dir/$target" ;;
      esac
      depth=$((depth + 1))
      continue
    fi
    if is_full_cli "$f"; then
      printf '%s\n' "$f"
      return 0
    fi
    dir="$(cd "$(dirname "$f")" && pwd -P)"
    # Known wrappers:
    #   bin/llm-brain execs sibling memthena
    #   scripts/llm-brain execs sibling memthena
    #   scripts/memthena execs ../bin/memthena
    if grep -q 'exec .*bin/memthena' "$f"; then
      f="$dir/../bin/memthena"
    elif grep -q 'exec .*/memthena' "$f" || grep -q 'exec "$(dirname "$0")/memthena"' "$f"; then
      f="$dir/memthena"
    else
      fail "$f is neither the patched CLI nor a known alias wrapper"
    fi
    depth=$((depth + 1))
  done
  fail "alias resolution did not reach a CLI from $1"
}

found=0
checked_real=""
while IFS= read -r rel; do
  [ -n "$rel" ] || continue
  path="$repo_root/$rel"
  [ -e "$path" ] || [ -L "$path" ] || continue
  found=$((found + 1))
  real="$(resolve_alias "$path")"
  check_full_cli "$real"
  case " $checked_real " in
    *" $real "*) ;;
    *) checked_real="$checked_real $real" ;;
  esac
done <<EOF
$alias_rels
EOF

[ "$found" -gt 0 ] || fail "no CLI alias found under $repo_root"
[ -f "$repo_root/bin/memthena" ] || [ -f "$repo_root/skills/llm-brain/scripts/memthena" ] || [ -f "$repo_root/scripts/memthena" ] || fail "canonical memthena CLI is missing"

# Full copies of the CLI that sit under two alias names must be the same bytes.
canon=""
for real in $checked_real; do
  if [ -z "$canon" ]; then
    canon="$real"
    continue
  fi
  cmp -s "$canon" "$real" || fail "$real differs from $canon"
done

# Behavioural search with a socket present, on a host that cannot run the
# unsuffixed Linux ELF core, through every alias filename that exists.
host_rejects_elf=0
if [ "$(uname -s)" = Darwin ]; then
  host_rejects_elf=1
fi

if [ "$host_rejects_elf" -eq 1 ]; then
  plat=""
  case "$(uname -m)" in
    arm64|aarch64) plat=macos-arm64 ;;
    x86_64) plat=macos-x86_64 ;;
  esac
  work="$(mktemp -d "${TMPDIR:-/tmp}/memthena-core-exec.XXXXXX")"
  cleanup() { rm -rf "$work"; }
  trap cleanup EXIT
  mkdir -p "$work/home" "$work/vault"
  # Copy the tree shape the aliases need, without touching a live vault.
  if [ -d "$repo_root/bin" ]; then
    mkdir -p "$work/root/bin"
    cp -R "$repo_root/bin/." "$work/root/bin/"
  fi
  if [ -d "$repo_root/scripts" ]; then
    mkdir -p "$work/root/scripts"
    cp -R "$repo_root/scripts/." "$work/root/scripts/"
  fi
  if [ -d "$repo_root/skills/llm-brain/scripts" ]; then
    mkdir -p "$work/root/skills/llm-brain/scripts"
    cp -R "$repo_root/skills/llm-brain/scripts/." "$work/root/skills/llm-brain/scripts/"
  fi
  [ -f "$repo_root/VERSION" ] && cp "$repo_root/VERSION" "$work/root/VERSION"
  python3 - "$work/service.sock" << 'PY'
import socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(sys.argv[1])
PY
  export HOME="$work/home"
  export MEMTHENA_SERVICE_SOCKET="$work/service.sock"
  ran=0
  while IFS= read -r rel; do
    [ -n "$rel" ] || continue
    path="$work/root/$rel"
    [ -e "$path" ] || [ -L "$path" ] || continue
    [ -x "$path" ] || fail "$rel is not executable"
    set +e
    "$path" --root "$work/vault" search proj_core_exec_check memory >"$work/out" 2>"$work/err"
    rc=$?
    set -e
    if grep -q 'cannot execute binary file' "$work/err"; then
      fail "$rel search printed cannot execute binary file"
    fi
    [ "$rc" -eq 0 ] || [ "$rc" -eq 64 ] || [ "$rc" -eq 66 ] || [ "$rc" -eq 69 ] || fail "$rel search exited $rc"
    ran=$((ran + 1))
  done <<EOF
$alias_rels
EOF
  [ "$ran" -gt 0 ] || fail "no alias was exercised"
  # plat is recorded only to keep the native core name obvious in failures.
  [ -n "$plat" ] || fail "unsupported Darwin architecture"
fi

printf 'macos core exec self-check: ok\n'
