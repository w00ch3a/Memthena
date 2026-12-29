#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'recall-degraded-metadata self-check: %s\n' "$*" >&2; exit 1; }

vault="$fixture/vault"
work="$fixture/work"
mkdir -p "$vault" "$work"
git -C "$work" init -q
pid="$($cli --root "$vault" project ensure "$work" --id proj_meta | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

for i in 1 2 3; do
  cat >"$pdir/okf/claims/retry-$i.md" <<EOF
---
type: Claim
title: Retry policy $i
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_meta
brain_review_state: approved
brain_schema_version: 3
---
# Retry policy $i

Retry policy $i uses exponential backoff for API calls.
EOF
done
MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null

qfile="$fixture/query.txt"
printf 'retry policy exponential backoff\n' >"$qfile"

# 1. bridge recall JSON includes applied_limit, dropped_below_vector_floor, lookup_service_fallback
# 2. MEMTHENA_PROJECT_FROM_CWD=1 resolves project from CWD when --source-root is omitted
out="$(cd "$work" && MEMTHENA_EMBED=0 MEMTHENA_PROJECT_FROM_CWD=1 "$cli" --root "$vault" bridge recall --query-file "$qfile")"
python3 - "$out" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok", d
assert isinstance(d["applied_limit"], int) and d["applied_limit"] > 0, d
assert isinstance(d["dropped_below_vector_floor"], int) and d["dropped_below_vector_floor"] >= 0, d
assert isinstance(d["lookup_service_fallback"], bool), d
ret = d["retrieval"]
assert ret["applied_limit"] == d["applied_limit"], ret
assert ret["dropped_below_vector_floor"] == d["dropped_below_vector_floor"], ret
assert ret["lookup_service_fallback"] == d["lookup_service_fallback"], ret
print("bridge recall metadata + CWD fallback ok")
PY

# Without MEMTHENA_PROJECT_FROM_CWD=1, omitting --source-root still fails cleanly
if (cd "$work" && MEMTHENA_EMBED=0 "$cli" --root "$vault" bridge recall --query-file "$qfile" >/dev/null 2>&1); then
  fail "bridge recall accepted missing --source-root without MEMTHENA_PROJECT_FROM_CWD=1"
fi

# 3. MCP brain_search and brain_recall surface structuredContent with applied_limit, dropped_below_vector_floor, lookup_service_fallback
mcp_out="$(
  printf '%s\n'     '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}'     '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"brain_search","arguments":{"query":"retry policy","limit":2}}}'     '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"brain_recall","arguments":{"query":"retry policy"}}}' |
  (cd "$work" && MEMTHENA_EMBED=0 "$cli" --root "$vault" mcp serve)
)"
python3 - "$mcp_out" <<'PY'
import json, sys
lines = [json.loads(l) for l in sys.argv[1].splitlines() if l.strip()]
by_id = {m["id"]: m["result"] for m in lines}
s_res = by_id[2]
assert not s_res["isError"], s_res
sc = s_res["structuredContent"]
assert sc["applied_limit"] == 2, sc
assert sc["dropped_below_vector_floor"] == 0, sc
assert isinstance(sc["lookup_service_fallback"], bool), sc

r_res = by_id[3]
assert not r_res["isError"], r_res
rc = r_res["structuredContent"]
assert isinstance(rc["applied_limit"], int) and rc["applied_limit"] > 0, rc
assert rc["dropped_below_vector_floor"] == 0, rc
assert isinstance(rc["lookup_service_fallback"], bool), rc
rj = json.loads(r_res["content"][0]["text"])
assert rj["lookup_service_fallback"] == rc["lookup_service_fallback"], rj
assert rj["applied_limit"] == rc["applied_limit"], rj
print("MCP degraded-mode metadata ok")
PY

printf 'recall-degraded-metadata self-check passed\n'

# 4. MCP brain_search reports the real dropped_below_vector_floor from search
#    metadata on a hybrid fixture, and the whole MCP answer (brain_search and
#    brain_recall, text and structuredContent) is identical when computed
#    directly, on a service miss and on a service hit.
hy_sockdir="$(mktemp -d /tmp/lbsvc.XXXXXX)"
hy_saved_sock="${MEMTHENA_SERVICE_SOCKET:-}"
export MEMTHENA_SERVICE_SOCKET="$hy_sockdir/run/service.sock" MEMTHENA_SERVICE_CACHE="$fixture/hy-cache"
hy_vault="$fixture/hy-vault"; hy_work="$fixture/hy-work"
mkdir -p "$hy_vault" "$hy_work"; git -C "$hy_work" init -q
hy_pid="$($cli --root "$hy_vault" project ensure "$hy_work" --id proj_meta_hybrid | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
hy_n=0
for pair in "Retry policy|Retry policy uses exponential backoff." "Backoff schedule|Backoff schedule doubles the wait between attempts." \
            "Garden watering|Water the garden tomatoes each morning." "Sourdough starter|Feed the sourdough starter with flour." \
            "Bicycle tyres|Pump bicycle tyres to the recommended pressure." "Coffee grinder|Clean the coffee grinder burrs weekly." \
            "Tax deadline|Lodge the tax return before the deadline."; do
  hy_n=$((hy_n + 1))
  printf -- '---\ntype: Claim\ntitle: %s\nstatus: stable\nbrain_project_id: %s\nbrain_review_state: approved\nbrain_schema_version: 3\n---\n# %s\n\n%s\n' \
    "${pair%%|*}" "$hy_pid" "${pair%%|*}" "${pair#*|}" >"$hy_vault/projects/$hy_pid/okf/claims/rec-$hy_n.md"
