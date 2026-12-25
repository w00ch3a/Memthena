#!/usr/bin/env bash
set -euo pipefail
# Lexical contract: this check asserts lexical-only retrieval, so it pins the model off
# (Memthena's own embedder is on by default).
export MEMTHENA_EMBED=0

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-core-contract.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'core contract self-check: %s\n' "$*" >&2; exit 1; }
assert_json() {
  local payload="$1" expression="$2"
  printf '%s\n' "$payload" | python3 -c "import json,sys; value=json.load(sys.stdin); assert $expression"
}

workspace="$fixture/workspace"
vault="$fixture/vault"
mkdir -p "$workspace"
git -C "$workspace" init -q
project_id=proj_core_contract
"$cli" --root "$vault" project ensure "$workspace" --id "$project_id" >/dev/null
project="$vault/projects/$project_id"
mkdir -p "$project/okf/claims"
cat >"$project/okf/claims/contract.md" <<'EOF'
---
type: Claim
title: Core contract health record
status: stable
brain_project_id: proj_core_contract
brain_claim_id: contract
brain_review_state: approved
brain_sensitivity: internal
brain_source_authority: repository
brain_schema_version: 3
---
# Core contract health record

The bounded index contract is current.
EOF

missing_json="$($cli --root "$vault" index status "$project_id" --json)"
assert_json "$missing_json" 'value["health"] == "missing" and value["watcher"] == "none" and value["evidence_health"] == "missing"'

"$cli" --root "$vault" index build "$project_id" >/dev/null
current_json="$($cli --root "$vault" index status "$project_id" --json)"
assert_json "$current_json" 'value["health"] == "current" and value["watcher"] == "none" and value["generation"] and value["evidence_health"] == "missing" and value["evidence_watcher"] == "none"'

printf '\nChanged after publication.\n' >>"$project/okf/claims/contract.md"
stale_json="$($cli --root "$vault" index status "$project_id" --json)"
assert_json "$stale_json" 'value["health"] == "stale" and value["health_reason"] == "index-manifest-or-generation-stale"'

ix="$($cli --root "$vault" index path "$project_id")"
python3 - "$ix/rebuild-state.json" <<'PY'
import json
import sys
from pathlib import Path

Path(sys.argv[1]).write_text(json.dumps({"state": "building", "status": "building", "phase": "building"}) + "\n", encoding="utf-8")
PY
pending_json="$($cli --root "$vault" index status "$project_id" --json)"
assert_json "$pending_json" 'value["health"] == "rebuild-pending" and value["watcher"] == "none"'

evidence_index="$ix/evidence-vectors.tsv"
printf 'path\thash\tview_version\tview_hash\tview_path\tmodel\tdimensions\tprincipal\tobserved_at\ttitle\tvector\tclaims_version\n' >"$evidence_index"
evidence_generation="evidence_$(shasum -a 256 "$evidence_index" | awk '{print substr($1,1,16)}')"
printf '%s\n' "$evidence_generation" >"$ix/evidence-current"
python3 - "$ix/evidence-rebuild-state.json" "$evidence_generation" <<'PY'
import json
import sys
from pathlib import Path

Path(sys.argv[1]).write_text(json.dumps({"state": "idle", "status": "ready", "phase": "complete", "generation": sys.argv[2]}) + "\n", encoding="utf-8")
PY
evidence_json="$($cli --root "$vault" index status "$project_id" --json)"
assert_json "$evidence_json" 'value["evidence_health"] == "current" and value["evidence_generation"] == "'"$evidence_generation"'"'

cases="$fixture/cases.json"
cat >"$cases" <<'EOF'
{
  "format": "llm-brain.lifecycle-evaluation",
  "version": 1,
  "horizons": [1],
  "scenario_families": [
    {
      "id": "evalcontract",
      "description": "Evaluation metadata contract",
      "ground_truth": {
        "records": [],
        "queries": [{"id": "empty", "text": "no durable evidence", "expected_paths": []}]
      },
      "events": []
    }
  ]
}
EOF
eval_output="$fixture/evaluation"
python3 "$repo_root/scripts/eval-lifecycle.py" \
  --cases "$cases" --output "$eval_output" --repeats 1 \
  --provider fixture-provider --provider-version 1.2.3 --provider-commit deadbeef \
  --model fixture-model --dimensions 3 --build-status build --warm-cold cold \
  --availability degraded --degraded-path semantic-unavailable >/dev/null

