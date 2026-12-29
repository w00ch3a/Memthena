#!/usr/bin/env bash
# The shared test helpers live only in tests/lib/self-check-helpers.sh.
# A test that defines one of them again fails here; source that file instead.
# Helpers that only share a name but do something else (for example the
# workspace-scoped b(), or rec() with a different signature) are not copies.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
shared=tests/lib/self-check-helpers.sh

die() { printf 'test-helpers self-check: %s\n' "$*" >&2; exit 1; }

[ -f "$shared" ] || die "missing $shared"

# name, and a fixed string that identifies the shared helper's body.
# The body and this string are compared with whitespace removed, with
# ${name} written as $name, with a leading "function NAME" written as
# "NAME()", and with ";" removed, so a copy laid out differently is still caught.
rules=(
  'b|b() { "$cli" --root "$vault" "$@"; }'
  'rec|"brain_project_id: $pid" "brain_claim_id: $1"'
  'episode|ingest-source "$pid"'
  'cand|brain_provider_id: memthena-extractor'
  'submit|reflect submit "$pid"'
  'rec_for|grep -rlF -- "$1" "$pdir/okf/claims"'
  'remove_test_fixture|MEMTHENA_KEEP_TEST_FIXTURE'
  'cleanup|cleanup() { [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }'
  'contains|grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"'
  'not_contains|! grep -Fq -- "$2" <<<"$1" || fail "unexpected: $2"'
  'pe_prefix|comment) printf'
  'pe_capture|prefixed-comment:comment:bob:COMMENTWORD'
  'pe_reset|rm -rf "$pe_vault" "$fixture/pe-cache"'
  'pe_expect|bridge recall --source-root "$pe_ws" --project-id proj_pe'
)

norm() {
  tr -d '[:space:]' | sed -E \
    -e 's/\$\{([A-Za-z_][A-Za-z0-9_]*)\}/$\1/g' \
    -e 's/^function([A-Za-z_][A-Za-z0-9_]*)\(\)/\1()/' \
    -e 's/^function([A-Za-z_][A-Za-z0-9_]*)\{/\1(){/' \
    -e 's/;//g'
}

# Every tests/*.sh, tracked or not. Inside a git checkout, list with git and
# fail if git fails. Outside one (a git archive extract or a source tarball),
# list the directory, so the check never passes just because it scanned nothing.
# NUL-separated names, so a quote or a newline in a file name is still scanned.
# Command substitution drops NUL, so the list is kept in a temp file.
list_tmp="$(mktemp "${TMPDIR:-/tmp}/test-helpers-list.XXXXXX")" || die "mktemp failed"
trap 'rm -f "$list_tmp"' EXIT
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  git ls-files -z --cached --others --exclude-standard -- 'tests/*.sh' > "$list_tmp" || die "git ls-files failed"
else
  find tests -maxdepth 1 -type f -name '*.sh' -print0 > "$list_tmp" || die "could not list tests/*.sh"
fi
[ -s "$list_tmp" ] || die "no tests/*.sh files found"

bad=""
report() { bad="$bad
  $1"; }

while IFS= read -r -d '' f; do
  [ "$f" = "$shared" ] && continue
  [ -f "$f" ] || continue
  for rule in ${rules[@]+"${rules[@]}"}; do
    n="${rule%%|*}"; sig="${rule#*|}"
    # function body: from the definition line to the closing brace (or the same line)
    body="$(awk -v n="$n" '
      $0 ~ "^[[:space:]]*(function[[:space:]]+" n "([[:space:]]*\\([[:space:]]*\\))?|" n "[[:space:]]*\\([[:space:]]*\\))" { inside = 1; NR_START = NR }
      inside { print }
      inside && /^[[:space:]]*}[[:space:]]*$/ { inside = 0 }
      inside && NR_START != NR && /^[A-Za-z_][A-Za-z0-9_]*\(\)/ { inside = 0 }
    ' "$f")"
    [ -n "$body" ] || continue
    nbody="$(printf '%s\n' "$body" | norm)"
    nsig="$(printf '%s\n' "$sig" | norm)"
    case "$nbody" in
      *"$nsig"*) report "$f defines $n(), a copy of the shared helper" ;;
    esac
  done
done < "$list_tmp"

for rule in ${rules[@]+"${rules[@]}"}; do
  n="${rule%%|*}"
  [ "$n" = cleanup ] && continue
  grep -qE "^$n\(\)" "$shared" || report "$shared no longer defines $n()"
done

if [ -n "$bad" ]; then
  printf 'test-helpers self-check: shared test helpers redefined; delete the copy and source tests/lib/self-check-helpers.sh:%s\n' "$bad" >&2
  exit 1
fi
printf 'test-helpers self-check passed\n'
