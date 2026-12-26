#!/usr/bin/env bash
# 0.17 #5: MEMTHENA_EMBED=local is Memthena's own embedder (lbembed, no
# network).  The bring-your-own MEMTHENA_EMBED=openai-compatible embeds through
# an OpenAI-compatible /embeddings endpoint (stdlib stub on 127.0.0.1), needs
# MEMTHENA_LOCAL_EMBED_MODEL (no default).  Hybrid search uses it;
# the model and dimensions are the embedder version (a change builds new
# vectors); a down server falls back to lexical, says degraded, exits 0; a
# non-loopback address is refused.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-local-embedder.XXXXXX")"
stub_pid=""
cleanup() { [ -z "$stub_pid" ] || kill "$stub_pid" 2>/dev/null || true; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }
trap cleanup EXIT
fail() { printf 'local-embedder self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 MEMTHENA_VECTOR_GATE=always PYTHONPYCACHEPREFIX="${PYTHONPYCACHEPREFIX:-$fixture/pycache}"
unset MEMTHENA_EMBEDDER MEMTHENA_QUERY_EMBEDDER MEMTHENA_EMBEDDER_VERSION MEMTHENA_LOCAL_EMBED_URL MEMTHENA_LOCAL_EMBED_MODEL MEMTHENA_LOCAL_EMBED_DIMENSIONS MEMTHENA_OFFLINE MEMTHENA_LOCAL_LLM_ALLOW_HOSTS MEMTHENA_REVIEW_POLICY
state="$fixture/stub"; mkdir -p "$state"
python3 "$repo_root/tests/fixtures/openai_stub.py" "$state" &
stub_pid=$!
# Up to 30 s: a cold Python on a loaded CI runner can take more than 5 s.
for _ in $(seq 1 300); do [ -s "$state/port" ] && break; ps -p "$stub_pid" >/dev/null || break; sleep 0.1; done
[ -s "$state/port" ] || fail 'stub server did not start'
export MEMTHENA_LOCAL_LLM_URL="http://127.0.0.1:$(cat "$state/port")/v1" MEMTHENA_EMBED=local
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_localembed
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
add() { printf '%s\n' '---' 'type: ReviewItem' "title: \"$2\"" "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_source_authority: provider' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "human://fixture"' 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$pdir/review/$1.md"
  b review decide "$pid" "$1" approved --actor human:fixture --reason fixture >/dev/null; }
add e1 'Billing deploy day' 'Billing deploys happen on Friday mornings.'
add e2 'Kettle colour' 'The office kettle is crimson enamel.'
echo 8 >"$state/dims"
emb_dir() { find "$MEMTHENA_CACHE_DIR" -type d -path "*/$pid/indexes/embeddings" | head -1; }
# MEMTHENA_EMBED=local: Memthena's own embedder; the stub server is never called.
if [ -f "$repo_root/models/lbembed-v2-int4.bin" ]; then
  b index build "$pid" >/dev/null
  [ -n "$(emb_dir)" ] && [ -n "$(ls "$(emb_dir)")" ] || fail 'MEMTHENA_EMBED=local wrote no Memthena vectors'
  grep -qh '^model: lbembed' "$(emb_dir)"/*.txt || fail 'MEMTHENA_EMBED=local did not use the Memthena embedder'
  [ ! -s "$state/requests.jsonl" ] || ! grep -q '/embeddings' "$state/requests.jsonl" || fail 'MEMTHENA_EMBED=local called a server'
  rm -rf "$(emb_dir)"
fi
# Bring-your-own: no default model.
printf 'x\n' >"$fixture/x.txt"
if MEMTHENA_EMBED=openai-compatible python3 "$repo_root/lib/local_embedder.py" "$fixture/x.txt" 2>"$fixture/err" >/dev/null; then fail 'embedder ran without a model'; fi
grep -q 'MEMTHENA_LOCAL_EMBED_MODEL is not set' "$fixture/err" || fail "missing-model reason: $(cat "$fixture/err")"
export MEMTHENA_EMBED=openai-compatible MEMTHENA_LOCAL_EMBED_MODEL=stub-embed
b index build "$pid" >/dev/null
emb_dir() { find "$MEMTHENA_CACHE_DIR" -type d -path "*/$pid/indexes/embeddings" | head -1; }
ls "$(emb_dir)" | grep -q 'openai-compatible-stub-embed.txt$' || fail 'no local vectors written'
grep -q '/embeddings' "$state/requests.jsonl" || fail 'embedding server not called'
out="$(b search "$pid" 'billing friday deploy' --strategy hybrid --metadata-file "$fixture/meta1")"
printf '%s' "$out" | grep -q 'okf/claims/e1.md' || fail "hybrid search lost the record: $out"
grep -q '^retrieval_mode=hybrid' "$fixture/meta1" && grep -q '^degraded=false' "$fixture/meta1" || fail "hybrid not used: $(head -2 "$fixture/meta1")"

# Changing dimensions changes the embedder version: new vectors are built.
echo 16 >"$state/dims"
MEMTHENA_LOCAL_EMBED_DIMENSIONS=16 b index build "$pid" >/dev/null
ls "$(emb_dir)" | grep -q 'openai-compatible-stub-embed-d16.txt$' || fail 'dimension change did not build new vectors'
grep -q '^dimensions: 16$' "$(ls "$(emb_dir)"/*-d16.txt | head -1)" || fail 'new vectors have the wrong size'
# A server that disagrees with the configured dimensions is a failed embed.
echo 8 >"$state/dims"
printf 'x\n' >"$fixture/x.txt"
if MEMTHENA_LOCAL_EMBED_DIMENSIONS=16 python3 "$repo_root/lib/local_embedder.py" "$fixture/x.txt" >/dev/null 2>&1; then fail 'dimension mismatch accepted'; fi

# Server down: lexical results, degraded, exit 0.
kill "$stub_pid"; wait "$stub_pid" 2>/dev/null || true; stub_pid=""
out="$(b search "$pid" 'kettle colour enamel' --strategy hybrid --metadata-file "$fixture/meta2")" || fail 'search failed with the server down'
printf '%s' "$out" | grep -q 'okf/claims/e2.md' || fail "lexical fallback lost the record: $out"
grep -q '^degraded=true' "$fixture/meta2" || fail "down server not reported as degraded: $(head -2 "$fixture/meta2")"
# Non-loopback address refused without the allow list.
if MEMTHENA_LOCAL_EMBED_URL=http://192.0.2.10:11434/v1 python3 "$repo_root/lib/local_embedder.py" "$fixture/x.txt" 2>"$fixture/err" >/dev/null; then fail 'remote embedder accepted'; fi
grep -q 'MEMTHENA_LOCAL_LLM_ALLOW_HOSTS' "$fixture/err" || fail "refusal reason missing: $(cat "$fixture/err")"
printf '%s\n' 'local-embedder-self-check=ok'
