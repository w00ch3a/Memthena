#!/usr/bin/env bash
# The shared test helpers live only in tests/lib/self-check-helpers.sh.
# A test that defines one of them again fails here; source that file instead.
# Helpers that only share a name but do something else (for example the
# workspace-scoped b(), or rec() with a different signature) are not copies.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
shared=tests/lib/self-check-helpers.sh

# name, and a fixed string that identifies the shared helper's body
rules=(
  'b|b() { "$cli" --root "$vault" "$@"; }'
  'rec|"brain_project_id: $pid" "brain_claim_id: $1"'
  'episode|ingest-source "$pid"'
  'cand|brain_provider_id: memthena-extractor'
  'submit|reflect submit "$pid"'
  'rec_for|grep -rlF -- "$1" "$pdir/okf/claims"'
  'remove_test_fixture|MEMTHENA_KEEP_TEST_FIXTURE'
)

bad=""
report() { bad="$bad
  $1"; }

while IFS= read -r f; do
  [ "$f" = "$shared" ] && continue
  for rule in "${rules[@]}"; do
    n="${rule%%|*}"; sig="${rule#*|}"
    # function body: from the definition line to the closing brace (or the same line)
    body="$(awk -v n="$n" '
      $0 ~ "^[[:space:]]*(function[[:space:]]+)?" n "[[:space:]]*\\([[:space:]]*\\)" { inside = 1; NR_START = NR }
      inside { print }
      inside && /^[[:space:]]*}[[:space:]]*$/ { inside = 0 }
      inside && NR_START != NR && /^[A-Za-z_][A-Za-z0-9_]*\(\)/ { inside = 0 }
    ' "$f")"
    if [ -n "$body" ] && printf '%s\n' "$body" | grep -qF -- "$sig"; then
      report "$f defines $n(), a copy of the shared helper"
    fi
  done
  if grep -qE '^[[:space:]]*cleanup\(\)[[:space:]]*\{[[:space:]]*\[[[:space:]]*"\$\{MEMTHENA_KEEP_TEST_FIXTURE:-0\}"[[:space:]]*=[[:space:]]*1[[:space:]]*\][[:space:]]*\|\|[[:space:]]*rm -rf "\$fixture";[[:space:]]*\}[[:space:]]*$' "$f"; then
    report "$f defines cleanup(), a copy of remove_test_fixture"
  fi
done < <(git ls-files 'tests/*.sh' | sort -u)

for rule in "${rules[@]}"; do
  n="${rule%%|*}"
  grep -qE "^$n\(\)" "$shared" || report "$shared no longer defines $n()"
done

if [ -n "$bad" ]; then
  printf 'test-helpers self-check: shared test helpers redefined; delete the copy and source tests/lib/self-check-helpers.sh:%s\n' "$bad" >&2
  exit 1
fi
printf 'test-helpers self-check passed\n'