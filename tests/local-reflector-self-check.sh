#!/usr/bin/env bash
# 0.17 #1: the bring-your-own reflector (`reflect run --provider openai-compatible`;
# not the recommended path, see extractor-self-check.sh) against
# a stdlib OpenAI-compatible stub on 127.0.0.1 (random port).  Valid JSON gives
# candidates; malformed JSON exits 69 with none; a secret is blocked; a
# non-loopback URL is refused before any connection; a long episode is split
# so every request fits MEMTHENA_LOCAL_LLM_CONTEXT.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-openai-compatible.XXXXXX")"
stub_pid=""
cleanup() { [ -z "$stub_pid" ] || kill "$stub_pid" 2>/dev/null || true; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }
trap cleanup EXIT
fail() { printf 'local-reflector self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0
unset MEMTHENA_REFLECTOR MEMTHENA_LOCAL_LLM_URL MEMTHENA_LOCAL_LLM_MODEL MEMTHENA_LOCAL_LLM_ALLOW_HOSTS MEMTHENA_LOCAL_LLM_CONTEXT MEMTHENA_REQUIRE_QUOTE MEMTHENA_OFFLINE MEMTHENA_REVIEW_POLICY
state="$fixture/stub"; mkdir -p "$state"
python3 "$repo_root/tests/fixtures/openai_stub.py" "$state" &
stub_pid=$!
# Up to 30 s: a cold Python on a loaded CI runner can take more than 5 s.
for _ in $(seq 1 300); do [ -s "$state/port" ] && break; ps -p "$stub_pid" >/dev/null || break; sleep 0.1; done
[ -s "$state/port" ] || fail 'stub server did not start'
export MEMTHENA_LOCAL_LLM_URL="http://127.0.0.1:$(cat "$state/port")/v1"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_localref
b project ensure "$ws" --id "$pid" >/dev/null
src="$fixture/notes.md"
printf '%s\n' '# Deploy notes' '' 'User: we deploy the billing service on Friday mornings only.' 'Assistant: noted, billing deploys happen on Friday mornings.' >"$src"
b ingest-source "$pid" "$src" >/dev/null
pdir="$vault/projects/$pid"

# There is no default model: without MEMTHENA_LOCAL_LLM_MODEL it refuses (64) and writes nothing.
printf '{"candidates": []}' >"$state/reply.txt"
set +e; out="$(b reflect run "$pid" --provider openai-compatible 2>&1)"; rc=$?; set -e
[ "$rc" != 0 ] && printf '%s' "$out" | grep -q 'MEMTHENA_LOCAL_LLM_MODEL is required' || fail "missing model must be refused (rc=$rc): $out"
[ ! -s "$state/requests.jsonl" ] || ! grep -q 'chat/completions' "$state/requests.jsonl" || fail 'missing model still called the server'
export MEMTHENA_LOCAL_LLM_MODEL=stub-model

# (a) canned valid JSON -> candidates queued, reflect=complete, model recorded.
cat >"$state/reply.txt" <<'JSON'
{"candidates": [
 {"kind": "claim", "title": "Billing deploys on Friday mornings", "statement": "The billing service is deployed on Friday mornings only.", "quote": "we deploy the billing service on Friday mornings only", "confidence": 0.8, "risk": "low", "sensitivity": "internal"},
 {"kind": "bogus", "title": "dropped", "statement": "dropped", "quote": "x", "confidence": 0.5, "risk": "low", "sensitivity": "internal"}
]}
JSON
out="$(b reflect run "$pid" --provider openai-compatible 2>&1)" || fail "valid run failed: $out"
printf '%s' "$out" | grep -q 'reflect=complete' || fail "no reflect=complete: $out"
review="$(grep -l 'brain_provider_id: memthena-openai-compatible' "$pdir"/review/*.md | head -1 || true)"
[ -n "$review" ] || fail "no local-reflector candidate queued: $out"
[ "$(grep -l 'brain_provider_id: memthena-openai-compatible' "$pdir"/review/*.md | wc -l | tr -d ' ')" = 1 ] || fail 'invalid candidate was not dropped'
grep -q '^brain_writer_model: "stub-model"' "$review" || fail 'writer model not recorded'
grep -q '^brain_evidence_quote: "we deploy the billing service' "$review" || fail 'quote not kept'
grep -q '"json_schema"' "$state/requests.jsonl" || fail 'request did not ask for json_schema output'
grep -q 'reflection-complete' "$pdir/audit.v2.tsv" || fail 'reflection not audited'

# (b) malformed JSON -> exit 69, no new candidates, episode not marked reflected again.
before="$(ls "$pdir/review" | wc -l | tr -d ' ')"
printf 'not json {' >"$state/reply.txt"
set +e; out="$(b reflect run "$pid" --provider openai-compatible --force 2>&1)"; rc=$?; set -e
[ "$rc" = 69 ] || fail "malformed reply should exit 69 (rc=$rc): $out"
[ "$(ls "$pdir/review" | wc -l | tr -d ' ')" = "$before" ] || fail 'malformed reply created candidates'

# (c) a candidate carrying a secret is blocked by the secret scanner.
printf '{"candidates": [{"kind": "claim", "title": "Deploy key", "statement": "The deploy key is AKIAABCDEFGHIJKLMNOP for billing.", "quote": "we deploy the billing service on Friday mornings only", "confidence": 0.9, "risk": "low", "sensitivity": "internal"}]}' >"$state/reply.txt"
set +e; out="$(b reflect run "$pid" --provider openai-compatible --force 2>&1)"; rc=$?; set -e
if grep -rq 'AKIAABCDEFGHIJKLMNOP' "$pdir/review" "$pdir/okf" 2>/dev/null; then fail 'secret candidate reached review or canonical'; fi
ls "$pdir"/quarantine/redaction_*.txt >/dev/null 2>&1 || fail "secret candidate not quarantined (rc=$rc): $out"

# (d) a non-loopback URL without the allow list is refused, no connection made.
lines_before="$(wc -l <"$state/requests.jsonl")"
set +e; out="$(MEMTHENA_LOCAL_LLM_URL=http://192.0.2.10:11434/v1 b reflect run "$pid" --provider openai-compatible --force 2>&1)"; rc=$?; set -e
[ "$rc" = 69 ] || fail "remote URL should be refused with 69 (rc=$rc): $out"
printf '%s' "$out" | grep -q 'MEMTHENA_LOCAL_LLM_ALLOW_HOSTS' || fail "refusal does not name the allow list: $out"
# The allow list is honoured only when offline mode is off.
set +e; out="$(MEMTHENA_OFFLINE=1 MEMTHENA_LOCAL_LLM_ALLOW_HOSTS=192.0.2.10 MEMTHENA_LOCAL_LLM_URL=http://192.0.2.10:11434/v1 b reflect run "$pid" --provider openai-compatible --force 2>&1)"; rc=$?; set -e
[ "$rc" = 69 ] && printf '%s' "$out" | grep -q 'MEMTHENA_OFFLINE' || fail "offline mode must override the allow list (rc=$rc): $out"
[ "$(wc -l <"$state/requests.jsonl")" = "$lines_before" ] || fail 'a refused endpoint was contacted'

# (e) an over-long episode is chunked to fit MEMTHENA_LOCAL_LLM_CONTEXT.
long="$fixture/long.md"
{ printf '# Long session\n\n'; for i in $(seq 1 120); do printf 'User: turn %s asks about the release checklist item number %s in some detail.\nAssistant: turn %s answers with the checklist step %s and why it matters.\n' "$i" "$i" "$i" "$i"; done; } >"$long"
b ingest-source "$pid" "$long" >/dev/null
printf '{"candidates": []}' >"$state/reply.txt"
: >"$state/requests.jsonl"
out="$(MEMTHENA_LOCAL_LLM_CONTEXT=1024 MEMTHENA_LOCAL_LLM_MAX_OUTPUT=200 MEMTHENA_LOCAL_LLM_MAX_CHUNKS=64 MEMTHENA_LOCAL_LLM_MODEL=stub-model b reflect run "$pid" --provider openai-compatible --force 2>&1)" || fail "chunked run failed: $out"
python3 - "$state/requests.jsonl" <<'PY' || fail 'chunking check failed'
import json, sys
rows = [json.loads(line) for line in open(sys.argv[1], encoding="utf-8") if line.strip()]
chats = [r for r in rows if r["path"].endswith("/chat/completions")]
assert len(chats) >= 3, f"expected several chunks, got {len(chats)}"
for r in chats:
    body = r["body"]
    prompt = sum(len(m["content"].encode()) for m in body["messages"]) + len(json.dumps(body.get("response_format", "")).encode())
    assert (prompt + 3) // 4 + body["max_tokens"] <= 1024, (prompt, body["max_tokens"])
    user = body["messages"][1]["content"]
    # Whole speaker turns: a chunk never starts mid-turn.
    text = user.split("<<<EPISODE\n", 1)[1]
    first = text.lstrip().splitlines()[0] if text.strip() else ""
    assert first.startswith(("User:", "Assistant:", "#", "Source")) or "turn" not in first, first
PY

# MEMTHENA_REFLECTOR=openai-compatible selects it too; work enqueue accepts the name.
printf '{"candidates": []}' >"$state/reply.txt"
MEMTHENA_REFLECTOR=openai-compatible b reflect run "$pid" --force --limit 1 >/dev/null 2>&1 || fail 'MEMTHENA_REFLECTOR=openai-compatible did not run'
ep="$(find "$pdir/episodes" -name '*.md' | sort | head -1)"
b work enqueue "$pid" reflect "${ep#"$pdir"/}" --provider openai-compatible >/dev/null || fail 'work enqueue --provider openai-compatible refused'
MEMTHENA_WORK_AUTORUN=0 b work run-once "$pid" | grep -q 'work=committed' || fail 'work run-once with the openai-compatible provider did not commit'
printf '%s\n' 'local-reflector-self-check=ok'