python3 - "$eval_output" <<'PY'
import json
import sys
from pathlib import Path

root = Path(sys.argv[1])
identity = json.loads((root / "run.json").read_text(encoding="utf-8"))
assert identity["provider"] == "fixture-provider"
assert identity["model"] == "fixture-model"
assert identity["dimensions"] == "3"
assert identity["build_status"] == "build"
assert identity["warm_cold"] == "cold"
assert identity["availability"] == "degraded"
assert identity["degraded_path"] == "semantic-unavailable"
trace = json.loads((root / "trace.jsonl").read_text(encoding="utf-8").splitlines()[0])
assert trace["provider"] == identity["provider"]
assert trace["dimensions"] == identity["dimensions"]
assert "Warm/cold state: `cold`" in (root / "report.md").read_text(encoding="utf-8")
PY

# bridge_rebuild_evidence_index with the core missing must exit 69 before it
# writes "building" or creates its stage file, with or without sources, and
# also when the caller uses || (which turns set -e off inside the function).
# Afterwards any other exit once "building" is written must end in failed
# state with the stage removed.
evidence_fixture="$fixture/evidence"
mkdir -p "$evidence_fixture/ws" "$evidence_fixture/ws-empty" "$evidence_fixture/cache"
git -C "$evidence_fixture/ws" init -q
git -C "$evidence_fixture/ws-empty" init -q
ec() { MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_EMBEDDER="$repo_root/models/lbembed.py" "$cli" --root "$evidence_fixture/vault" "$@"; }
ec project ensure "$evidence_fixture/ws" --id proj_evidence >/dev/null
ec project ensure "$evidence_fixture/ws-empty" --id proj_evidence_empty >/dev/null
printf 'Evidence source about harbour ferry.\n' >"$evidence_fixture/src.md"
ec bridge capture --source-root "$evidence_fixture/ws" --project-id proj_evidence --record "$evidence_fixture/src.md" >/dev/null
evidence_lib="$evidence_fixture/lib.sh"
sed '$d' "$cli" >"$evidence_lib"
evidence_ix() { MEMTHENA_CACHE_DIR="$evidence_fixture/cache" "$cli" --root "$evidence_fixture/vault" index path "$1"; }
evidence_snapshot() {
  local ix="$1"
  printf '%s|%s\n' "$([ ! -f "$ix/evidence-rebuild-state.json" ] || cat "$ix/evidence-rebuild-state.json")" "$(if [ -d "$ix" ]; then find "$ix" -maxdepth 1 -name '.evidence-build*' | LC_ALL=C sort | tr '\n' ' '; fi)"
}
evidence_rebuild_call() {
  # evidence_rebuild_call MODE PROJECT [ENV=VALUE...]; MODE is plain or or-list.
  local mode="$1" project="$2" rc=0
  shift 2
  if [ "$mode" = or-list ]; then
    env MEMTHENA_CORE_BIN="$repo_root/bin/memthena-core" "$@" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
      bash -c 'source "$1"; bridge_rebuild_evidence_index "$2" "$3" || exit $?' _ "$evidence_lib" "$project" "$repo_root/models/lbembed.py" >/dev/null 2>"$evidence_fixture/err" || rc=$?
  else
    env MEMTHENA_CORE_BIN="$repo_root/bin/memthena-core" "$@" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
      bash -c 'source "$1"; bridge_rebuild_evidence_index "$2" "$3"' _ "$evidence_lib" "$project" "$repo_root/models/lbembed.py" >/dev/null 2>"$evidence_fixture/err" || rc=$?
  fi
  printf '%s\n' "$rc"
}
for project in proj_evidence proj_evidence_empty; do
  ix="$(evidence_ix "$project")"
  for mode in plain or-list; do
    before="$(evidence_snapshot "$ix")"
    rc="$(evidence_rebuild_call "$mode" "$project" MEMTHENA_CORE_BIN=/nonexistent)"
    [ "$rc" = 69 ] || fail "$project $mode with the core missing: rc $rc, expected 69"
    grep -Fq 'memthena-core is required for the evidence index' "$evidence_fixture/err" || fail "$project $mode with the core missing: no missing-core message"
    [ "$(evidence_snapshot "$ix")" = "$before" ] || fail "$project $mode with the core missing changed the evidence state or left a stage file"
  done
