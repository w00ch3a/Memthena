#!/usr/bin/env bash
# QUICK_GATE_TIMEOUT accepts only a decimal integer from 1 to 3600.
# 00 and 000 are rejected because GNU timeout treats 0 as no limit.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
script="$root/scripts/quick-gate.sh"
snippet="$(awk '/^test_timeout=/{on=1} on{print} on && /^esac$/{exit}' "$script")"
case "$snippet" in *test_timeout=*) ;; *) echo "quick-gate-timeout: could not extract timeout validation" >&2; exit 1 ;; esac

check() { # input expected
  local got
  got="$(QUICK_GATE_TIMEOUT="$1" bash -c "$snippet"'
printf "%s" "$test_timeout"')"
  if [ "$got" != "$2" ]; then
    echo "quick-gate-timeout: input [$1] gave [$got], want [$2]" >&2
    exit 1
  fi
}

check '' 600
check 0 600
check 00 600
check 000 600
check 08 600
check 010 600
check -1 600
check ' 5' 600
check 5.5 600
check abc 600
check 1e3 600
check +5 600
check 0x10 600
check 3601 600
check 9999 600
check 10000 600
check 1 1
check 2 2
check 600 600
check 3600 3600

echo 'quick-gate-timeout self-check passed'
