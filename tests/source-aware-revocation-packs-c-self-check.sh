#!/usr/bin/env bash
# Section 14 (deferred=1) of the source-aware revocation checks, split out so each
# part fits the quick-gate cap.
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/source-aware-revocation-common.sh"


# 14. Evidence/bridge readers: a source whose frontmatter is preceded by a '#'
# comment, a UTF-8 BOM, a '...' line or leading blank lines must still have its
# brain_principal read, so another principal's recall/bridge output never
# includes it or its excerpt, while its owner still gets it.
pe_vault="$(mktemp -d "$fixture/pe.XXXXXX")"
pe_ws="$(mktemp -d "$fixture/pew.XXXXXX")"
pe_rec="$fixture/pe-rec"; mkdir -p "$pe_rec"
git -C "$pe_ws" init -q
MEMTHENA_EMBED=0 $cli --root "$pe_vault" project ensure "$pe_ws" --id proj_pe >/dev/null
pe_pdir="$pe_vault/projects/proj_pe"
cat >"$fixture/pe-embedder.sh" <<'EMBEDDER'
#!/usr/bin/env bash
if [ "${1:-}" = "--batch-manifest" ]; then
  while IFS=$'\t' read -r view vector; do
    [ -n "$view" ] || continue
    printf 'model: fixture-evidence\ndimensions: 2\nvector: 0 1\n' >"$vector"
  done <"$2"
  exit 0
fi
printf 'model: fixture-evidence\ndimensions: 2\nvector: 0 1\n'
EMBEDDER
chmod 755 "$fixture/pe-embedder.sh"
for w in PLAINWORD COMMENTWORD BOMWORD DOTSWORD BLANKWORD ALICEWORD; do printf '%s\n' "$w" >"$fixture/pe-$w.txt"; done
pe_matrix() { # label
  local label="$1" w mode strat
  for w in PLAINWORD COMMENTWORD BOMWORD DOTSWORD BLANKWORD; do
    for mode in plain require evidence; do
      pe_expect "$w" alice "$mode" lexical hidden "$label"
      pe_expect "$w" bob "$mode" lexical visible "$label"
    done
  done
  for mode in plain require; do
    pe_expect ALICEWORD bob "$mode" lexical hidden "$label"
    pe_expect ALICEWORD alice "$mode" lexical visible "$label"
  done
  for strat in hybrid vector; do
    for w in COMMENTWORD BOMWORD DOTSWORD BLANKWORD; do
      pe_expect "$w" alice require "$strat" hidden "$label"
      # Vector ranking with the stub embedder need not return the exact
      # lexical match, so only check the owner never gets someone else's row.
      pe_expect "$w" bob require "$strat" visible-if-present "$label"
    done
  done
}
pe_defer=1
  pe_reset
  pe_capture "$pe_defer"
  pe_ix="$(MEMTHENA_CACHE_DIR="$fixture/pe-cache" $cli --root "$pe_vault" index path proj_pe)"
  pe_matrix "deferred=$pe_defer"
  if [ "$pe_defer" = 1 ]; then
    [ -f "$pe_ix/evidence-vectors.tsv" ] || fail "deferred evidence index was not built"
    for v in comment bom dots blank; do
      awk -F '\t' -v pat="prefixed-$v-md.md" 'NR > 1 && index($1, pat) { found=1; if ($8 != "bob") bad=1 } END { exit !(found && !bad) }' "$pe_ix/evidence-vectors.tsv" \
        || fail "deferred evidence index row for bob's $v source does not record principal bob"
    done
    # Stale rows written by the old batch reader (empty principal) must not
    # make bob's prefixed sources visible to alice.
    awk -F '\t' 'BEGIN { OFS="\t" } NR > 1 && index($1, "prefixed-") { $8 = "" } { print }' "$pe_ix/evidence-vectors.tsv" >"$pe_ix/evidence-vectors.stale"
    mv "$pe_ix/evidence-vectors.stale" "$pe_ix/evidence-vectors.tsv"
    pe_matrix "deferred=1 stale evidence index"
  else
    # Stale v1 sources-meta cache with empty principals for prefixed sources.
    pe_meta="$pe_ix/evidence-sources-meta.tsv"
    [ -f "$pe_meta" ] || fail "sources-meta cache was not written"
    awk -F '\t' 'BEGIN { OFS="\t" } NR == 1 { print "# llm-brain evidence-sources-meta v1"; next } index($1, "prefixed-") { $2 = ""; $3 = ""; $4 = "" } { print }' "$pe_meta" >"$pe_meta.stale"
    mv "$pe_meta.stale" "$pe_meta"
    # BSD touch rejects a relative -d stamp. -t CCYYMMDDhhmm.SS works on both.
    touch -t "$(python3 -c 'import time; print(time.strftime("%Y%m%d%H%M.%S", time.localtime(time.time()-3600)))')" "$pe_pdir"/sources/*.md
    touch -t "$(python3 -c 'import time; print(time.strftime("%Y%m%d%H%M.%S", time.localtime(time.time()-1800)))')" "$pe_meta"
    pe_matrix "deferred=0 stale v1 sources-meta cache"
    [ "$(head -1 "$pe_meta")" = "# llm-brain evidence-sources-meta v2" ] || fail "stale v1 sources-meta cache was not rebuilt"
  fi

printf 'source-aware-revocation-packs-c self-check passed\n'
