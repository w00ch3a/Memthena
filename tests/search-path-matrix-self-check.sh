#!/usr/bin/env bash
# The snapshot path and the non-snapshot path must return the same exit code
# and the same output for the same argv and environment.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fail() { printf 'search path matrix self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$repo_root/bin/memthena-core" ] || fail "memthena-core is not built"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-search-matrix.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_matrix
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_EMBED=0
"$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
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
"$cli" --root "$vault" index build "$project_id" >/dev/null

run_pair() {
  local name="$1"; shift
  local snap_rc=0 slow_rc=0
  set +e
  env "$@" "$cli" --root "$vault" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/$name.snap.out" 2>"$fixture/$name.snap.err"
  snap_rc=$?
  env MEMTHENA_CORE=0 "$@" "$cli" --root "$vault" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/$name.slow.out" 2>"$fixture/$name.slow.err"
  slow_rc=$?
  set -e
  [ "$snap_rc" = "$slow_rc" ] || fail "$name: rc $snap_rc vs $slow_rc"
  cmp -s "$fixture/$name.snap.out" "$fixture/$name.slow.out" || fail "$name: stdout differs"
  cmp -s "$fixture/$name.snap.err" "$fixture/$name.slow.err" || fail "$name: stderr differs"
}

run_argv() {
  local name="$1"; shift
  local snap_rc=0 slow_rc=0
  set +e
  "$cli" --root "$vault" search "$@" >"$fixture/$name.snap.out" 2>"$fixture/$name.snap.err"
  snap_rc=$?
  MEMTHENA_CORE=0 "$cli" --root "$vault" search "$@" >"$fixture/$name.slow.out" 2>"$fixture/$name.slow.err"
  slow_rc=$?
  set -e
  [ "$snap_rc" = "$slow_rc" ] || fail "$name: rc $snap_rc vs $slow_rc"
  cmp -s "$fixture/$name.snap.out" "$fixture/$name.slow.out" || fail "$name: stdout differs"
  cmp -s "$fixture/$name.snap.err" "$fixture/$name.slow.err" || fail "$name: stderr differs"
}

run_pair default
run_pair scorer MEMTHENA_LEXICAL_SCORER=bogus
run_pair corebin MEMTHENA_CORE_BIN="$repo_root/bin/memthena-core"
run_pair missing-core MEMTHENA_CORE_BIN="$fixture/missing-core"
run_argv newline "$project_id" $'nas\nbackup' --strategy lexical --limit 8
run_argv limit-first "$project_id" "nas backup" --limit 8 --strategy lexical
run_argv bad-limit "$project_id" "nas backup" --strategy lexical --limit 0
run_argv unknown "$project_id" "nas backup" --strategy lexical --nope
run_argv help --help
run_argv traversal "../$project_id" "nas backup" --strategy lexical --limit 8
# A generation pointer outside [A-Za-z0-9._-] must not be followed on either path.
pointer="$(find "$vault" "$fixture/cache" -path '*/indexes/current' -print -quit)"
[ -n "$pointer" ] || fail "index pointer missing"
printf '%s\n' '../escape' >"$pointer"
run_argv bad-generation "$project_id" "nas backup" --strategy lexical --limit 8
noyaml="$fixture/noyaml"
mkdir -p "$noyaml"
printf 'raise ImportError("yaml hidden")\n' >"$noyaml/yaml.py"
# Core search does not need PyYAML. Both argv orders must agree.
# MEMTHENA_CORE=0 still needs PyYAML, so that pair is only compared when yaml loads.
snap_rc=0; slow_rc=0
set +e
PYTHONPATH="$noyaml" "$cli" --root "$vault" search "$project_id" "nas backup" --strategy lexical --limit 8 >"$fixture/noyaml.a.out" 2>"$fixture/noyaml.a.err"
snap_rc=$?
PYTHONPATH="$noyaml" "$cli" --root "$vault" search "$project_id" "nas backup" --limit 8 --strategy lexical >"$fixture/noyaml.b.out" 2>"$fixture/noyaml.b.err"
slow_rc=$?
set -e
[ "$snap_rc" = "$slow_rc" ] || fail "noyaml: rc $snap_rc vs $slow_rc"
cmp -s "$fixture/noyaml.a.out" "$fixture/noyaml.b.out" || fail "noyaml: stdout differs"
cmp -s "$fixture/noyaml.a.err" "$fixture/noyaml.b.err" || fail "noyaml: stderr differs"
grep -Fq 'okf/claims/rec-1.md' "$fixture/noyaml.a.out" || fail "noyaml: core search lost the record"
printf 'search path matrix self-check passed\n'
