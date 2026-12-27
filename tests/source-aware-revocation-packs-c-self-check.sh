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
pe_prefix() { # variant
  case "$1" in
    comment) printf '# note\n' ;;
    bom) printf '\xef\xbb\xbf' ;;
    dots) printf '...\n' ;;
    blank) printf '\n\n' ;;
  esac
}
# pe_capture DEFER: capture one HermesTurn per prefix (plus plain bob/alice).
pe_capture() {
  local defer="$1" spec name pre who word
  for spec in plain:none:bob:PLAINWORD prefixed-comment:comment:bob:COMMENTWORD prefixed-bom:bom:bob:BOMWORD prefixed-dots:dots:bob:DOTSWORD prefixed-blank:blank:bob:BLANKWORD alice-plain:none:alice:ALICEWORD; do
    IFS=: read -r name pre who word <<<"$spec"
    { pe_prefix "$pre"; printf -- '---\ntype: HermesTurn\ntitle: "Note %s"\nbrain_request_id: req_%s\nbrain_principal: %s\nbrain_observed_at: "2026-12-01T00:00:00Z"\n---\n## User content\n\nPrivate zanzibar ledger %s says the vault code is QUOKKA-%s.\n\n## Assistant content\n\nNoted.\n' "$name" "${name//-/_}" "$who" "$word" "$name"; } >"$pe_rec/$name.md"
    MEMTHENA_CACHE_DIR="$fixture/pe-cache" MEMTHENA_WORK_AUTORUN=0 MEMTHENA_DEFER_EVIDENCE_INDEX="$defer" MEMTHENA_EMBEDDER="$fixture/pe-embedder.sh" MEMTHENA_EMBEDDER_VERSION=fixture \
      $cli --root "$pe_vault" bridge capture --source-root "$pe_ws" --project-id proj_pe --record "$pe_rec/$name.md" >/dev/null 2>&1 || fail "bridge capture of $name failed"
  done
}
pe_reset() { # fresh project with the same id
  rm -rf "$pe_vault" "$fixture/pe-cache"
  mkdir -p "$pe_vault"
  MEMTHENA_EMBED=0 $cli --root "$pe_vault" project ensure "$pe_ws" --id proj_pe >/dev/null
}
# pe_expect WORD PRINCIPAL MODE: recall WORD as PRINCIPAL and check visibility.
pe_expect() { # word caller mode strategy expect(visible|hidden) label
  local word="$1" who="$2" mode="$3" strat="$4" expect="$5" label="$6" out rc=0
  local -a extra=()
  case "$mode" in require) extra=(--require-evidence) ;; evidence) extra=(--intent evidence) ;; esac
  out="$(MEMTHENA_CACHE_DIR="$fixture/pe-cache" MEMTHENA_EMBEDDER="$fixture/pe-embedder.sh" MEMTHENA_QUERY_EMBEDDER="$fixture/pe-embedder.sh" MEMTHENA_EMBEDDER_VERSION=fixture \
    $cli --root "$pe_vault" bridge recall --source-root "$pe_ws" --project-id proj_pe --query-file "$fixture/pe-$word.txt" --principal "$who" --strategy "$strat" ${extra[@]+"${extra[@]}"} 2>"$fixture/pe-recall.err")" || rc=$?
  [ "$rc" -eq 0 ] || fail "$label: bridge recall ($word, $who, $mode, $strat) exited $rc"
  printf '%s' "$word" >"$fixture/pe-word"
  printf '%s' "$out" >"$fixture/pe-out.json"
  python3 - "$fixture/pe-out.json" "$word" "$expect" "$label $who/$mode/$strat" <<'PY' || exit 1
import json, sys
path, word, expect, label = sys.argv[1:]
d = json.load(open(path))
hits = [r for r in d.get("results", []) if word in (r.get("excerpt") or "")]
in_results = any(word in json.dumps(r) for r in d.get("results", []))
in_ctx = word in (d.get("context_markdown") or "")
if expect == "hidden":
    if in_results or in_ctx:
        sys.exit(f"source-aware-revocation self-check: {label}: {word} leaked to another principal")
elif expect == "visible-if-present":
    for r in d.get("results", []):
        if r.get("principal") not in ("bob", None) and str(r.get("path", "")).startswith("sources/"):
            sys.exit(f"source-aware-revocation self-check: {label}: bob got a row owned by {r.get('principal')!r}")
else:
    if not hits or not in_ctx:
        sys.exit(f"source-aware-revocation self-check: {label}: owner did not get {word}")
    for r in hits:
        if "brain_principal" in (r.get("excerpt") or ""):
            sys.exit(f"source-aware-revocation self-check: {label}: excerpt of {word} includes frontmatter")
        owner = "alice" if word == "ALICEWORD" else "bob"
        if r.get("principal") != owner:
            sys.exit(f"source-aware-revocation self-check: {label}: {word} reported principal {r.get('principal')!r}, want {owner!r}")
PY
}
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
