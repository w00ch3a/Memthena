#!/usr/bin/env bash
# civil_from_days lives only in core/src/civil.rs. It was copied into four
# core modules before; a new definition anywhere else in core/src fails here.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
shared=core/src/civil.rs
fail() { printf 'civil-date self-check: %s\n' "$*" >&2; exit 1; }

[ -d core/src ] || fail 'core/src is missing'

copies="$(grep -rnE '^[[:space:]]*(pub(\([^)]*\))?[[:space:]]+)?fn[[:space:]]+civil_from_days\b' core/src --include='*.rs' | grep -v "^$shared:" || [ $? -eq 1 ])"
[ -z "$copies" ] || fail "civil_from_days() defined outside $shared; delete the copy and call crate::civil::civil_from_days:
$copies"
[ -f "$shared" ] || fail "missing $shared"
grep -qE '^pub\(crate\) fn civil_from_days\(' "$shared" || fail "$shared no longer defines civil_from_days()"
printf 'civil-date self-check passed\n'
