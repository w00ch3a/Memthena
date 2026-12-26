#!/usr/bin/env bash
# Resident lookup service: answers match the CLI path, die with the vault
# generation counter and the mtime sweep, never cross principals or leak an
# owner-only secret, the socket is owner-only, and lookups fall back silently
# when the service is down, unsafe or stale.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
# shellcheck source=tests/daemon-harness.sh
source "$repo_root/tests/daemon-harness.sh"
daemon_harness_init
fixture="$MEMTHENA_DAEMON_HOME/fixture"
mkdir -p "$fixture"
export MEMTHENA_SERVICE_SWEEP_SECONDS=1
cleanup() { "$cli" service stop >/dev/null; [ -n "${KEEP:-}" ] || rm -rf "$fixture"; }
fail() { printf 'lookup service self-check: %s\n' "$*" >&2; exit 1; }

workspace="$fixture/workspace"; vault="$fixture/vault"; project_id=proj_lookup_service_test
mkdir -p "$workspace"; git -C "$workspace" init -q
"$cli" --root "$vault" project ensure "$workspace" --id "$project_id" >/dev/null
project="$vault/projects/$project_id"; mkdir -p "$project/okf/claims"
secret_value="abcd1234efgh5678ijkl9012mnop"
claim() {
  local id="$1" title="$2" extra="$3" body="$4"
  printf -- '---\ntype: Claim\ntitle: %s\nstatus: stable\nbrain_project_id: %s\nbrain_claim_id: %s\nbrain_review_state: approved\nbrain_sensitivity: internal\nbrain_source_authority: repository\nbrain_schema_version: 3\n%s---\n# %s\n\n%s\n' "$title" "$project_id" "$id" "$extra" "$title" "$body" >"$project/okf/claims/$id.md"
}
claim public "Lantern public note" "" "Lantern harbour schedule."
claim scoped "Lantern alpha note" "brain_principal: agent:alpha\n" "Lantern harbour alpha only."
claim owner "Lantern owner note" "" "Lantern harbour token = \"$secret_value\""

# A socket path that cannot exist makes the CLI compute the answer itself.
direct() { MEMTHENA_SERVICE_SOCKET=/dev/null/none "$cli" --root "$vault" search "$project_id" lantern --limit 10 --explain "$@"; }
served() { "$cli" --root "$vault" search "$project_id" lantern --limit 10 --explain "$@"; }
hits() { "$cli" service status | sed -n 's/.* hits=\([0-9]*\).*/\1/p'; }
misses() { "$cli" service status | sed -n 's/.* misses=\([0-9]*\).*/\1/p'; }
# Ask until the service answers (the first answer is handed over in the background).
served_hit() {
  local before after tries=0 out
  while [ "$tries" -lt 30 ]; do
    before="$(hits)"; out="$(served "$@")"; after="$(hits)"
    [ "$after" -gt "$before" ] && { printf '%s\n' "$out"; return 0; }
    sleep 0.2; tries=$((tries + 1))
  done
  fail "service never answered from memory"
}

[ "$("$cli" service status)" = "service=stopped" ] || fail "the CLI alone must not start the service"
"$cli" service start >/dev/null
[ -S "$MEMTHENA_SERVICE_SOCKET" ] || fail "socket missing"
mode="$(stat -c '%a' "$MEMTHENA_SERVICE_SOCKET" 2>/dev/null || stat -f '%Lp' "$MEMTHENA_SERVICE_SOCKET")"
dmode="$(stat -c '%a' "$(dirname "$MEMTHENA_SERVICE_SOCKET")" 2>/dev/null || stat -f '%Lp' "$(dirname "$MEMTHENA_SERVICE_SOCKET")")"
[ "$mode" = 600 ] || fail "socket mode $mode, want 600"
[ "$dmode" = 700 ] || fail "socket dir mode $dmode, want 700"

# Connect first and write later. The service must wait for the request.
python3 -c '
import socket, struct, sys, time
path = sys.argv[1]
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.settimeout(5)
sock.connect(path)
time.sleep(1.2)
body = b"{\"op\":\"ping\"}"
sock.sendall(struct.pack(">I", len(body)) + body)
header = sock.recv(4)
if len(header) != 4:
    raise SystemExit("delayed ping got no reply")
size = struct.unpack(">I", header)[0]
reply = b""
while len(reply) < size:
    chunk = sock.recv(size - len(reply))
    if not chunk:
        raise SystemExit("delayed ping reply truncated")
    reply += chunk
if b"\"ok\":true" not in reply:
    raise SystemExit("delayed ping reply: " + reply.decode())
' "$MEMTHENA_SERVICE_SOCKET" || fail "delayed client was dropped"

