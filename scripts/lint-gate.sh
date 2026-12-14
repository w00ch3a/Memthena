#!/usr/bin/env bash
# The linters the suppression comments (noqa, type: ignore, shellcheck disable)
# are written for. Versions are pinned in requirements-lint.txt.
#   ruff        E402, E9, F, RUF100 (RUF100 fails on a noqa that suppresses nothing)
#   mypy        only the suppression findings: an unused or code-less "type: ignore"
#   shell lint  shellcheck, errors only, on every tracked shell script
# Set CI=true to make a missing tool a failure; locally it is skipped with a warning.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"

status=0
need() {
  command -v "$1" >/dev/null 2>&1 && return 0
  if [ "${CI:-}" = true ]; then
    printf 'lint-gate: %s is required in CI (pip install -r requirements-lint.txt)\n' "$1" >&2
    status=1
  else
    printf 'lint-gate: %s not installed, skipping (pip install -r requirements-lint.txt)\n' "$1" >&2
  fi
  return 1
}

if need ruff; then
  ruff check --no-cache . || status=1
fi

if need mypy; then
  work="$(mktemp -d "${TMPDIR:-/tmp}/memthena-lint.XXXXXX")"
  trap 'rm -rf "$work"' EXIT
  cp integrations/hermes/llm-brain/__init__.py "$work/hermes_llm_brain.py"
  mypy --config-file mypy.ini --no-error-summary lib/*.py "$work/hermes_llm_brain.py" >"$work/mypy.out" 2>&1 || true
  if grep -E '\[(unused-ignore|ignore-without-code)\]' "$work/mypy.out"; then
    printf 'lint-gate: a "type: ignore" suppresses nothing or names no error code; remove it or add the code, e.g. # type: ignore[arg-type]\n' >&2
    status=1
  fi
fi

if need shellcheck; then
  files=(bin/memthena)
  cmp -s bin/memthena bin/llm-brain 2>/dev/null || files+=(bin/llm-brain)
  while IFS= read -r f; do files+=("$f"); done < <(git ls-files 'hooks/*.sh' 'scripts/*.sh' 'tests/*.sh')
  shellcheck -S error "${files[@]}" || status=1
fi

[ "$status" = 0 ] && printf 'lint-gate: ok\n'
exit "$status"
