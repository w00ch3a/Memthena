#!/usr/bin/env bash
# One source for the skill text, one real count for the command list.
#  - skills/llm-brain/SKILL.md carries a generated copy of SKILL.md's shared
#    block; it drifted (0.17 never reached it) while both were edited by hand.
#  - "memthena help lists N commands" was kept in step by hand.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
fail() { printf 'skill-docs self-check: %s\n' "$*" >&2; exit 1; }

python3 scripts/sync-skill-sections.py --check || fail "skills/llm-brain/SKILL.md is stale; run: python3 scripts/sync-skill-sections.py"

actual="$(bin/memthena help | sed -n '/^Commands:/,$p' | sed -n 's/^  \([a-z][a-z-]*\) .*/\1/p' | grep -vx help | sort -u | wc -l | tr -d ' ')"
[ "$actual" -gt 0 ] || fail "could not count commands in 'memthena help'"
checked=0
for file in SKILL.md README.md skills/llm-brain/SKILL.md; do
  while IFS= read -r claimed; do
    checked=$((checked + 1))
    [ "$claimed" = "$actual" ] || fail "$file says 'memthena help lists $claimed commands' but help lists $actual; update the number"
  done < <(grep -oE 'lists [0-9]+ commands' "$file" | grep -oE '[0-9]+')
done
[ "$checked" -gt 0 ] || fail "no 'memthena help lists N commands' claim found to check; the check would pass for nothing"
printf 'skill-docs self-check passed (%s commands)\n' "$actual"
