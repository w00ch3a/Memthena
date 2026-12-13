#!/usr/bin/env bash
# lib/secret_patterns.py is the one secret detector. ce8b27b had to patch the
# same regex in every copy by hand and still missed one (memthena_s1), so a
# stale generated block or any hand-written copy fails.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
fail() { printf 'secret-patterns self-check: %s\n' "$*" >&2; exit 1; }

python3 scripts/sync-secret-patterns.py --check || fail "generated secret-pattern blocks are stale"

# Fingerprints of the detector bodies. Two files keep their own, different
# screens and are capped at the lines they have today:
#   lib/memthena_extract.py SECRET_HINT: a looser prefix hint that only skips
#     auto-extraction, never a disclosure decision.
#   integrations/hermes/llm-brain/__init__.py SENSITIVE_RE: redaction inside
#     the Hermes plugin, which ships alone without lib/ (package-hermes-plugin.sh).
fingerprint='xox\[baprs\]|gh\[pousr\]|AKIA\[0-9A-Z\]|PRIVATE KEY-----'
allowed() {
  case "$1" in
    lib/memthena_extract.py) printf 1 ;;
    integrations/hermes/llm-brain/__init__.py) printf 2 ;;
    *) printf 0 ;;
  esac
}
bad=""
while IFS= read -r file; do
  [ -f "$file" ] || continue
  case "$file" in lib/secret_patterns.py|tests/*|docs/*|*.md|bin/llm-brain) continue ;; esac
  n="$(awk '/# >>> generated: secret-patterns/ { skip = 1; next } /# <<< generated: secret-patterns/ { skip = 0; next } !skip' "$file" | grep -cE -- "$fingerprint" || true)"
  [ "$n" -le "$(allowed "$file")" ] || bad="$bad
  $file: $n line(s) with a secret-detector pattern (allowed $(allowed "$file"))"
done < <(git ls-files)
[ -z "$bad" ] || fail "secret regex copied outside lib/secret_patterns.py; import SECRET / SECRET_BYTES / DETECTORS from it, or add a generated block to scripts/sync-secret-patterns.py:$bad"

# The shell scanner and the Python module give the same verdicts.
work="$(mktemp -d "${TMPDIR:-/tmp}/memthena-secret-patterns.XXXXXX")"; trap 'rm -rf "$work"' EXIT
tail16="$(printf 'Q%.0s' 1 2 3 4)7f3K9pLmN2xR8vT4wY6z"
cases=("sk-${tail16}" "task-${tail16}" "aws AKIA$(printf 'ABCD%.0s' 1 2 3 4)" "ghp_${tail16}" "xoxb-${tail16}" "api_key = ${tail16}" "password:" "plain text")
i=0
for line in "${cases[@]}"; do
  i=$((i + 1)); printf '%s\n' "$line" >"$work/$i"
  shell_rc=0; MEMTHENA_ROOT="$work/vault" bin/memthena doctor secret-scan "$work/$i" >/dev/null 2>&1 || shell_rc=$?
  py="$(python3 -c 'import sys; sys.path.insert(0, "lib"); import secret_patterns as s; print(2 if s.SECRET.search(open(sys.argv[1]).read()) else 0)' "$work/$i")"
  [ "$shell_rc" = "$py" ] || fail "shell and Python disagree on case $i: shell rc=$shell_rc python=$py"
done
printf 'secret-patterns self-check passed\n'
