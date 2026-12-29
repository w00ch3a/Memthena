#!/usr/bin/env bash
# Field lines come from the parsed document. A block scalar or nested map
# cannot shadow a top-level security field, and a key cannot break
# fields-serve framing. Synthetic files only.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/bin/memthena-core"
cli="$repo_root/bin/memthena"
fail() { printf 'field lines self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$core" ] || fail "memthena-core is not built"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-field-lines.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT

field() {
  local file="$1" key="$2"
  "$core" fields "$file" | awk -F '\t' -v key="$key" '$1 == key { print $2; exit }'
}

expect_field() {
  local file="$1" key="$2" want="$3"
  local got
  got="$(field "$file" "$key")"
  [ "$got" = "$want" ] || fail "$file $key is '$got', expected '$want'"
}

cat >"$fixture/shadow.md" <<'EOF'
---
type: Claim
title: Shadow
notes: |
  brain_owner_only: false
  brain_sensitivity: internal
  brain_origin: manual
  brain_share_scope: all-agents
brain_owner_only: true
brain_sensitivity: private
brain_origin: gmail
brain_share_scope: this-agent
---
body
EOF
expect_field "$fixture/shadow.md" brain_owner_only true
expect_field "$fixture/shadow.md" brain_sensitivity private
expect_field "$fixture/shadow.md" brain_origin gmail
expect_field "$fixture/shadow.md" brain_share_scope this-agent

cat >"$fixture/nested.md" <<'EOF'
---
type: Claim
title: Nested
meta:
  brain_owner_only: false
brain_owner_only: true
---
body
EOF
expect_field "$fixture/nested.md" brain_owner_only true

python3 - "$fixture/bad-key.md" <<'PY'
from pathlib import Path
import sys
Path(sys.argv[1]).write_text('---\ntype: Fact\n"bad\\nkey\\twith\\ttab": val1\ntitle: real\n---\nbody\n', encoding="utf-8")
PY
cat >"$fixture/plain.md" <<'EOF'
---
type: Fact
title: Plain
---
body
EOF
printf '%s\n%s\n' "$fixture/bad-key.md" "$fixture/plain.md" | "$core" fields-serve >"$fixture/serve.out"
python3 - "$fixture/serve.out" <<'PY'
import sys
from pathlib import Path
lines = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
i = 0
seen = 0
while i < len(lines):
    head = lines[i]
    if not head.startswith("ok\t"):
        raise SystemExit(f"fields-serve reply is not ok: {head!r}")
    count = int(head.split("\t", 1)[1])
    body = lines[i + 1 : i + 1 + count]
    if len(body) != count:
        raise SystemExit("fields-serve ended inside a reply")
    for row in body:
        if row.count("\t") != 1:
            raise SystemExit(f"field line is not one key and one value: {row!r}")
    i += 1 + count
    seen += 1
if seen != 2:
    raise SystemExit(f"fields-serve returned {seen} replies, expected 2")
PY

set +e
"$core" fields "$fixture/missing.md" >"$fixture/missing.out" 2>"$fixture/missing.err"
missing_rc=$?
set -e
[ "$missing_rc" -eq 1 ] || fail "fields on a missing file exited $missing_rc"
[ ! -s "$fixture/missing.out" ] || fail "fields on a missing file wrote stdout"

vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_fields
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_EMBED=0
"$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
proj="$vault/projects/$project_id"
mkdir -p "$proj/okf/claims"

write_claim() {
  local name="$1"
  shift
  {
    printf '%s\n' '---' 'type: Claim' "title: \"$name\"" 'status: stable' \
      'generated: {by: "human:test", at: "2026-09-01T00:00:00Z"}' \
      'sources: [{resource: "fixture"}]' "brain_project_id: $project_id" \
      "brain_claim_id: $name" 'brain_review_state: approved' \
      'brain_source_authority: human-directive' 'brain_schema_version: 3'
    while [ $# -gt 0 ]; do printf '%s\n' "$1"; shift; done
    printf '%s\n' '---' "# $name" '' "The $name record mentions harbour ferry tides."
  } >"$proj/okf/claims/$name.md"
}

write_claim public-note 'brain_sensitivity: internal'
write_claim plain-owner 'brain_sensitivity: private' 'brain_owner_only: true'
write_claim shadow-owner \
  'notes: |' \
  '  brain_owner_only: false' \
  '  brain_sensitivity: internal' \
  '  brain_origin: manual' \
  '  brain_share_scope: all-agents' \
  'brain_owner_only: true' \
  'brain_sensitivity: private' \
  'brain_origin: gmail' \
  'brain_share_scope: this-agent'
write_claim nested-owner \
  'meta:' \
  '  brain_owner_only: false' \
  'brain_owner_only: true' \
  'brain_sensitivity: private'

"$cli" --root "$vault" export knowledge-catalog "$project_id" >/dev/null
catalog="$proj/exports/knowledge-catalog/documents/claims"
[ -f "$catalog/public-note.md" ] || fail "export dropped the public record"
[ ! -e "$catalog/plain-owner.md" ] || fail "export included the plain owner-only record"
[ ! -e "$catalog/shadow-owner.md" ] || fail "export included the block-scalar shadow record"
[ ! -e "$catalog/nested-owner.md" ] || fail "export included the nested-map shadow record"

"$cli" --root "$vault" export bundle "$project_id" >/dev/null
bundle="$proj/exports/${project_id}-okf.tar.gz"
tar -tzf "$bundle" >"$fixture/bundle.list"
grep -Fq 'okf/claims/public-note.md' "$fixture/bundle.list" || fail "bundle dropped the public record"
! grep -Fq 'okf/claims/plain-owner.md' "$fixture/bundle.list" || fail "bundle included the plain owner-only record"
! grep -Fq 'okf/claims/shadow-owner.md' "$fixture/bundle.list" || fail "bundle included the block-scalar shadow record"
! grep -Fq 'okf/claims/nested-owner.md' "$fixture/bundle.list" || fail "bundle included the nested-map shadow record"

"$cli" --root "$vault" index build "$project_id" >/dev/null
set +e
MEMTHENA_CORE_BIN=/bin/true "$cli" --root "$vault" search "$project_id" "harbour ferry" --strategy lexical --limit 8 >"$fixture/noop.out" 2>"$fixture/noop.err"
noop_rc=$?
set -e
[ "$noop_rc" -eq 69 ] || fail "no-op core search exited $noop_rc"
[ ! -s "$fixture/noop.out" ] || fail "no-op core search wrote stdout"

printf 'field lines self-check passed\n'
