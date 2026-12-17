#!/usr/bin/env bash
# 0.18: Memthena's own embedder is on by default and search is hybrid by default.
# MEMTHENA_EMBED=0 restores lexical-only behaviour. A missing or broken model
# never fails a search: it falls back to lexical. Synthetic data only.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-embed-default.XXXXXX")"
cleanup() { [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }
trap cleanup EXIT
fail() { printf 'embed-default self-check: %s\n' "$*" >&2; exit 1; }
[ -f "$repo_root/models/lbembed-v2-int4.bin" ] || { printf 'embed-default-self-check=skipped (no model)\n'; exit 0; }
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 MEMTHENA_OFFLINE=1 PYTHONDONTWRITEBYTECODE=1
unset MEMTHENA_EMBEDDER MEMTHENA_QUERY_EMBEDDER MEMTHENA_EMBEDDER_VERSION MEMTHENA_EMBED LBEMBED_MODEL LBEMBED_CHUNK_TOKENS LBEMBED_CHUNK_OVERLAP MEMTHENA_CHUNK_MEAN MEMTHENA_VECTOR_GATE MEMTHENA_FUSION_ALPHA MEMTHENA_REVIEW_POLICY
cli="$repo_root/bin/memthena"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_default
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$ws" --id "$pid" >/dev/null
cdir="$vault/projects/$pid/okf/claims"; mkdir -p "$cdir"
rec() { printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' "brain_project_id: $pid" "brain_claim_id: $1" 'brain_review_state: approved' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# $2" '' >"$cdir/$1.md"; cat >>"$cdir/$1.md"; }
printf 'The violinist tuned her cello at the philharmonic hall.\n' | rec music 'Music'
printf 'Garden hose and lawn mower stored in the shed.\n' | rec shed 'Shed'
printf 'Weekly grocery list with apples and bread.\n' | rec groceries 'Groceries'
q='violinist cello philharmonic'
mode() { awk -F= '$1 == "retrieval_mode" { print $2 }' "$1"; }
deg() { awk -F= '$1 == "degraded" { print $2 }' "$1"; }

# 0. An index without vectors (built with the model off): the default search is
# plain lexical and not degraded; an explicit hybrid request reports degraded.
MEMTHENA_EMBED=0 b index build "$pid" >/dev/null
b search "$pid" "$q" --metadata-file "$fixture/m0" >/dev/null
[ "$(mode "$fixture/m0")" = lexical ] && [ "$(deg "$fixture/m0")" = false ] || fail "default search on a vector-less index: $(grep -E 'retrieval_mode|degraded' "$fixture/m0" | tr '\n' ' ')"
b search "$pid" "$q" --strategy hybrid --metadata-file "$fixture/m0b" >/dev/null
[ "$(deg "$fixture/m0b")" = true ] || fail 'explicit hybrid on a vector-less index must report degraded'

# 1. Default: the model is on, indexes get vectors and search is hybrid.
b index build "$pid" >/dev/null
b search "$pid" "$q" --metadata-file "$fixture/m1" >"$fixture/o1"
case "$(mode "$fixture/m1")" in hybrid-*) ;; *) fail "default search is not hybrid: $(mode "$fixture/m1")" ;; esac
[ "$(deg "$fixture/m1")" = false ] || fail 'default hybrid search degraded'
[ "$(sed -n 2p "$fixture/o1" | cut -f1)" = okf/claims/music.md ] || fail "default search missed the record: $(cat "$fixture/o1")"
b search "$pid" "$q" --strategy lexical --metadata-file "$fixture/m2" >/dev/null
[ "$(mode "$fixture/m2")" = lexical ] || fail "explicit --strategy lexical ignored: $(mode "$fixture/m2")"
b pack build "$pid" --task "$q" --budget-tokens 800 >/dev/null || fail 'default pack build failed'

# 2. MEMTHENA_EMBED=0: no model, lexical-only, not degraded.
MEMTHENA_EMBED=0 b index build "$pid" >/dev/null || fail 'index build failed with MEMTHENA_EMBED=0'
MEMTHENA_EMBED=0 b search "$pid" "$q" --metadata-file "$fixture/m3" >"$fixture/o3"
[ "$(mode "$fixture/m3")" = lexical ] && [ "$(deg "$fixture/m3")" = false ] || fail "MEMTHENA_EMBED=0 is not plain lexical: $(grep -E 'retrieval_mode|degraded' "$fixture/m3" | tr '\n' ' ')"
[ "$(sed -n 2p "$fixture/o3" | cut -f1)" = okf/claims/music.md ] || fail 'lexical-only search missed the record'

# 3. Missing and broken model: search still works and falls back to lexical.
for kind in missing broken; do
  copy="$fixture/copy-$kind"; mkdir -p "$copy"
  cp -R "$repo_root/bin" "$repo_root/models" "$repo_root/VERSION" "$copy/"
  [ ! -d "$repo_root/lib" ] || cp -R "$repo_root/lib" "$copy/"
  if [ "$kind" = missing ]; then rm -f "$copy/models/lbembed-v2-int4.bin"; else printf 'not a model\n' >"$copy/models/lbembed-v2-int4.bin"; fi
  "$copy/bin/memthena" --root "$vault" search "$pid" "$q" --metadata-file "$fixture/m-$kind" >"$fixture/o-$kind" 2>"$fixture/e-$kind" || fail "search failed with a $kind model: $(cat "$fixture/e-$kind")"
  [ "$(sed -n 2p "$fixture/o-$kind" | cut -f1)" = okf/claims/music.md ] || fail "$kind model: lexical fallback missed the record"
  case "$(mode "$fixture/m-$kind")" in lexical|*fallback*) ;; *) fail "$kind model: unexpected mode $(mode "$fixture/m-$kind")" ;; esac
done
printf '%s\n' 'embed-default-self-check=ok'
