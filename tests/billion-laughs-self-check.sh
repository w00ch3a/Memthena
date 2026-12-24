#!/usr/bin/env bash
# Nested YAML aliases must fail closed instead of expanding until the process dies.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/bin/memthena-core"
fail() { printf 'billion-laughs self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$core" ] || fail "memthena-core is not built"
fixture="$repo_root/tests/fixtures/billion-laughs.md"
[ -f "$fixture" ] || fail "billion-laughs fixture missing"
parsed="$("$core" parse "$fixture")"
case "$parsed" in
  *$'\t'err$'\t'*) ;;
  *) fail "core parsed the billion-laughs fixture: $parsed" ;;
esac
if "$core" fields "$fixture" >/dev/null 2>&1; then
  fail "core fields accepted the billion-laughs fixture"
fi
answer="$(python3 "$repo_root/lib/memory_lineage.py" principal-visible --principal - --path "$fixture")"
[ "$answer" = 0 ] || fail "unnamed caller saw the billion-laughs fixture"

# Deep and wide bombs: a 10-level, 9-wide chain used to hang the cost check.
work="$(mktemp -d "${TMPDIR:-/tmp}/memthena-billion-laughs.XXXXXX")"
# timeout(1) is not on a stock macOS. Exit 124 means the time limit was hit.
run_limited() {
  python3 -c 'import subprocess, sys
try:
    sys.exit(subprocess.run(sys.argv[2:], timeout=float(sys.argv[1])).returncode)
except subprocess.TimeoutExpired:
    sys.exit(124)
' "$@"
}
trap 'rm -rf "$work"' EXIT
write_bomb() {
  local levels="$1" width="$2" out="$3" level item
  {
    printf -- '---\n'
    printf 'a0: &a0 ['
    item=0; while [ "$item" -lt "$width" ]; do printf '%sx' "$([ "$item" = 0 ] || printf ', ')"; item=$((item + 1)); done
    printf ']\n'
    level=1
    while [ "$level" -lt "$levels" ]; do
      printf 'a%s: &a%s [' "$level" "$level"
      item=0; while [ "$item" -lt "$width" ]; do printf '%s*a%s' "$([ "$item" = 0 ] || printf ', ')" "$((level - 1))"; item=$((item + 1)); done
      printf ']\n'
      level=$((level + 1))
    done
    printf 'title: bomb\nbrain_principal: alice\n---\nbody\n'
  } >"$out"
}
for shape in 10:9 12:9 20:9 30:4 11:3; do
  bomb="$work/bomb-${shape/:/-}.md"
  write_bomb "${shape%%:*}" "${shape##*:}" "$bomb"
  for command in fields parse; do
    set +e
    run_limited 5 "$core" "$command" "$bomb" >"$work/out" 2>"$work/err"
    rc=$?
    set -e
    [ "$rc" -ne 124 ] || fail "$command hung on the $shape alias bomb"
    if [ "$command" = fields ]; then
      [ "$rc" -ne 0 ] || fail "fields accepted the $shape alias bomb"
    else
      case "$(cat "$work/out")" in
        *$'\t'err$'\t'*|*'"ok":false'*) ;;
        *) fail "parse accepted the $shape alias bomb: $(cat "$work/out")" ;;
      esac
    fi
  done
  answer="$(run_limited 5 python3 "$repo_root/lib/memory_lineage.py" principal-visible --principal - --path "$bomb")" || fail "principal-visible failed on the $shape alias bomb"
  [ "$answer" = 0 ] || fail "unnamed caller saw the $shape alias bomb"
done

# Generated deep or wide alias graphs must finish in bounded time, and a
# small alias must still parse.
python3 - "$work" <<'PY'
import random, sys
from pathlib import Path
work = Path(sys.argv[1])
rng = random.Random(20261224)
for n in range(40):
    levels = rng.randint(1, 16)
    lines = []
    for level in range(levels):
        width = rng.randint(1, 9)
        items = []
        for _ in range(width):
            if level > 0 and rng.random() < 0.75:
                items.append("*a%d" % rng.randrange(level))
            else:
                items.append("x")
        lines.append("a%d: &a%d [%s]" % (level, level, ", ".join(items)))
    (work / ("gen-%02d.md" % n)).write_text("---\n" + "\n".join(lines) + "\n---\nbody\n", encoding="utf-8")
PY
for generated in "$work"/gen-*.md; do
  set +e
  run_limited 5 "$core" fields "$generated" >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -ne 124 ] || fail "fields hung on generated alias graph $generated"
done
printf -- '---\nbase: &b alice\nbrain_principal: *b\n---\nbody\n' >"$work/small.md"
"$core" fields "$work/small.md" | grep -q "^brain_principal$(printf '\t')alice$" || fail "small alias no longer parses"
printf 'billion-laughs self-check passed\n'
