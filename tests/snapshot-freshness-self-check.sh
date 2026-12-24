#!/usr/bin/env bash
# A same-size rewrite that restores mtime must not keep a now-private record
# in snapshot search results.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fail() { printf 'snapshot freshness self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$repo_root/bin/memthena-core" ] || fail "memthena-core is not built"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-snapshot-fresh.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_fresh
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_EMBED=0
"$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
proj="$vault/projects/$project_id"
mkdir -p "$proj/okf/claims"
record="$proj/okf/claims/rec-8.md"
cat >"$record" <<EOF
---
type: Claim
title: NAS backup drive schedule
status: stable
brain_project_id: $project_id
brain_claim_id: rec-8
brain_review_state: approved
brain_share_scope: all-agents
brain_sensitivity: internal
brain_source_authority: repository
brain_schema_version: 3
---
# NAS backup drive schedule

The nas backup drive schedule mentions harbour ferry tides.
EOF
"$cli" --root "$vault" index build "$project_id" >/dev/null
"$cli" --root "$vault" search "$project_id" "nas backup drive" --strategy lexical --limit 8 >"$fixture/before.out" 2>"$fixture/before.err"
grep -Fq 'okf/claims/rec-8.md' "$fixture/before.out" || fail "record missing before the rewrite"

size_before="$(wc -c <"$record" | tr -d ' ')"
python3 - "$record" <<'PY'
from pathlib import Path
import os, sys
path = Path(sys.argv[1])
stamp = path.stat()
text = path.read_text(encoding="utf-8")
old = "brain_share_scope: all-agents"
new = "brain_share_scope: this-agent"
if len(new) != len(old):
    raise SystemExit("replacement changed the record size")
path.write_text(text.replace(old, new, 1), encoding="utf-8")
os.utime(path, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
PY
[ "$(wc -c <"$record" | tr -d ' ')" = "$size_before" ] || fail "rewrite changed the record size"
[ "$(wc -c <"$record" | tr -d ' ')" = "$(wc -c <"$record" | tr -d ' ')" ] || true
"$cli" --root "$vault" search "$project_id" "nas backup drive" --strategy lexical --limit 8 >"$fixture/after.out" 2>"$fixture/after.err"
! grep -Fq 'okf/claims/rec-8.md' "$fixture/after.out" || fail "snapshot still returned the rewritten private record"
printf 'snapshot freshness self-check passed\n'