done
"$cli" --root "$hy_vault" index build "$hy_pid" >"$fixture/hy-index.out"
hy_query="retry policy exponential backoff"
"$cli" --root "$hy_vault" search "$hy_pid" "$hy_query" --limit 3 --current-only --metadata-file "$fixture/hy.meta" >/dev/null
hy_mode="$(sed -n 's/^retrieval_mode=//p' "$fixture/hy.meta" | head -n 1)"
hy_dropped="$(sed -n 's/^dropped_below_vector_floor=//p' "$fixture/hy.meta" | head -n 1)"
mcp_hybrid() {
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}' \
    "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"brain_search\",\"arguments\":{\"project_id\":\"$hy_pid\",\"query\":\"$hy_query\",\"limit\":3}}}" \
    "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"brain_recall\",\"arguments\":{\"project_id\":\"$hy_pid\",\"query\":\"$hy_query\"}}}" |
    (cd "$hy_work" && "$cli" --root "$hy_vault" mcp serve 2>"$fixture/mcp.err")
}
hy_hits() { "$cli" service status | sed -n 's/.* hits=\([0-9]*\).*/\1/p'; }
case "$hy_mode" in
  hybrid*)
    [ "${hy_dropped:-0}" -gt 0 ] || fail "fixture: hybrid search should drop candidates below the vector floor (got '${hy_dropped}')"
    hy_direct="$(MEMTHENA_SERVICE_SOCKET=/dev/null/none mcp_hybrid)"
    "$cli" service start >/dev/null
    hy_miss="$(mcp_hybrid)"
    hy_hit=""
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
      before="$(hy_hits)"; out="$(mcp_hybrid)"; after="$(hy_hits)"
      if [ "${after:-0}" -gt "${before:-0}" ]; then hy_hit="$out"; break; fi
      sleep 0.2
    done
    if ! "$cli" service stop >"$fixture/hy-stop.out" 2>"$fixture/hy-stop.err"; then :; fi
    [ -n "$hy_hit" ] || fail "MCP brain_search was never answered from the service"
    [ "$hy_miss" = "$hy_direct" ] || { diff <(printf '%s\n' "$hy_direct") <(printf '%s\n' "$hy_miss") >&2; fail "MCP answer differs on a service miss"; }
    [ "$hy_hit" = "$hy_direct" ] || { diff <(printf '%s\n' "$hy_direct") <(printf '%s\n' "$hy_hit") >&2; fail "MCP answer differs on a service hit"; }
    python3 - "$hy_direct" "$hy_dropped" <<'PY'
import json, sys
want = int(sys.argv[2])
by_id = {m["id"]: m["result"] for m in (json.loads(l) for l in sys.argv[1].splitlines() if l.strip())}
sc = by_id[2]["structuredContent"]
assert sc["dropped_below_vector_floor"] == want, (sc, want)
assert sc["lookup_service_fallback"] is False, sc
rc = by_id[3]["structuredContent"]
rj = json.loads(by_id[3]["content"][0]["text"])
assert rj["lookup_service_fallback"] is False and rc["lookup_service_fallback"] is False, (rj, rc)
print(f"MCP hybrid dropped_below_vector_floor={want} matches search metadata; served and direct answers identical")
PY
    ;;
  *) printf 'recall-degraded-metadata self-check: hybrid retrieval unavailable (mode=%s); skipping MCP hybrid floor check\n' "${hy_mode:-unknown}" ;;
esac
if [ -n "$hy_saved_sock" ]; then export MEMTHENA_SERVICE_SOCKET="$hy_saved_sock"; else unset MEMTHENA_SERVICE_SOCKET; fi
unset MEMTHENA_SERVICE_CACHE
rm -rf "$hy_sockdir"

# 5. bridge recall --require-evidence on a project with no canonical records
#    reports the applied limit, not null.
em_vault="$fixture/empty-vault"; em_work="$fixture/empty-work"
mkdir -p "$em_vault" "$em_work"; git -C "$em_work" init -q
"$cli" --root "$em_vault" project ensure "$em_work" --id proj_meta_empty >/dev/null
printf 'anything at all\n' >"$fixture/empty-query.txt"
em_out="$(MEMTHENA_EMBED=0 "$cli" --root "$em_vault" bridge recall --source-root "$em_work" --query-file "$fixture/empty-query.txt" --require-evidence)"
python3 - "$em_out" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert isinstance(d["applied_limit"], int) and d["applied_limit"] > 0, d
assert d["dropped_below_vector_floor"] == 0, d
assert d["retrieval"]["applied_limit"] == d["applied_limit"], d["retrieval"]
print("empty-project require-evidence applied_limit ok")
PY

# MCP brain_search gets content and metadata from exactly one CLI search.
mkdir -p "$fixture/single"
cat > "$fixture/single/cli" <<'EOF'
#!/usr/bin/env bash
for arg in "$@"; do [ "$arg" != search ] || printf 'search\n' >>"$SINGLE_LOG"; done
exec "$SINGLE_CLI" "$@"
EOF
chmod +x "$fixture/single/cli"
core="${MEMTHENA_CORE_BIN:-$repo_root/bin/memthena-core}"
[ -x "$core" ] || core="$repo_root/core/target/release/memthena-core"
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"brain_search","arguments":{"project_id":"proj_meta","query":"retry policy","limit":2}}}' |
  (cd "$work" && SINGLE_LOG="$fixture/single/log" SINGLE_CLI="$cli" MEMTHENA_EMBED=0 "$core" mcp --cli "$fixture/single/cli" --root "$vault" --cwd "$work") >"$fixture/single/out"
[ "$(cat "$fixture/single/log")" = search ] || fail "MCP brain_search did not execute exactly one CLI search"
grep -q '"structuredContent"' "$fixture/single/out" || fail "single search returned no structured metadata"

printf 'recall-degraded-metadata self-check passed (extended)\n'
