#!/usr/bin/env bash
# Nested YAML aliases must fail closed instead of expanding until the process dies.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/bin/memthena-core"
fail() { printf 'billion-laughs self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$core" ] || fail "memthena-core is not built"
fixture="$repo_root/tests/fixtures/billion-laughs.md"
[ -f "$fixture" ] || fail "billion-laughs fixture missing"
parsed="$("$core" parse "$fixture")"
case "$parsed" in
  *$'	err	'*) ;;
  *) fail "core parsed the billion-laughs fixture: $parsed" ;;
esac
if "$core" fields "$fixture" >/dev/null 2>&1; then
  fail "core fields accepted the billion-laughs fixture"
fi
answer="$(python3 "$repo_root/lib/memory_lineage.py" principal-visible --principal - --path "$fixture")"
[ "$answer" = 0 ] || fail "unnamed caller saw the billion-laughs fixture"
printf 'billion-laughs self-check passed\n'
