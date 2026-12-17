#!/usr/bin/env bash
# 0.18: vector floor. With Memthena's own embedder on, hybrid search and packs no
# longer pad results with records only the vector search found and that are weak
# neighbours (low cosine, or far below the best cosine). Records the lexical search
# also found are never dropped. MEMTHENA_VECTOR_MIN / MEMTHENA_VECTOR_MARGIN (and
# --vector-min / --vector-margin) tune it; "off" disables each. Synthetic data only.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-vector-floor.XXXXXX")"
cleanup() { [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }
trap cleanup EXIT
fail() { printf 'vector-floor self-check: %s\n' "$*" >&2; exit 1; }
[ -f "$repo_root/models/lbembed-v2-int4.bin" ] || { printf 'vector-floor-self-check=skipped (no model)\n'; exit 0; }
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 MEMTHENA_OFFLINE=1 PYTHONDONTWRITEBYTECODE=1
unset MEMTHENA_EMBEDDER MEMTHENA_QUERY_EMBEDDER MEMTHENA_EMBEDDER_VERSION MEMTHENA_EMBED LBEMBED_MODEL LBEMBED_CHUNK_TOKENS LBEMBED_CHUNK_OVERLAP MEMTHENA_CHUNK_MEAN MEMTHENA_VECTOR_GATE MEMTHENA_FUSION_ALPHA MEMTHENA_VECTOR_MIN MEMTHENA_VECTOR_MARGIN MEMTHENA_REVIEW_POLICY
cli="$repo_root/bin/memthena"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_floor
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$ws" --id "$pid" >/dev/null
cdir="$vault/projects/$pid/okf/claims"; mkdir -p "$cdir"
rec() { printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' "brain_project_id: $pid" "brain_claim_id: $1" 'brain_review_state: approved' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# $2" '' >"$cdir/$1.md"; cat >>"$cdir/$1.md"; }
printf 'The staging deploy listens on port 8080.\n' | rec staging-port 'Staging port'
printf 'The staging deploy port moved to 8443 after the proxy change.\n' | rec port-new 'Staging port moved'
printf 'Host nas-01 at 10.0.4.11 holds the design share backups.\n' | rec nas-01 'Host nas-01'
printf 'Host nas-02 at 10.0.4.12 holds the video archive.\n' | rec nas-02 'Host nas-02'
printf 'Alex Chen uses laptop LT-4471 for payroll.\n' | rec alex 'Alex Chen'
printf 'Weekly grocery list with apples and bread.\n' | rec groceries 'Groceries'
printf 'The violinist tuned her cello at the philharmonic hall.\n' | rec music 'Music'
printf 'Garden hose and lawn mower stored in the shed.\n' | rec shed 'Shed'
q='staging deploy port'
count() { tail -n +2 "$1" | wc -l | tr -d ' '; }
meta() { awk -F= -v k="$2" '$1 == k { print $2 }' "$1"; }
b index build "$pid" >/dev/null

# 1. Floor off: the vector pass pads the result with every record in the index.
b search "$pid" "$q" --vector-min off --vector-margin off --limit 20 --metadata-file "$fixture/m-off" >"$fixture/o-off"
[ "$(count "$fixture/o-off")" -ge 8 ] || fail "floor off should return the whole index, got $(count "$fixture/o-off")"

# 2. Default floor: only the two port records (plus whatever lexical itself finds).
b search "$pid" "$q" --limit 20 --metadata-file "$fixture/m-def" >"$fixture/o-def"
n="$(count "$fixture/o-def")"
[ "$n" -le 4 ] || fail "default floor still pads the result: $n records: $(cut -f1 "$fixture/o-def" | tail -n +2 | tr '\n' ' ')"
for r in staging-port port-new; do grep -q "okf/claims/$r.md" "$fixture/o-def" || fail "relevant record $r dropped"; done
[ "$(meta "$fixture/m-def" vector_floor_dropped)" -ge 4 ] || fail 'metadata does not report the dropped records'
b search "$pid" "$q" --strategy lexical --limit 20 --metadata-file "$fixture/m-lex" >"$fixture/o-lex"
for p in $(tail -n +2 "$fixture/o-lex" | cut -f1); do grep -q "^$p" "$fixture/o-def" || fail "lexical hit $p dropped by the floor"; done

# 3. The strictest floor still keeps every lexical hit and drops all vector-only ones.
b search "$pid" "$q" --vector-min 1 --limit 20 >"$fixture/o-max"
[ "$(count "$fixture/o-max")" = "$(count "$fixture/o-lex")" ] || fail 'strictest floor must equal the lexical result set'

# 4. Packs: the default pack no longer carries the neighbours.
p="$(b pack build "$pid" --task "$q" --agent floor | sed -n 's/.*file=\([^ ]*\).*/\1/p')"
[ -f "$p" ] || fail 'pack not built'
[ "$(grep -c '^### ' "$p")" -le 4 ] || fail "default pack padded: $(grep '^### ' "$p" | tr '\n' '|')"
grep -q 'Staging port' "$p" || fail 'pack lost the relevant record'
for t in 'Groceries' 'Music' 'Shed'; do ! grep -q "^### $t" "$p" || fail "pack carries unrelated record $t"; done

# 5. Model off: plain lexical.
MEMTHENA_EMBED=0 b search "$pid" "$q" --limit 20 --metadata-file "$fixture/m-0" >"$fixture/o-0"
[ "$(meta "$fixture/m-0" retrieval_mode)" = lexical ] || fail 'MEMTHENA_EMBED=0 is not lexical'

# 6. Validation.
if b search "$pid" "$q" --vector-min 2 >/dev/null 2>"$fixture/err"; then fail '--vector-min 2 accepted'; fi
grep -q 'vector-min' "$fixture/err" || fail "bad --vector-min reason: $(cat "$fixture/err")"
if MEMTHENA_VECTOR_MARGIN=abc b search "$pid" "$q" >/dev/null 2>"$fixture/err"; then fail 'MEMTHENA_VECTOR_MARGIN=abc accepted'; fi
grep -q 'MEMTHENA_VECTOR_MARGIN' "$fixture/err" || fail "bad margin reason: $(cat "$fixture/err")"
MEMTHENA_VECTOR_MIN=off MEMTHENA_VECTOR_MARGIN=off b search "$pid" "$q" --limit 20 >"$fixture/o-env"
[ "$(count "$fixture/o-env")" -ge 8 ] || fail 'env off did not disable the floor'
printf '%s\n' 'vector-floor-self-check=ok'
