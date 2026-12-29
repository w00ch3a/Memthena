#!/usr/bin/env bash
# Snapshot argv, non-snapshot argv, and the v0.19.0 oracle must agree.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fail() { printf 'search path matrix self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$repo_root/bin/memthena-core" ] || fail "memthena-core is not built"
# shellcheck source=tests/v019-oracle.sh
. "$repo_root/tests/v019-oracle.sh"
v019_prepare "$repo_root" || fail "v0.19.0 oracle is unavailable"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-search-matrix.XXXXXX")"
trap 'rm -rf "$fixture"; v019_cleanup' EXIT
vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_matrix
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
cp -a "$vault" "$fixture/vault19"
MEMTHENA_CACHE_DIR="$fixture/cache19" v019 --root "$fixture/vault19" index build "$project_id" >/dev/null

run_pair() {
  local name="$1"; shift
  local snap_rc=0 miss_rc=0 old_rc=0
  set +e
  env MEMTHENA_CACHE_DIR="$fixture/cache" "$@" "$cli" --root "$vault" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/$name.snap.out" 2>"$fixture/$name.snap.err"
  snap_rc=$?
  env MEMTHENA_CACHE_DIR="$fixture/cache" "$@" "$cli" --root "$vault" search "$project_id" "nas backup" --limit 8 --strategy lexical >"$fixture/$name.miss.out" 2>"$fixture/$name.miss.err"
  miss_rc=$?
  env MEMTHENA_CACHE_DIR="$fixture/cache19" "$@" "$V019_ROOT/bin/memthena" --root "$fixture/vault19" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/$name.old.out" 2>"$fixture/$name.old.err"
  old_rc=$?
  set -e
  [ "$snap_rc" = "$miss_rc" ] || fail "$name: snapshot rc $snap_rc vs non-snapshot $miss_rc"
  cmp -s "$fixture/$name.snap.out" "$fixture/$name.miss.out" || fail "$name: snapshot and non-snapshot stdout differ"
  [ "$snap_rc" = "$old_rc" ] || fail "$name: rc $snap_rc vs v0.19.0 $old_rc"
  cmp -s "$fixture/$name.snap.out" "$fixture/$name.old.out" || fail "$name: stdout differs from v0.19.0"
}

run_argv() {
  local name="$1"; shift
  local snap_rc=0 old_rc=0
  set +e
  MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$@" >"$fixture/$name.snap.out" 2>"$fixture/$name.snap.err"
  snap_rc=$?
  MEMTHENA_CACHE_DIR="$fixture/cache19" "$V019_ROOT/bin/memthena" --root "$fixture/vault19" search "$@" >"$fixture/$name.old.out" 2>"$fixture/$name.old.err"
  old_rc=$?
  set -e
  [ "$snap_rc" = "$old_rc" ] || fail "$name: rc $snap_rc vs v0.19.0 $old_rc"
  cmp -s "$fixture/$name.snap.out" "$fixture/$name.old.out" || fail "$name: stdout differs from v0.19.0"
}

run_pair default
run_pair scorer MEMTHENA_LEXICAL_SCORER=bogus
run_pair corebin MEMTHENA_CORE_BIN="$repo_root/bin/memthena-core"
# A missing core binary fails closed. It is not compared with v0.19.0, which had no core.
miss_snap=0; miss_alt=0
set +e
MEMTHENA_CORE_BIN="$fixture/missing-core" MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/missing.snap.out" 2>"$fixture/missing.snap.err"
miss_snap=$?
MEMTHENA_CORE_BIN="$fixture/missing-core" MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$project_id" "nas backup" --limit 8 --strategy lexical >"$fixture/missing.miss.out" 2>"$fixture/missing.miss.err"
miss_alt=$?
set -e
[ "$miss_snap" = "$miss_alt" ] || fail "missing-core: snapshot rc $miss_snap vs non-snapshot $miss_alt"
cmp -s "$fixture/missing.snap.out" "$fixture/missing.miss.out" || fail "missing-core: snapshot and non-snapshot stdout differ"
if grep -Fq 'okf/claims/rec-1.md' "$fixture/missing.snap.out"; then
  fail "missing-core: search returned a record without memthena-core"
fi
run_argv newline "$project_id" $'nas\nbackup' --strategy lexical --limit 8
run_argv limit-first "$project_id" "nas backup" --limit 8 --strategy lexical
run_argv bad-limit "$project_id" "nas backup" --strategy lexical --limit 0
run_argv unknown "$project_id" "nas backup" --strategy lexical --nope
run_argv traversal "../$project_id" "nas backup" --strategy lexical --limit 8
pointer="$(find "$vault" "$fixture/cache" -path '*/indexes/current' -print -quit)"
[ -n "$pointer" ] || fail "index pointer missing"
printf '%s\n' '../escape' >"$pointer"
run_argv bad-generation "$project_id" "nas backup" --strategy lexical --limit 8
noyaml="$fixture/noyaml"
mkdir -p "$noyaml"
printf 'raise ImportError("yaml hidden")\n' >"$noyaml/yaml.py"
snap_rc=0; miss_rc=0
set +e
PYTHONPATH="$noyaml" MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/noyaml.a.out" 2>"$fixture/noyaml.a.err"
snap_rc=$?
PYTHONPATH="$noyaml" MEMTHENA_CACHE_DIR="$fixture/cache" "$cli" --root "$vault" search "$project_id" "nas backup" --limit 8 --strategy lexical >"$fixture/noyaml.b.out" 2>"$fixture/noyaml.b.err"
miss_rc=$?
set -e
[ "$snap_rc" = "$miss_rc" ] || fail "noyaml: rc $snap_rc vs $miss_rc"
cmp -s "$fixture/noyaml.a.out" "$fixture/noyaml.b.out" || fail "noyaml: stdout differs"
cmp -s "$fixture/noyaml.a.err" "$fixture/noyaml.b.err" || fail "noyaml: stderr differs"
grep -Fq 'okf/claims/rec-1.md' "$fixture/noyaml.a.out" || fail "noyaml: core search lost the record"
printf 'search path matrix self-check passed\n'
