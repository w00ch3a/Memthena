#!/usr/bin/env bash
# When a value changes, every prior current copy
# is retired, not just the last one.  A fact reconfirmed six times and then
# changed once must surface only the new value in packs (already true,
# proven here), recall and MCP search; history stays available.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-retire-copies.XXXXXX")"
trap 'if "$cli" service stop >/dev/null; then :; fi; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
# MCP and Hermes start the resident lookup service; keep it inside this fixture
# (it exits when the fixture is removed).
export MEMTHENA_SERVICE_SOCKET="$fixture/.svc/service.sock" MEMTHENA_SERVICE_CACHE="$fixture/.svc/cache"
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset MEMTHENA_PACK_CURRENT_ONLY
fail() { printf 'retire prior copies self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
ago() { python3 -c "import datetime as d,sys; print((d.datetime.now(d.timezone.utc)-d.timedelta(days=int(sys.argv[1]))).strftime('%Y-%m-%dT%H:%M:%SZ'))" "$1"; }
vault="$fixture/vault"; ws="$fixture/ws"; project_id="proj_retire"; mkdir -p "$ws"
b project ensure "$ws" --id "$project_id" >/dev/null
claims="$vault/projects/$project_id/okf/claims"
claim() { # id title body at
  printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' "generated: {by: \"agent:fleet\", at: \"$4\"}" 'sources: [{resource: "fixture"}]' "brain_project_id: $project_id" "brain_claim_id: $1" 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal' 'brain_state_key: api.rate_limit' 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$claims/$1.md"
}
for i in 1 2 3 4 5 6; do claim "old-$i" "Rate limit confirmed ($i)" "The API rate limit is 100 requests per minute (confirmed run $i)." "$(ago $((20 - i)))"; done
claim new 'Rate limit changed' 'The API rate limit is 250 requests per minute.' "$(ago 1)"
recall() { printf '%s\n' "$1" >"$fixture/q.txt"; shift; b bridge recall --source-root "$ws" --project-id "$project_id" --query-file "$fixture/q.txt" "$@"; }
field() { python3 -c "import json,sys; d=json.load(sys.stdin); v=d$1; print(v if not isinstance(v,(list,dict)) else json.dumps(v))"; }
checks=()

# 1. Packs (unchanged): all six reconfirmations are dropped.
p="$(b pack build "$project_id" --task 'api rate limit' | sed -n 's/.*file=\([^ ]*\).*/\1/p')"
grep -Fq '250 requests' "$p" && ! grep -Fq '100 requests' "$p" || fail "pack kept an old copy: $(grep -F 'requests' "$p")"
grep -q '^brain_superseded_omitted: 6$' "$p" || fail 'pack omission count is not 6'
checks+=(pack_drops_all_six=ok)

# 2. Recall: before this change all six old copies came back beside the new value
# (historical recall still shows them).
out="$(recall 'api rate limit' --intent historical)"
[ "$(field "['results'].__len__()" <<<"$out")" = 7 ] || fail 'fixture does not reproduce the old recall'
out="$(recall 'api rate limit')"
[ "$(field "['superseded_omitted']" <<<"$out")" = 6 ] || fail "recall omission count: $(field "['superseded_omitted']" <<<"$out")"
paths="$(python3 -c "import json,sys; print(' '.join(r['path'] for r in json.load(sys.stdin)['results']))" <<<"$out")"
[ "$paths" = okf/claims/new.md ] || fail "recall still returns old copies: $paths"
ctx="$(field "['context_markdown']" <<<"$out")"
! grep -Fq '100 requests' <<<"$ctx" || fail 'old value rendered in recall context'
grep -Fq 'Replaced values omitted: 6 older record(s)' <<<"$ctx" || fail 'recall context does not say what was omitted'
checks+=(recall_drops_all_six=ok recall_counts_omitted=ok)

# 3. Confirmation count is not a reason to keep the old value: reconfirming
# the old value once more, after the change, makes it current again (date,
# not count, decides), and the change is visible both ways.
claim old-7 'Rate limit confirmed (7)' 'The API rate limit is 100 requests per minute (confirmed run 7).' "$(ago 0)"
paths="$(recall 'api rate limit' | python3 -c "import json,sys; print(' '.join(r['path'] for r in json.load(sys.stdin)['results']))")"
[ "$paths" = okf/claims/old-7.md ] || fail "latest write did not win: $paths"
rm -f "$claims/old-7.md"
checks+=(latest_write_wins_not_count=ok)

# 4. History stays available: historical intent and search --all-versions keep them.
out="$(recall 'api rate limit' --intent historical)"
[ "$(field "['results'].__len__()" <<<"$out")" = 7 ] || fail 'historical recall lost the old copies'
[ "$(b search "$project_id" 'api rate limit' --all-versions | tail -n +2 | wc -l | tr -d ' ')" = 7 ] || fail 'search --all-versions lost the old copies'
checks+=(history_kept=ok)

# 5. search --current-only (what MCP brain_search sends) and MCP itself.
[ "$(b search "$project_id" 'api rate limit' --current-only 2>/dev/null | tail -n +2 | cut -f1)" = okf/claims/new.md ] || fail 'search --current-only kept old copies'
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"brain_search","arguments":{"query":"api rate limit"}}}' >"$fixture/req.jsonl"
(cd "$ws" && "$cli" --root "$vault" mcp serve --project-id "$project_id" <"$fixture/req.jsonl" >"$fixture/resp.jsonl")
grep -F '"id": 2' "$fixture/resp.jsonl" | grep -Fq 'okf/claims/new.md' || fail "MCP search lost the current value: $(cat "$fixture/resp.jsonl")"
! grep -F '"id": 2' "$fixture/resp.jsonl" | grep -Fq 'okf/claims/old-' || fail 'MCP search returned old copies'
checks+=(search_current_only=ok mcp_search_current=ok)
printf 'retire prior copies self-check passed: %s\n' ${checks[*]+"${checks[*]}"}
