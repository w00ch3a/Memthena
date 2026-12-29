#!/usr/bin/env bash
# Two packs for different tasks over the same vault share a leading byte
# prefix covering the stable section. The task recall that follows is unchanged
# in content: selected memory, provenance and retrieval metadata stay present.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-cache-pack.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'cache-stable-pack self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_EMBED=0 MEMTHENA_UPDATE=0
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"
git -C "$ws" init -q
pid=proj_cache_pack
"$cli" --root "$vault" project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"

claim() {
  local id="$1" title="$2" body="$3"
  cat >"$pdir/okf/claims/$id.md" <<EOF
---
type: Claim
title: $title
status: stable
brain_project_id: $pid
brain_claim_id: $id
brain_review_state: approved
brain_sensitivity: internal
brain_loading_temperature: warm
brain_source_authority: repository
---
# $title

$body
EOF
}
claim claim_alpha 'Alpha billing window' 'The alpha billing window closes at dusk.'
claim claim_beta 'Beta ferry timetable' 'The beta ferry leaves the north pier hourly.'

pack_file() { sed -n 's/.*file=\([^ ]*\).*/\1/p'; }
a="$("$cli" --root "$vault" pack build "$pid" --agent generic --task 'alpha billing window' --strategy lexical --budget-tokens 400 | pack_file)"
b="$("$cli" --root "$vault" pack build "$pid" --agent generic --task 'beta ferry timetable' --strategy lexical --budget-tokens 400 | pack_file)"
[ -f "$a" ] && [ -f "$b" ] || fail 'pack files missing'
grep -Fq '## Stable Context' "$a" || fail 'stable section missing'
grep -Fq '## Task Recall' "$a" || fail 'task recall marker missing'
grep -Fq 'Alpha billing window' "$a" || fail 'pack A lost selected memory'
grep -Fq 'Beta ferry timetable' "$b" || fail 'pack B lost selected memory'
grep -Fq 'Source hash:' "$a" || fail 'pack A lost provenance'
grep -Fq 'brain_retrieval: lexical' "$a" || fail 'pack A lost retrieval metadata'
grep -Fq 'Task: alpha billing window' "$a" || fail 'pack A lost task line'
grep -Fq 'Task: beta ferry timetable' "$b" || fail 'pack B lost task line'

python3 - "$a" "$b" <<'PY' || fail 'packs do not share a stable leading prefix'
import sys
a, b = open(sys.argv[1], 'rb').read(), open(sys.argv[2], 'rb').read()
n = 0
while n < len(a) and n < len(b) and a[n] == b[n]:
    n += 1
prefix = a[:n]
if b'Stable Context' not in prefix:
    raise SystemExit('common prefix does not cover the stable section')
if b'Task Recall' not in prefix:
    raise SystemExit('common prefix stopped before the end of the stable section')
if b'alpha billing' in prefix.lower() or b'beta ferry' in prefix.lower():
    raise SystemExit('query text leaked into the stable prefix')
if b'alpha billing window' in prefix or b'beta ferry timetable' in prefix:
    raise SystemExit('query-dependent task bytes leaked into the stable prefix')
print('prefix_bytes=%d' % n)
PY
printf 'cache-stable-pack self-check passed\n'
