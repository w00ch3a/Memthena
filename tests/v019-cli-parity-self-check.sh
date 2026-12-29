#!/usr/bin/env bash
# Current CLI must match the v0.19.0 oracle on a synthetic vault.
# Paths, VERSION, and the generation name are the only allowed differences.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fail() { printf 'v0.19.0 cli parity self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$repo_root/bin/memthena-core" ] || fail "memthena-core is not built"
# shellcheck source=tests/v019-oracle.sh
. "$repo_root/tests/v019-oracle.sh"
v019_prepare "$repo_root" || fail "v0.19.0 oracle is unavailable"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-v019-cli.XXXXXX")"
trap 'rm -rf "$fixture"; v019_cleanup' EXIT
vault="$fixture/vault"; vault19="$fixture/vault19"; ws="$fixture/workspace"; project_id=proj_v019
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_EMBED=0
MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
proj="$vault/projects/$project_id"
mkdir -p "$proj/okf/claims"
cat >"$proj/okf/claims/rec-1.md" <<EOF
---
type: Claim
title: NAS backup drive schedule
status: stable
brain_project_id: $project_id
brain_claim_id: rec-1
brain_review_state: approved
brain_sensitivity: internal
brain_source_authority: repository
brain_schema_version: 3
---
# NAS backup drive schedule

The nas backup drive schedule mentions harbour ferry tides.
EOF
MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" index build "$project_id" >/dev/null
cp -a "$vault" "$vault19"
MEMTHENA_CACHE_DIR="$fixture/cache19" "$V019_ROOT/bin/memthena" --root "$vault19" index build "$project_id" >/dev/null

normalize() {
  local src="$1" dest="$2"
  sed -e "s|$vault19|VAULT|g" -e "s|$vault|VAULT|g" \
    -e 's/version=0\.[0-9.]* /version=VERSION /' \
    -e 's/ core=[^ ]*//' \
    -e 's/generation=gen_[^ ]*/generation=GEN/' \
    -e '/^pack=/s/-[0-9a-f]*\.md bytes=[0-9]*/-HASH.md bytes=N/' \
    "$src" >"$dest"
}

same() {
  local name="$1"; shift
  local nrc=0 orc=0
  set +e
  MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" "$@" >"$fixture/$name.new.out" 2>"$fixture/$name.new.err"
  nrc=$?
  MEMTHENA_CACHE_DIR="$fixture/cache19" "$V019_ROOT/bin/memthena" --root "$vault19" "$@" >"$fixture/$name.old.out" 2>"$fixture/$name.old.err"
  orc=$?
  set -e
  [ "$nrc" = "$orc" ] || fail "$name: rc $nrc vs v0.19.0 $orc"
  normalize "$fixture/$name.new.out" "$fixture/$name.new.norm"
  normalize "$fixture/$name.old.out" "$fixture/$name.old.norm"
  cmp -s "$fixture/$name.new.norm" "$fixture/$name.old.norm" || fail "$name: stdout differs from v0.19.0"
}

same lexical search "$project_id" "nas backup" --strategy lexical --limit 8
same lexical-limit search "$project_id" "nas backup" --limit 8 --strategy lexical
same hybrid search "$project_id" "nas backup" --strategy hybrid --limit 8
same lint lint --project "$project_id"
same brief brief "$project_id"
same review review list "$project_id"
same detect project detect
same help --help
same doctor doctor --no-audit-replay "$vault"
same status index status "$project_id"
printf 'nas backup\n' >"$fixture/query.txt"
same recall bridge recall --source-root "$ws" --project-id "$project_id" --query-file "$fixture/query.txt" --strategy lexical
same pack pack build "$project_id" --task "nas backup" --strategy lexical
new_pack="$(find "$vault/projects/$project_id/context-packs" -name '*.md' -print -quit)"
old_pack="$(find "$vault19/projects/$project_id/context-packs" -name '*.md' -print -quit)"
[ -n "$new_pack" ] && [ -n "$old_pack" ] || fail "pack file missing"
grep -Fq '## Stable Context' "$new_pack" || fail "new pack lacks the stable prefix"
# The stable prefix is charged to the budget and folded into the hash.
new_tail="$(sed -n '/^# .* Context Pack$/,$p' "$new_pack" | sed -e 's/about [0-9]* tokens/about N tokens/' -e 's/^Actual bytes: [0-9]*/Actual bytes: N/')"
old_tail="$(sed -n '/^# .* Context Pack$/,$p' "$old_pack" | sed -e 's/about [0-9]* tokens/about N tokens/' -e 's/^Actual bytes: [0-9]*/Actual bytes: N/')"
[ "$new_tail" = "$old_tail" ] || fail "pack file differs from v0.19.0"

new_ix="$(MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" index path "$project_id")"
old_ix="$(MEMTHENA_CACHE_DIR="$fixture/cache19" "$V019_ROOT/bin/memthena" --root "$vault19" index path "$project_id")"
for name in documents.tsv terms.tsv graph.tsv manifest.tsv evidence-lexical.tsv; do
  cmp -s "$new_ix/$name" "$old_ix/$name" || fail "index $name differs from v0.19.0"
done
printf 'v0.19.0 cli parity self-check passed\n'
