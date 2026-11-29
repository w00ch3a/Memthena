#!/usr/bin/env bash
# 30 Nov: plain CLI `search` drops superseded and older copies by default,
# like MCP search, packs and recall; --all-versions shows every version.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/llm-brain"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-search-current.XXXXXX")"
trap '[ "${LLM_BRAIN_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export LLM_BRAIN_CACHE_DIR="$fixture/cache"
unset LLM_BRAIN_SEARCH_CURRENT_ONLY LLM_BRAIN_RECALL_CURRENT_ONLY LLM_BRAIN_PACK_CURRENT_ONLY
fail() { printf 'search current default self-check: %s\n' "$*" >&2; exit 1; }
vault="$fixture/vault"; mkdir -p "$fixture/ws"
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$fixture/ws" --id proj_s >/dev/null
claims="$vault/projects/proj_s/okf/claims"
claim() { # id body at [extra...]
  local id="$1" body="$2" at="$3"; shift 3
  printf '%s\n' '---' 'type: Claim' "title: \"$id\"" 'status: stable' "generated: {by: \"agent:x\", at: \"$at\"}" 'sources: [{resource: "fixture"}]' 'brain_project_id: proj_s' "brain_claim_id: $id" 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal' "$@" 'brain_schema_version: 3' '---' "# $id" '' "$body" >"$claims/$id.md"
}
claim limit-old 'The gateway timeout limit is 30 seconds.' 2026-11-01T00:00:00Z 'brain_state_key: gateway.timeout'
claim limit-older 'The gateway timeout limit is 20 seconds.' 2026-10-01T00:00:00Z 'brain_state_key: gateway.timeout'
claim limit-new 'The gateway timeout limit is 45 seconds.' 2026-11-20T00:00:00Z 'brain_state_key: gateway.timeout'
claim port-old 'The metrics exporter port is 9100.' 2026-11-01T00:00:00Z
claim port-new 'The metrics exporter port is 9200.' 2026-11-20T00:00:00Z 'brain_supersedes: ["okf/claims/port-old.md"]'
claim queue-v1 'The ingest queue retention window is 3 days.' 2026-11-01T00:00:00Z
claim queue-v2 'The ingest queue retention window is 7 days.' 2026-11-20T00:00:00Z 'brain_version_of: ["okf/claims/queue-v1.md"]'
paths() { tail -n +2 | cut -f1 | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//'; }
checks=()

# 1. Default: only current values, with a note on stderr.
[ "$(b search proj_s 'gateway timeout limit' 2>"$fixture/err" | paths)" = okf/claims/limit-new.md ] || fail "default search kept older state-key values: $(b search proj_s 'gateway timeout limit' 2>/dev/null)"
grep -Fq '2 older value(s) of a changed state key omitted' "$fixture/err" || fail "no omission note: $(cat "$fixture/err")"
[ "$(b search proj_s 'metrics exporter port' 2>/dev/null | paths)" = okf/claims/port-new.md ] || fail 'default search kept a superseded copy'
[ "$(b search proj_s 'ingest queue retention window' 2>/dev/null | paths)" = okf/claims/queue-v2.md ] || fail 'default search kept a revised copy'
checks+=(state_key_dropped=ok superseded_dropped=ok revised_dropped=ok note=ok)

# 2. --all-versions, --historical and the env switch show every version.
[ "$(b search proj_s 'gateway timeout limit' --all-versions | paths)" = 'okf/claims/limit-new.md okf/claims/limit-old.md okf/claims/limit-older.md' ] || fail '--all-versions lost versions'
[ "$(b search proj_s 'ingest queue retention window' --all-versions | paths)" = 'okf/claims/queue-v1.md okf/claims/queue-v2.md' ] || fail '--all-versions lost the revised copy'
[ "$(b search proj_s 'gateway timeout limit' --historical 2>/dev/null | tail -n +2 | wc -l | tr -d ' ')" = 3 ] || fail '--historical changed'
[ "$(LLM_BRAIN_SEARCH_CURRENT_ONLY=0 "$cli" --root "$vault" search proj_s 'gateway timeout limit' | tail -n +2 | wc -l | tr -d ' ')" = 3 ] || fail 'LLM_BRAIN_SEARCH_CURRENT_ONLY=0 ignored'
checks+=(all_versions=ok historical=ok off_switch=ok)

# 3. --current-only (what MCP sends) still works and matches the default.
[ "$(b search proj_s 'gateway timeout limit' --current-only 2>/dev/null | paths)" = okf/claims/limit-new.md ] || fail '--current-only broke'
checks+=(current_only_flag=ok)
printf 'search current default self-check passed: %s\n' "${checks[*]}"
