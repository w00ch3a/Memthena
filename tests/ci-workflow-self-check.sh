#!/usr/bin/env bash
# The gate has to run on every push and pull request, on Linux and macOS.
# d956209 deleted the only workflow; this fails if that happens again.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
workflow="$repo_root/.github/workflows/gate.yml"
fail() { printf 'ci-workflow self-check: %s\n' "$*" >&2; exit 1; }

[ -f "$workflow" ] || fail ".github/workflows/gate.yml is missing; restore it so CI runs scripts/quick-gate.sh"
grep -Eq '^[[:space:]]*-?[[:space:]]*run:[[:space:]]*bash scripts/quick-gate\.sh[[:space:]]*$' "$workflow" ||
  fail "gate.yml must run 'bash scripts/quick-gate.sh' (the same command as a local run)"
for os in ubuntu-latest macos-latest; do
  grep -Eq "os:.*\b$os\b" "$workflow" || fail "gate.yml matrix must include $os"
done
grep -Eq '^[[:space:]]*pull_request:' "$workflow" || fail "gate.yml must run on pull_request"
grep -Eq 'fetch-depth:[[:space:]]*0' "$workflow" || fail "gate.yml needs fetch-depth: 0 (upgrade-from-previous-self-check needs the v0.7.6 tag)"
printf 'ci-workflow self-check passed\n'