done
# Control: with the core present the rebuild still finishes idle/ready.
rc="$(evidence_rebuild_call plain proj_evidence)"
[ "$rc" = 0 ] || fail "rebuild with the core present: rc $rc"
ix="$(evidence_ix proj_evidence)"
assert_json "$(cat "$ix/evidence-rebuild-state.json")" 'value["state"] == "idle" and value["status"] == "ready"'
# Backstop: a lock error exits after "building" is written; the state must end failed.
rc="$(evidence_rebuild_call plain proj_evidence MEMTHENA_LOCK_POLL_SECONDS=0)"
[ "$rc" = 64 ] || fail "rebuild stopped by a lock error: rc $rc, expected 64"
assert_json "$(cat "$ix/evidence-rebuild-state.json")" 'value["state"] == "failed"'
[ -z "$(find "$ix" -maxdepth 1 -name '.evidence-build*')" ] || fail "rebuild stopped by a lock error left a stage file"
rc="$(evidence_rebuild_call plain proj_evidence)"
[ "$rc" = 0 ] || fail "rebuild after the backstop: rc $rc"

evidence_regressions=0
note_fail() { printf 'core contract self-check: %s\n' "$*" >&2; evidence_regressions=$((evidence_regressions + 1)); }
# Capture-style caller: a missing core inside bridge_rebuild_evidence_index
# must return 69, not exit the process, so || can print the unavailable
# message and capture can continue.
src_file="$(find "$evidence_fixture/vault/projects/proj_evidence/sources" -maxdepth 1 -type f -name '*.md' ! -name '*.sha256' | head -1)"
[ -n "$src_file" ] || note_fail "evidence source missing"
source_hash="$(basename "$src_file")"
source_hash="${source_hash%%-*}"
rc="$(evidence_rebuild_call plain proj_evidence)"
[ "$rc" = 0 ] || note_fail "rebuild before capture-style check: rc $rc"
printf 'not-a-valid-header\n' >"$ix/evidence-vectors.tsv"
set +e
env MEMTHENA_CORE_BIN=/nonexistent MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 MEMTHENA_EMBEDDER="$repo_root/models/lbembed.py" \
  bash -c 'source "$1"; bridge_index_evidence_source proj_evidence "$2" 0 >/dev/null 2>&1 || say_error "bridge: evidence index unavailable for $2"; echo CAPTURE_CONTINUES' _ "$evidence_lib" "$source_hash" >"$evidence_fixture/cap.out" 2>"$evidence_fixture/cap.err"
rc=$?
set -e
grep -Fq 'CAPTURE_CONTINUES' "$evidence_fixture/cap.out" || note_fail "capture-style caller did not continue after a missing core (rc $rc)"
grep -Fq 'bridge: evidence index unavailable' "$evidence_fixture/cap.err" || note_fail "capture-style caller did not print evidence index unavailable (rc $rc)"

# Fallback frontmatter reads: hide lib/evidence_rebuild.py so the shell loop
# runs. A failed fields read must not publish a row with empty fields.
fall="$evidence_fixture/fallback"
mkdir -p "$fall/bin"
cp "$cli" "$fall/bin/memthena"
cp "$repo_root/bin/memthena-core" "$fall/bin/memthena-core"
sed '$d' "$fall/bin/memthena" >"$evidence_fixture/lib-fall.sh"
wrap="$evidence_fixture/core-nofields"
printf '%s\n' '#!/usr/bin/env bash' 'if [ "${1:-}" = fields ]; then exit 2; fi' "exec \"$repo_root/bin/memthena-core\" \"\$@\"" >"$wrap"
chmod +x "$wrap"
# Give the source the title and principal the fallback must preserve.
cat >"$evidence_fixture/src.md" <<'EOF'
---
title: Harbour ferry title
brain_principal: ads
brain_observed_at: 2026-12-24T00:00:00Z
---
Evidence source about harbour ferry.
EOF
# Replace the captured source contents in place so the hash name stays valid.
cp "$evidence_fixture/src.md" "$src_file"
fallback_rebuild() {
  local mode="$1" corebin="$2" rc=0
  if [ "$mode" = or-list ]; then
    env MEMTHENA_CORE_BIN="$corebin" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
      bash -c 'source "$1"; bridge_rebuild_evidence_index proj_evidence "$2" || exit $?' _ "$evidence_fixture/lib-fall.sh" "$repo_root/models/lbembed.py" >/dev/null 2>"$evidence_fixture/err" || rc=$?
  elif [ "$mode" = if ]; then
    env MEMTHENA_CORE_BIN="$corebin" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
      bash -c 'source "$1"; if bridge_rebuild_evidence_index proj_evidence "$2"; then echo IF_OK; else echo IF_FAIL rc=$?; fi' _ "$evidence_fixture/lib-fall.sh" "$repo_root/models/lbembed.py" >"$evidence_fixture/if.out" 2>"$evidence_fixture/err" || rc=$?
  else
    env MEMTHENA_CORE_BIN="$corebin" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
      bash -c 'source "$1"; bridge_rebuild_evidence_index proj_evidence "$2"' _ "$evidence_fixture/lib-fall.sh" "$repo_root/models/lbembed.py" >/dev/null 2>"$evidence_fixture/err" || rc=$?
  fi
  printf '%s\n' "$rc"
}
published_fields() {
  python3 - "$ix/evidence-vectors.tsv" <<'PY'
import sys
rows = open(sys.argv[1], encoding="utf-8").read().splitlines()
out = []
for row in rows[1:]:
    cols = row.split("\t")
    if len(cols) >= 10:
        out.append(cols[7] + "|" + cols[9])
print(",".join(out))
PY
}
rc="$(fallback_rebuild plain "$repo_root/bin/memthena-core")"
[ "$rc" = 0 ] || note_fail "normal fallback rebuild: rc $rc"
fields="$(published_fields)"
printf '%s\n' "$fields" | grep -Fq 'ads|Harbour ferry title' || note_fail "normal fallback row lost principal or title: $fields"

