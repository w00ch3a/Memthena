#!/usr/bin/env bash
# Code comments describe the code as it is now. Changelog tags (a day, a month and
# an issue number) belong in git history, CHANGELOG.md and docs/releases/.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
offenders="$(git ls-files -- bin hooks lib scripts adapters integrations neural-expansion tests models evals |
  grep -Ev '^tests/fixtures/|\.(md|json|jsonl|txt|tsv|csv|ya?ml|html|bin|onnx|png|svg)$' |
  while IFS= read -r f; do [ -f "$f" ] && printf '%s\0' "$f"; done |
  xargs -0 grep -nIE '(^|[[:space:]])(#|//)([[:space:]].*)?[^0-9][0-9]{1,2} (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\b' || true)"
if [ -n "$offenders" ]; then
  printf 'dated-comments self-check: comment carries a date tag; say what the code does now and put the history in the commit message or CHANGELOG.md:\n%s\n' "$offenders" >&2
  exit 1
fi
printf 'dated-comments self-check passed\n'
