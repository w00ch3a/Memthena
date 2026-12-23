#!/usr/bin/env bash
# Ranked lexical paths from the Rust core must match the Python scorer
# on a synthetic vault.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fail() { printf 'search parity self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$repo_root/bin/memthena-core" ] || fail "memthena-core is not built"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-search-parity.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_parity
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_EMBED=0
"$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
proj="$vault/projects/$project_id"
mkdir -p "$proj/okf/claims"
for n in 1 2 3 4 5 6 7 8; do
  cat >"$proj/okf/claims/rec-$n.md" <<EOF
---
type: Claim
title: NAS backup drive schedule $n
status: stable
brain_project_id: $project_id
brain_claim_id: rec-$n
brain_review_state: approved
brain_sensitivity: internal
brain_source_authority: repository
brain_schema_version: 3
---
# NAS backup drive schedule $n

The nas backup drive schedule item $n mentions harbour ferry tides.
EOF
done
"$cli" --root "$vault" index build "$project_id" >/dev/null
queries=("nas backup drive schedule" "harbour ferry" "drive schedule" "nas-missing-token")
for query in "${queries[@]}"; do
  "$cli" --root "$vault" search "$project_id" "$query" --strategy lexical --limit 8 >"$fixture/new.out"
  MEMTHENA_CORE=0 "$cli" --root "$vault" search "$project_id" "$query" --strategy lexical --limit 8 >"$fixture/old.out"
  cut -f1 "$fixture/new.out" >"$fixture/new.paths"
  cut -f1 "$fixture/old.out" >"$fixture/old.paths"
  cmp -s "$fixture/new.paths" "$fixture/old.paths" || fail "ranked paths differ for query: $query"
done
printf 'search parity self-check passed\n'