# Same answers as the CLI path, for every principal, served from memory.
want_plain="$(direct)"; want_alpha="$(direct --principal agent:alpha)"
want_owner="$(MEMTHENA_OWNER_PRINCIPAL=owner direct --principal owner)"
[ "$(served_hit)" = "$want_plain" ] || fail "plain answer differs"
[ "$(served_hit --principal agent:alpha)" = "$want_alpha" ] || fail "principal answer differs"
[ "$(MEMTHENA_OWNER_PRINCIPAL=owner served_hit --principal owner)" = "$want_owner" ] || fail "owner answer differs"
printf '%s\n' "$want_owner" | grep -q 'Lantern owner note' || fail "fixture: owner should see the secret-bearing record"
want_beta="$(MEMTHENA_OWNER_PRINCIPAL=owner direct --principal agent:beta)"
printf '%s\n' "$want_alpha$want_beta" | grep -q 'Lantern owner note' && fail "fixture: secret-bearing record visible to a non-owner principal"
printf '%s\n' "$want_beta" | grep -q 'Lantern alpha note' && fail "fixture: scoped record visible to another principal"
# A cached owner answer never reaches another principal, and secrets never hit disk or logs.
[ "$(MEMTHENA_OWNER_PRINCIPAL=owner served --principal agent:beta)" = "$want_beta" ] || fail "owner answer crossed to another principal"
[ "$(MEMTHENA_OWNER_PRINCIPAL=owner served_hit --principal agent:beta)" = "$want_beta" ] || fail "cached non-owner answer differs"
[ "$(served --principal agent:alpha)" = "$want_alpha" ] || fail "answer crossed between principals"
if grep -rqs -- "$secret_value" "$MEMTHENA_SERVICE_CACHE" "$(dirname "$MEMTHENA_SERVICE_SOCKET")"; then fail "secret written to the service cache or log"; fi
ls "$MEMTHENA_SERVICE_CACHE"/*/catalogue.sqlite >/dev/null 2>&1 || fail "catalogue missing from the cache folder"
find "$vault" -name '*.sqlite' | grep -q . && fail "service wrote an index into the vault"

# A CLI write bumps the generation counter; the next lookup sees the new record.
gen_before="$(cat "$vault/.locks/generation" 2>/dev/null || true)"
"$cli" --root "$vault" topic add "$project_id" "Lantern fresh topic" >/dev/null
[ "$(cat "$vault/.locks/generation")" != "$gen_before" ] || fail "write did not bump the generation"
after_write="$(served)"
[ "$after_write" = "$(direct)" ] || fail "stale answer after a CLI write"
printf '%s\n' "$after_write" | grep -q 'Lantern fresh topic' || fail "new topic missing after write"
served_hit >/dev/null

# An edit made outside the CLI is caught by the mtime sweep.
claim public "Lantern public note revised" "" "Lantern harbour schedule revised."
sleep 3
[ "$(served)" = "$(direct)" ] || fail "stale answer after an outside edit"

# Unsafe socket (group-readable) is ignored: same answer, no hit counted.
before="$(hits)"; chmod 660 "$MEMTHENA_SERVICE_SOCKET"
[ "$(served)" = "$(direct)" ] || fail "answer differs with unsafe socket"
chmod 600 "$MEMTHENA_SERVICE_SOCKET"; [ "$(hits)" = "$before" ] || fail "client used an unsafe socket"

# Down: stopped, or killed leaving a dead socket file -> silent fallback.
"$cli" service stop >/dev/null
[ ! -S "$MEMTHENA_SERVICE_SOCKET" ] || fail "stop left the socket"
[ "$(served 2>&1)" = "$(direct 2>&1)" ] || fail "fallback differs with service stopped"
"$cli" service start >/dev/null
pid="$("$cli" service status | sed -n 's/.* pid=\([0-9]*\).*/\1/p')"; kill -9 "$pid"; sleep 0.3
[ -S "$MEMTHENA_SERVICE_SOCKET" ] || fail "fixture: expected a dead socket file"
[ "$(served 2>&1)" = "$(direct 2>&1)" ] || fail "fallback differs with a dead socket"
"$cli" service start >/dev/null || fail "restart over a dead socket failed"

# A miss is one service call: the top-level lookup does not ask again from inside search.
before="$(misses)"; served --label one-miss-check >/dev/null; after="$(misses)"
[ $((after - before)) = 1 ] || fail "a top-level search miss asked the service $((after - before)) times"

# No off-switch: the old MEMTHENA_SERVICE=0 is ignored (same answer, served).
before="$(hits)"; served_hit >/dev/null
MEMTHENA_SERVICE=0 served >/dev/null; [ "$(hits)" -gt "$before" ] || fail "MEMTHENA_SERVICE=0 still bypasses the service"

# MCP starts the service on its own, and an MCP miss is one service call too.
"$cli" service stop >/dev/null
mcp_search() {
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"brain_search","arguments":{"query":"lantern"}}}' |
    (cd "$workspace" && "$cli" --root "$vault" mcp serve 2>/dev/null)
}
mcp_search >/dev/null
[ "$("$cli" service status | head -n 1 | cut -d' ' -f1)" = service=running ] || fail "MCP did not start the service"
h0="$(hits)"
mcp_want="$(MEMTHENA_SERVICE_SOCKET=/dev/null/none mcp_search)"
printf '%s\n' "$mcp_want" | grep -q 'Lantern public' || fail "fixture: MCP search should find the public note"
mcp_got="$(mcp_search)"; [ "$mcp_got" = "$mcp_want" ] || { diff <(printf "%s\n" "$mcp_want") <(printf "%s\n" "$mcp_got") >&2; fail "MCP answer differs with the service"; }
sleep 0.5; tries=0; while [ "$tries" -lt 30 ] && [ "$(hits)" = "$h0" ]; do mcp_search >/dev/null; sleep 0.2; tries=$((tries + 1)); done
[ "$(hits)" -gt "$h0" ] || fail "MCP never answered from the service"
[ "$(mcp_search)" = "$mcp_want" ] || fail "MCP answer from the service differs"

# The service does not outlive its socket (hosts start it on their own).
pid="$("$cli" service status | sed -n 's/.* pid=\([0-9]*\).*/\1/p')"
rm -f "$MEMTHENA_SERVICE_SOCKET"; tries=0
while [ "$tries" -lt 30 ] && kill -0 "$pid" 2>/dev/null; do sleep 0.2; tries=$((tries + 1)); done
kill -0 "$pid" 2>/dev/null && fail "service kept running after its socket was removed"
printf 'lookup service self-check passed\n'
