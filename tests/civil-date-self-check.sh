#!/usr/bin/env bash
# civil_from_days lives only in core/src/civil.rs. It was copied into four
# core modules before; a new definition anywhere else in core/src fails here.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
shared=core/src/civil.rs
fail() { printf 'civil-date self-check: %s\n' "$*" >&2; exit 1; }

[ -d core/src ] || fail 'core/src is missing'

# Optional attributes and qualifiers may sit on the same line as fn:
# const fn, unsafe fn, async fn, #[inline] fn, #[inline(always)] fn, and pub(...).
def_re='^[[:space:]]*(#\[[^]]*\][[:space:]]*)*(pub(\([^)]*\))?[[:space:]]+)?((const|unsafe|async)[[:space:]]+)*fn[[:space:]]+civil_from_days\b'

grep_status=0
all_defs="$(grep -rnE "$def_re" core/src --include='*.rs')" || grep_status=$?
if [ "$grep_status" -gt 1 ]; then
  fail "grep could not read a source file under core/src (exit $grep_status)"
fi

copies=""
if [ -n "$all_defs" ]; then
  filter_status=0
  copies="$(printf '%s\n' "$all_defs" | grep -v "^$shared:")" || filter_status=$?
  if [ "$filter_status" -gt 1 ]; then
    fail "could not filter civil_from_days definitions (exit $filter_status)"
  fi
fi
[ -z "$copies" ] || fail "civil_from_days() defined outside $shared; delete the copy and call crate::civil::civil_from_days:
$copies"
[ -f "$shared" ] || fail "missing $shared"
grep -qE '^pub\(crate\) fn civil_from_days\(' "$shared" || fail "$shared no longer defines civil_from_days()"
printf 'civil-date self-check passed\n'