set +e
fm_rc=0
env MEMTHENA_CORE_BIN="$wrap" bash -c 'source "$1"; if out=$(frontmatter_field "$2" title); then exit 0; else exit $?; fi' _ "$evidence_lib" "$src_file" || fm_rc=$?
set -e
[ "$fm_rc" -ne 0 ] || note_fail "frontmatter_field returned 0 when fields failed"

for mode in plain or-list if; do
  rc="$(evidence_rebuild_call plain proj_evidence)"
  [ "$rc" = 0 ] || note_fail "rebuild before fields-failure $mode: rc $rc"
  rc="$(fallback_rebuild "$mode" "$wrap")"
  if [ "$mode" = if ]; then
    grep -Fq 'IF_FAIL rc=69' "$evidence_fixture/if.out" || note_fail "fallback fields failure $mode: caller did not see 69"
  else
    [ "$rc" = 69 ] || note_fail "fallback fields failure $mode: rc $rc, expected 69"
  fi
  fields="$(published_fields)"
  printf '%s\n' "$fields" | grep -Fq "principal=''" && note_fail "fallback fields failure $mode published empty fields: $fields"
  case "$fields" in
    *'|') note_fail "fallback fields failure $mode published an empty title: $fields" ;;
  esac
  printf '%s\n' "$fields" | grep -Eq '(^|,)\|' && note_fail "fallback fields failure $mode published an empty principal: $fields"
  assert_json "$(cat "$ix/evidence-rebuild-state.json")" 'value["state"] == "failed"' || note_fail "fallback failure did not record failed state"
done

chmod 000 "$src_file"
set +e
fm_rc=0
env MEMTHENA_CORE_BIN="$repo_root/bin/memthena-core" bash -c 'source "$1"; if out=$(frontmatter_field "$2" title); then exit 0; else exit $?; fi' _ "$evidence_lib" "$src_file" || fm_rc=$?
set -e
[ "$fm_rc" -ne 0 ] || note_fail "frontmatter_field returned 0 for an unreadable source"
chmod 644 "$src_file"

for mode in plain or-list; do
  rc="$(evidence_rebuild_call plain proj_evidence)"
  [ "$rc" = 0 ] || note_fail "rebuild before unreadable-source $mode: rc $rc"
  chmod 000 "$src_file"
  rc="$(fallback_rebuild "$mode" "$repo_root/bin/memthena-core")"
  chmod 644 "$src_file"
  [ "$rc" = 69 ] || note_fail "fallback unreadable source $mode: rc $rc, expected 69"
  fields="$(published_fields)"
  printf '%s\n' "$fields" | grep -Eq '(^|,)\|' && note_fail "fallback unreadable source $mode published an empty principal: $fields"
  case "$fields" in
    *'|') note_fail "fallback unreadable source $mode published an empty title: $fields" ;;
  esac
  assert_json "$(cat "$ix/evidence-rebuild-state.json")" 'value["state"] == "failed"' || note_fail "fallback failure did not record failed state"
