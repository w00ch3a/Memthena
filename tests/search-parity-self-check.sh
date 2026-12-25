#!/usr/bin/env bash
# Current lexical search must match the v0.19.0 oracle on the same vault.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fail() { printf 'search parity self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$repo_root/bin/memthena-core" ] || fail "memthena-core is not built"
# shellcheck source=tests/v019-oracle.sh
. "$repo_root/tests/v019-oracle.sh"
v019_prepare "$repo_root" || fail "v0.19.0 oracle is unavailable"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-search-parity.XXXXXX")"
trap 'rm -rf "$fixture"; v019_cleanup' EXIT
vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_parity
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_EMBED=0
MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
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
MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" index build "$project_id" >/dev/null
cp -a "$vault" "$fixture/vault19"
MEMTHENA_CACHE_DIR="$fixture/cache19" v019 --root "$fixture/vault19" index build "$project_id" >/dev/null
queries=("nas backup drive schedule" "harbour ferry" "drive schedule" "nas-missing-token")
for query in ${queries[@]+"${queries[@]}"}; do
  MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$project_id" "$query" --strategy lexical --limit 8 >"$fixture/new.out"
  MEMTHENA_CACHE_DIR="$fixture/cache19" v019 --root "$fixture/vault19" search "$project_id" "$query" --strategy lexical --limit 8 >"$fixture/old.out"
  cmp -s "$fixture/new.out" "$fixture/old.out" || fail "lexical output differs from v0.19.0 for query: $query"
  MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$project_id" "$query" --limit 8 --strategy lexical >"$fixture/miss.out"
  cmp -s "$fixture/miss.out" "$fixture/old.out" || fail "non-snapshot lexical output differs from v0.19.0 for query: $query"
done
printf 'search parity self-check passed\n'
