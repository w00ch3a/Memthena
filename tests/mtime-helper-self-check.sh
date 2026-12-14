#!/usr/bin/env bash
# One portable mtime helper. Raw `stat -f` / `stat -c` / `date -r` mtime
# probes are where the GNU-vs-BSD trap lives (0a06ea6 fixed it in one copy and
# left the other), so only file_mtime() in bin/memthena may run them.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
fail() { printf 'mtime-helper self-check: %s\n' "$*" >&2; exit 1; }

[ "$(grep -c '^file_mtime() {' bin/memthena)" = 1 ] || fail "bin/memthena must define file_mtime() exactly once"
offenders="$(
  for f in bin/memthena hooks/*.sh scripts/*.sh scripts/memthena scripts/llm-brain; do
    [ -f "$f" ] || continue
    awk -v file="$f" '
      /^file_mtime\(\) \{/ { inside = 1; next }
      inside && /^}/ { inside = 0; next }
      inside { next }
      /^[[:space:]]*#/ { next }
      /(^|[^[:alnum:]_])g?stat[[:space:]]+(-[[:alpha:]]*[cf][[:space:]]*["\047]?%[YmW]|--format|--printf|-L?[[:space:]]+-c)|(^|[^[:alnum:]_])g?date[[:space:]]+-r[[:space:]]/ {
        printf "%s:%d: %s\n", file, NR, $0
      }
    ' "$f"
  done
)"
[ -z "$offenders" ] || fail "raw mtime probe outside file_mtime(); call file_mtime \"PATH\" instead:
$offenders"
printf 'mtime-helper self-check passed\n'