done

# Source update (bridge_index_evidence_source): a frontmatter read that cannot
# be completed must not publish an evidence row with empty fields, in any
# caller context, on the update path or the append_only=1 path. It returns 69
# so the capture-style caller prints "bridge: evidence index unavailable" and
# continues. Same class as the fallback rebuild checks above.
src_drop_rows() { head -1 "$ix/evidence-vectors.tsv" >"$evidence_fixture/hdr"; mv "$evidence_fixture/hdr" "$ix/evidence-vectors.tsv"; }
src_update_call() {
  # src_update_call MODE COREBIN APPEND_ONLY
  local mode="$1" corebin="$2" append="$3" rc=0
  local -a cmd
  case "$mode" in
    capture) cmd=(bash -c 'source "$1"; bridge_index_evidence_source proj_evidence "$2" "$3" >/dev/null 2>&1 || say_error "bridge: evidence index unavailable for $2"; echo CAPTURE_CONTINUES' _ "$evidence_lib" "$source_hash" "$append") ;;
    or-list) cmd=(bash -c 'source "$1"; bridge_index_evidence_source proj_evidence "$2" "$3" || exit $?' _ "$evidence_lib" "$source_hash" "$append") ;;
    if) cmd=(bash -c 'source "$1"; if bridge_index_evidence_source proj_evidence "$2" "$3"; then echo IF_OK; else echo "IF_FAIL rc=$?"; fi' _ "$evidence_lib" "$source_hash" "$append") ;;
    *) cmd=(bash -c 'source "$1"; bridge_index_evidence_source proj_evidence "$2" "$3"' _ "$evidence_lib" "$source_hash" "$append") ;;
  esac
  env -u MAINT_FIELDS_CACHE_DIR MEMTHENA_CORE_BIN="$corebin" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 MEMTHENA_EMBEDDER="$repo_root/models/lbembed.py" \
    ${cmd[@]+"${cmd[@]}"} >"$evidence_fixture/src.out" 2>"$evidence_fixture/src.err" || rc=$?
  printf '%s\n' "$rc"
}
src_check_failed() {
  # src_check_failed LABEL MODE RC EXPECT_ROWS
  local label="$1" mode="$2" rc="$3" expect_rows="$4" fields
  case "$mode" in
    plain | or-list) [ "$rc" = 69 ] || note_fail "$label: rc $rc, expected 69" ;;
    capture)
      [ "$rc" = 0 ] || note_fail "$label: capture-style caller rc $rc, expected 0"
      grep -Fq 'CAPTURE_CONTINUES' "$evidence_fixture/src.out" || note_fail "$label: capture-style caller did not continue"
      grep -Fq 'bridge: evidence index unavailable' "$evidence_fixture/src.err" || note_fail "$label: capture-style caller did not print evidence index unavailable"
      ;;
    if) grep -Fq 'IF_FAIL rc=69' "$evidence_fixture/src.out" || note_fail "$label: if caller did not see rc 69 ($(tr '\n' ' ' <"$evidence_fixture/src.out"))" ;;
  esac
  fields="$(published_fields)"
  printf '%s\n' "$fields" | grep -Eq '(^|,)\|' && note_fail "$label published an empty principal: $fields"
  case "$fields" in *'|') note_fail "$label published an empty title: $fields" ;; esac
  [ "$(awk 'END { print NR - 1 }' "$ix/evidence-vectors.tsv")" = "$expect_rows" ] || note_fail "$label changed the row count: $fields"
  if [ "$expect_rows" = 1 ]; then
    printf '%s\n' "$fields" | grep -Fq 'ads|Harbour ferry title' || note_fail "$label did not keep the previous good row: $fields"
  fi
  assert_json "$(cat "$ix/evidence-rebuild-state.json")" 'value["state"] != "building"' || note_fail "$label left building state"
  [ -z "$(find "$ix" -maxdepth 1 -name '.evidence*')" ] || note_fail "$label left a stage file"
}
for append in 0 1; do
  for fail_kind in wrapper mode000; do
    for mode in plain capture or-list if; do
      for keep in dropped kept; do
        label="source update append_only=$append $fail_kind $mode rows-$keep"
        rc="$(evidence_rebuild_call plain proj_evidence)"
        [ "$rc" = 0 ] || note_fail "rebuild before $label: rc $rc"
        cp "$evidence_fixture/src.md" "$src_file"
        expect_rows=1
        if [ "$keep" = dropped ]; then src_drop_rows; expect_rows=0; fi
        corebin="$repo_root/bin/memthena-core"
        if [ "$fail_kind" = wrapper ]; then corebin="$wrap"; else chmod 000 "$src_file"; fi
        rc="$(src_update_call "$mode" "$corebin" "$append")"
        chmod 644 "$src_file"
        src_check_failed "$label" "$mode" "$rc" "$expect_rows"
      done
    done
  done
