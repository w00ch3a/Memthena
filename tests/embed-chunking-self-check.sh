#!/usr/bin/env bash
# 0.18: chunked embedding. With MEMTHENA_EMBED=local a record longer than
# LBEMBED_CHUNK_TOKENS also gets one vector per overlapping window (the
# "chunk:" lines of the embedding file, indexed in vector-chunks.tsv), and
# search scores a record by its best window. Synthetic data only.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-embed-chunking.XXXXXX")"
cleanup() { [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }
trap cleanup EXIT
fail() { printf 'embed-chunking self-check: %s\n' "$*" >&2; exit 1; }
[ -f "$repo_root/models/lbembed-v2-int4.bin" ] || { printf 'embed-chunking-self-check=skipped (no model)\n'; exit 0; }
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 MEMTHENA_OFFLINE=1 PYTHONDONTWRITEBYTECODE=1
unset MEMTHENA_EMBEDDER MEMTHENA_QUERY_EMBEDDER MEMTHENA_EMBEDDER_VERSION MEMTHENA_EMBED MEMTHENA_CHUNK_MEAN LBEMBED_MODEL LBEMBED_CHUNK_TOKENS LBEMBED_CHUNK_OVERLAP LBEMBED_CHUNK_MAX MEMTHENA_REVIEW_POLICY
emb="$repo_root/models/lbembed.py"

# 1. The embedder: chunk windows, overlap, cap; plain output unchanged.
python3 - "$repo_root/models" <<'PY' || fail 'chunk windows are wrong'
import sys
sys.path.insert(0, sys.argv[1]); import lbembed
m = lbembed.LBEmbed(sys.argv[1] + "/lbembed-v2-int4.bin")
text = " ".join("word%d" % (i % 7) if i % 3 else "river" for i in range(900))
ids = m.token_ids(text, limit=10 ** 6)
ch = m.chunks(text, 100, 25, 64)
assert all(len(c) == 100 for c in ch[:-1]) and 0 < len(ch[-1]) <= 100, [len(c) for c in ch]
for a, b in zip(ch, ch[1:]): assert a[-25:] == b[:25], "neighbouring chunks must share 25 tokens"
assert sum(len(c) for c in ch) - 25 * (len(ch) - 1) == len(ids), "chunks must cover every token"
assert len(m.chunks(text, 100, 25, 3)) == 3, "LBEMBED_CHUNK_MAX cap"
assert m.chunks("a short note about rivers", 100, 25, 64) == [], "short text has no chunks"
assert len(m.chunks(text, 5000, 0, 64)[0]) <= m.maxtok, "chunk size is capped at max_tokens"
PY
long="$fixture/long.txt"
python3 -c 'import sys; sys.stdout.write(" ".join(["The quarterly budget spreadsheet lists office supplies and printer toner."] * 120) + " Afterwards the violinist tuned her cello at the philharmonic hall.\n")' >"$long"
plain="$(python3 "$emb" "$long")"
[ "$(printf '%s\n' "$plain" | wc -l | tr -d ' ')" = 3 ] || fail 'plain output must stay three lines'
chunked="$(LBEMBED_CHUNK_TOKENS=128 LBEMBED_CHUNK_OVERLAP=32 python3 "$emb" "$long")"
[ "$(printf '%s\n' "$chunked" | sed -n '1,3p')" = "$plain" ] || fail 'chunking changed the record vector'
[ "$(printf '%s\n' "$chunked" | sed -n '4,$p' | grep -cv '^chunk: ')" = 0 ] || fail 'unexpected line after the vector'
[ "$(printf '%s\n' "$chunked" | grep -c '^chunk: ')" -ge 8 ] || fail 'long text produced too few chunks'
printf 'short note\n' >"$fixture/short.txt"
[ "$(LBEMBED_CHUNK_TOKENS=128 python3 "$emb" "$fixture/short.txt" | wc -l | tr -d ' ')" = 3 ] || fail 'short text got chunk lines'
if LBEMBED_CHUNK_TOKENS=abc python3 "$emb" "$long" >"$fixture/out" 2>"$fixture/err"; then fail 'non-numeric chunk size accepted'; fi

# 2. The CLI: sidecar index, one row per record in vectors.tsv, best-window scoring.
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_chunk
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$ws" --id "$pid" >/dev/null
cdir="$vault/projects/$pid/okf/claims"; mkdir -p "$cdir"
rec() { printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' "brain_project_id: $pid" "brain_claim_id: $1" 'brain_review_state: approved' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# $2" '' >"$cdir/$1.md"; cat >>"$cdir/$1.md"; }
rec long-note 'Quarterly notes' <"$long"
printf 'Garden hose and lawn mower stored in the shed.\n' | rec shed 'Shed'
printf 'Weekly grocery list with apples and bread.\n' | rec groceries 'Groceries'
gen() { find "$MEMTHENA_CACHE_DIR" -type d -path "*/$pid/indexes/generations/*" -prune | sort | tail -1; }
embdir() { find "$MEMTHENA_CACHE_DIR" -type d -path "*/$pid/indexes/embeddings" | head -1; }
q='violinist tuned cello philharmonic hall'
score() { awk -F '\t' '$1 == "okf/claims/long-note.md" { print $2 }' "$1"; }
LBEMBED_CHUNK_TOKENS=0 MEMTHENA_EMBED=local b index build "$pid" >/dev/null
[ "$(tail -n +2 "$(gen)/vector-chunks.tsv" | wc -l | tr -d ' ')" = 0 ] || fail 'LBEMBED_CHUNK_TOKENS=0 wrote chunk rows'
ls "$(embdir)" | grep -q -- '-unspecified.txt$' || fail 'chunking off must keep the old vector files'
LBEMBED_CHUNK_TOKENS=0 MEMTHENA_EMBED=local b search "$pid" "$q" --strategy vector >"$fixture/o0"
MEMTHENA_EMBED=local LBEMBED_CHUNK_TOKENS=128 b index build "$pid" >/dev/null
g="$(gen)"
ls "$(embdir)" | grep -q -- '-lbembed-v2-int4-c128o32.txt$' || fail 'chunk settings are not part of the embedder version'
[ "$(awk -F '\t' 'NR > 1 { print $1 }' "$g/vector-chunks.tsv" | sort -u)" = 'okf/claims/long-note.md' ] || fail "only the long record should have chunks"
[ "$(awk -F '\t' 'NR > 1' "$g/vectors.tsv" | wc -l | tr -d ' ')" = "$(awk -F '\t' 'NR > 1' "$g/manifest.tsv" | wc -l | tr -d ' ')" ] || fail 'vectors.tsv must keep one row per record'
MEMTHENA_EMBED=local LBEMBED_CHUNK_TOKENS=128 b search "$pid" "$q" --strategy vector --metadata-file "$fixture/m1" >"$fixture/o1"
grep -q '^vector_index=current' "$fixture/m1" && grep -q '^degraded=false' "$fixture/m1" || fail "chunked index not current: $(grep -E 'vector_index|degraded' "$fixture/m1")"
[ "$(sed -n 2p "$fixture/o1" | cut -f1)" = okf/claims/long-note.md ] || fail "best window did not rank the long record first: $(cat "$fixture/o1")"
awk -v a="$(score "$fixture/o0")" -v b="$(score "$fixture/o1")" 'BEGIN { exit !(b > a + 0.05) }' || fail "chunking did not raise the tail match: $(score "$fixture/o0") -> $(score "$fixture/o1")"
MEMTHENA_EMBED=local LBEMBED_CHUNK_TOKENS=128 MEMTHENA_CHUNK_MEAN=1 b search "$pid" "$q" --strategy vector >"$fixture/o2"
awk -v a="$(score "$fixture/o2")" -v b="$(score "$fixture/o1")" 'BEGIN { exit !(a < b) }' || fail 'MEMTHENA_CHUNK_MEAN=1 must score the mean, below the best window'
MEMTHENA_EMBED=local LBEMBED_CHUNK_TOKENS=128 b search "$pid" "$q" --strategy hybrid --metadata-file "$fixture/m3" >"$fixture/o3"
grep -q '^degraded=false' "$fixture/m3" || fail 'hybrid degraded with chunks'
# Defaults with Memthena's chunked embedder: always fuse, alpha 0.5; env still overrides.
grep -qx 'retrieval_mode=hybrid-zscore' "$fixture/m3" && grep -qx 'fusion_alpha=0.5' "$fixture/m3" || fail "chunked hybrid defaults: $(grep -E 'retrieval_mode|fusion_alpha' "$fixture/m3")"
MEMTHENA_EMBED=local MEMTHENA_FUSION_ALPHA=0.4 b search "$pid" "$q" --strategy hybrid --metadata-file "$fixture/m4" >"$fixture/o4"
grep -qx 'fusion_alpha=0.4' "$fixture/m4" || fail 'MEMTHENA_FUSION_ALPHA no longer overrides the chunked default'
if MEMTHENA_EMBED=local MEMTHENA_CHUNK_MEAN=2 b search "$pid" "$q" --strategy hybrid >"$fixture/out" 2>"$fixture/err"; then fail 'MEMTHENA_CHUNK_MEAN=2 accepted'; fi
grep -q 'MEMTHENA_CHUNK_MEAN' "$fixture/err" || fail "bad MEMTHENA_CHUNK_MEAN reason: $(cat "$fixture/err")"

# 3. A malformed chunk line is an invalid vector: the build fails closed.
stub="$fixture/bad-embedder"
printf '%s\n' '#!/usr/bin/env bash' 'printf "model: stub\ndimensions: 2\nvector: 0.1 0.2\nchunk: 0.1\n"' >"$stub"; chmod +x "$stub"
if MEMTHENA_EMBEDDER="$stub" MEMTHENA_EMBEDDER_VERSION=bad b index build "$pid" >"$fixture/out" 2>&1; then fail 'malformed chunk line accepted'; fi
printf '%s\n' '#!/usr/bin/env bash' 'printf "model: stub\ndimensions: 2\nvector: 0.1 0.2\nchunk: 0.3 0.4\n"' >"$stub"
MEMTHENA_EMBEDDER="$stub" MEMTHENA_EMBEDDER_VERSION=good b index build "$pid" >/dev/null || fail 'well-formed chunk lines rejected'
printf '%s\n' 'embed-chunking-self-check=ok'