done
# Normal row unchanged, and a missing key is still success with empty output.
rc="$(evidence_rebuild_call plain proj_evidence)"
[ "$rc" = 0 ] || note_fail "rebuild before normal source update: rc $rc"
src_drop_rows
rc="$(src_update_call capture "$repo_root/bin/memthena-core" 0)"
fields="$(published_fields)"
[ "$rc" = 0 ] && printf '%s\n' "$fields" | grep -Fq 'ads|Harbour ferry title' || note_fail "normal source update: rc $rc fields $fields"
# Other evidence-row writers: the rebuild helper (lib/evidence_rebuild.py) and
# the deferred batch. Both must fail closed on a source whose frontmatter
# cannot be read, and keep the previous good rows.
real_lib="$repo_root/bin/.core-contract-lib.$$.sh"
sed '$d' "$cli" >"$real_lib"
for kind in malformed wrapper; do
  rc="$(evidence_rebuild_call plain proj_evidence)"
  [ "$rc" = 0 ] || note_fail "rebuild before helper $kind: rc $rc"
  corebin="$repo_root/bin/memthena-core"
  if [ "$kind" = malformed ]; then printf -- '---\ntitle: [unclosed\n  bad: : :\n---\nbody\n' >"$src_file"; else corebin="$wrap"; fi
  rc=0
  env -u MAINT_FIELDS_CACHE_DIR MEMTHENA_CORE_BIN="$corebin" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
    bash -c 'source "$1"; bridge_rebuild_evidence_index proj_evidence "$2" || exit $?' _ "$real_lib" "$repo_root/models/lbembed.py" >/dev/null 2>&1 || rc=$?
  cp "$evidence_fixture/src.md" "$src_file"
  [ "$rc" = 69 ] || note_fail "helper rebuild $kind: rc $rc, expected 69"
  fields="$(published_fields)"
  printf '%s\n' "$fields" | grep -Fq 'ads|Harbour ferry title' || note_fail "helper rebuild $kind did not keep the previous good row: $fields"
done
rm -f "$real_lib"
for kind in malformed wrapper; do
  rc="$(evidence_rebuild_call plain proj_evidence)"
  [ "$rc" = 0 ] || note_fail "rebuild before batch $kind: rc $rc"
  src_drop_rows
  corebin="$repo_root/bin/memthena-core"
  if [ "$kind" = malformed ]; then printf -- '---\ntitle: [unclosed\n  bad: : :\n---\nbody\n' >"$src_file"; else corebin="$wrap"; fi
  printf '%s\n' "$source_hash" >"$evidence_fixture/pending"
  rc=0
  env -u MAINT_FIELDS_CACHE_DIR MEMTHENA_CORE_BIN="$corebin" MEMTHENA_CACHE_DIR="$evidence_fixture/cache" MEMTHENA_ROOT="$evidence_fixture/vault" MEMTHENA_EMBED=1 \
    bash -c 'source "$1"; bridge_index_evidence_batch proj_evidence "$2" || exit $?' _ "$evidence_lib" "$evidence_fixture/pending" >/dev/null 2>&1 || rc=$?
  cp "$evidence_fixture/src.md" "$src_file"
  [ "$rc" = 69 ] || note_fail "batch $kind: rc $rc, expected 69"
  fields="$(published_fields)"
  [ -z "$fields" ] || note_fail "batch $kind published a row: $fields"
  assert_json "$(cat "$ix/evidence-rebuild-state.json")" 'value["state"] == "failed"' || note_fail "batch $kind did not record failed state"
done
rc="$(evidence_rebuild_call plain proj_evidence)"
[ "$rc" = 0 ] || note_fail "rebuild after batch checks: rc $rc"

[ "$evidence_regressions" -eq 0 ] || fail "$evidence_regressions regression check(s) failed"

printf 'core contract self-check: ok\n'
