#!/usr/bin/env bash
# Section 14 (deferred=0) of the source-aware revocation checks, split out so each
# part fits the quick-gate cap.
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/source-aware-revocation-common.sh"



# 9. HIGH-4 / MEDIUM-1: real pack build output, stale citations, independent sources, last source.
ax_setup
ax_claim merged-tls 'brain_topic_id: none'
ax_claim other-claim 'brain_topic_id: other'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" pack build proj_ax --agent tester --task "TLS minimum version" >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" pack build proj_ax --agent ev --task "merged-tls" --require-evidence >/dev/null
MEMTHENA_EMBED=0 $cli --root "$ax_vault" memory projection build proj_ax okf/claims/merged-tls.md >/dev/null
real_pack="$(ls "$ax_pdir"/context-packs/tester-*.md)"
ev_pack="$(ls "$ax_pdir"/context-packs/ev-*.md)"
real_proj="$(ls "$ax_pdir"/projections/projection_*.md)"
contains "$(cat "$real_pack")" 'Expansion: <code>okf/claims/merged-tls.md</code>'
contains "$(cat "$real_pack")" 'brain_evidence_refs: "none"'
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md, sources/c.md\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$ax_pdir/context-packs/pack-ac.md"
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/merged-tls.md</code>\n' >"$ax_pdir/context-packs/pack-a-only.md"
out="$(ax_retract merged-tls sources/a.md)"
contains "$out" 'retraction_apply=ok mode=receipt'
[ ! -f "$ax_pdir/context-packs/pack-a-only.md" ] || fail "HIGH-4: revoked-only pack survived partial strip"
[ -f "$ax_pdir/context-packs/pack-ac.md" ] || fail "MEDIUM-1: pack backed by revoked and independent sources/c.md was deleted"
[ -f "$real_pack" ] || fail "HIGH-4: real pack still backed by sources/b.md was deleted on partial strip"
[ -f "$ev_pack" ] || fail "HIGH-4: real evidence pack still backed by sources/b.md was deleted on partial strip"
for f in "$real_pack" "$ev_pack"; do
  sect="$(awk '/^### /{s=""} {s=s $0 "\n"} /^Expansion: <code>okf\/claims\/merged-tls.md/{printf "%s", s}' "$f")"
  [ -n "$sect" ] || fail "could not find merged-tls section in ${f##*/}"
  not_contains "$sect" '[^src-a]'
  contains "$sect" '[^src-b]'
done
not_contains "$(cat "$real_proj")" '[^src-a]'
contains "$(cat "$real_proj")" '[^src-b]'
# the other record's section keeps its own citations
contains "$(cat "$real_pack")" '[^src-a]: Source A'
out="$(ax_retract merged-tls sources/b.md)"
contains "$out" 'retraction_apply=ok'
[ ! -f "$real_pack" ] || fail "HIGH-4: real pack of record survived last-source retraction"
[ ! -f "$ev_pack" ] || fail "HIGH-4: real evidence pack survived last-source retraction"
[ ! -f "$real_proj" ] || fail "HIGH-4: real projection survived last-source retraction"

# 10. MEDIUM-3: brain_source_ref is never replaced by human-verification.
ax_setup
ax_claim c6 'verified: [{by: "human:ads", at: "2026-12-21T00:00:00Z"}]'
ax_claim c7 'verified: [{by: "human:ads", at: "2026-12-21T00:00:00Z"}]'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
ax_retract c6 sources/a.md >/dev/null
contains "$(cat "$ax_pdir/okf/claims/c6.md")" 'brain_source_ref: sources/b.md'
python3 "$lin_py" retract-source-strip --project-dir "$ax_pdir" --ref okf/claims/c7.md --source sources/a.md --remaining human-verification >/dev/null
! grep -Fq 'brain_source_ref: human-verification' "$ax_pdir/okf/claims/c7.md" || fail "MEDIUM-3: brain_source_ref set to human-verification"
! grep -Fq 'brain_source_ref: sources/a.md' "$ax_pdir/okf/claims/c7.md" || fail "MEDIUM-3: revoked brain_source_ref kept"

# 11. LOW-1: receipt refuses a symlink at the receipt path; no predictable pid temp file.
ax_setup
ax_claim low1 'brain_topic_id: l'
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
mkdir -p "$ax_pdir/okf/retractions/receipts"
lh="$(printf '%s' sources/a.md | sha256sum | cut -c1-12)"
printf 'victim\n' >"$fixture/low1-victim.txt"
ln -s "$fixture/low1-dangling.txt" "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
out="$(ax_retract low1 sources/a.md)"
contains "$out" 'receipt tombstone path is a symlink'
[ ! -e "$fixture/low1-dangling.txt" ] || fail "LOW-1: wrote through dangling receipt symlink"
rm "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
ln -s "$fixture/low1-victim.txt" "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
ax_retract low1 sources/a.md >/dev/null
[ "$(cat "$fixture/low1-victim.txt")" = victim ] || fail "LOW-1: receipt symlink target modified"
rm "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md"
out="$(ax_retract low1 sources/a.md)"
contains "$out" 'retraction_apply=ok mode=receipt'
[ -f "$ax_pdir/okf/retractions/receipts/low1--src-$lh.md" ] || fail "LOW-1: receipt not written"
[ -z "$(find "$ax_pdir/okf/retractions/receipts" -name '.receipt.*' -o -name '*.tmp.*')" ] || fail "LOW-1: receipt temp file left behind"
! grep -Fq 'receipt_file}.tmp.$$' "$cli" || fail "LOW-1: predictable pid temp file still used for receipts"



# 12. HIGH (review 20261222-0024 finding 1/2): frontmatter preceded by a '#' comment,
# a UTF-8 BOM, a '...' line or leading blank lines on another principal's derived
# pack/projection must not be deleted or leaked by the other principal, on the
# strip path, the partial-strip CLI path and the last-source (full retraction) purge.
px_prefix() { # variant -> writes prefix bytes
  case "$1" in
    comment) printf '# note\n' ;;
    bom) printf '\xef\xbb\xbf' ;;
    dots) printf '...\n' ;;
    blank) printf '\n\n' ;;
  esac
}
px_bob_derived() { # record-id
  local v
  for v in comment bom dots blank; do
    { px_prefix "$v"; printf -- '---\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\n---\nExpansion: <code>okf/claims/%s.md</code>\n' "$1"; } >"$ax_pdir/context-packs/bob-$v-pack.md"
    { px_prefix "$v"; printf -- '---\ntype: EvidenceProjection\nbrain_principal: bob\nbrain_source_ref: "okf/claims/%s.md"\n---\nbacked by sources/a.md\n' "$1"; } >"$ax_pdir/projections/bob-$v-proj.md"
  done
}
px_bob_intact() { # label
  local v
  for v in comment bom dots blank; do
    [ -f "$ax_pdir/context-packs/bob-$v-pack.md" ] || fail "$1: alice deleted bob's $v-prefixed pack"
    [ -f "$ax_pdir/projections/bob-$v-proj.md" ] || fail "$1: alice deleted bob's $v-prefixed projection"
  done
}
px_tok() { # id source [extra args]
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$1" --source "$2" --preview --reason x "${@:3}" 2>&1 | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1
}
# 12a. strip path (helper) and partial-strip CLI path.
ax_setup
ax_claim px-two 'brain_topic_id: none'
px_bob_derived px-two
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-two.md</code>\n' >"$ax_pdir/context-packs/shared-a-pack.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
python3 "$lin_py" retract-source-strip --project-dir "$ax_pdir" --principal alice --ref okf/claims/px-two.md --source sources/a.md --remaining sources/b.md >/dev/null
px_bob_intact "strip path"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "strip path: shared revoked-only pack was not purged"
ax_setup
ax_claim px-two 'brain_topic_id: none'
px_bob_derived px-two
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-two.md</code>\n' >"$ax_pdir/context-packs/shared-a-pack.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
out="$(ax_retract px-two sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
px_bob_intact "partial-strip CLI path"
[ ! -f "$ax_pdir/context-packs/shared-a-pack.md" ] || fail "partial-strip CLI path: shared revoked-only pack was not purged"
# 12b. last-source retraction (full retraction, shell derived purge) by alice.
px_t="$(px_tok px-two sources/b.md --principal alice)"
[ -n "$px_t" ] || fail "missing last-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-two --source sources/b.md --confirm "$px_t" --reason x --principal alice 2>&1)" || fail "last-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
px_bob_intact "last-source purge path"
not_contains "$out" 'bob-'
# 12c. last-source retraction of a single-source claim, no partial strip before.
ax_setup
ax_claim px-solo 'brain_topic_id: none'
sed_tmp="$(mktemp "$ax_pdir/okf/claims/px-solo.md".sed.XXXXXX)"
sed_out="$(mktemp "$ax_pdir/okf/claims/px-solo.md".out.XXXXXX)"
cp -p "$ax_pdir/okf/claims/px-solo.md" "$sed_tmp" && cp -p "$ax_pdir/okf/claims/px-solo.md" "$sed_out" && sed '/resource: sources\/b.md/d; /^    title: Source B$/d; s/^brain_corroborating_sources: "sources\/b.md"$//' "$sed_tmp" > "$sed_out" && mv "$sed_out" "$ax_pdir/okf/claims/px-solo.md"
rm -f "$sed_tmp" "$sed_out"
px_bob_derived px-solo
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
px_t="$(px_tok px-solo sources/a.md --principal alice)"
[ -n "$px_t" ] || fail "missing single-source preview token"
out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-solo --source sources/a.md --confirm "$px_t" --reason x --principal alice 2>&1)" || fail "single-source confirm by alice failed: $out"
contains "$out" 'retraction_apply=ok'
px_bob_intact "single-source last-source purge path"
# 12d. retract-source-plan returns 66 for a hidden record with prefixed frontmatter.
for v in comment bom dots blank; do
  ax_claim "px-bob-$v" 'brain_principal: bob'
  { px_prefix "$v"; cat "$ax_pdir/okf/claims/px-bob-$v.md"; } >"$ax_pdir/okf/claims/px-bob-$v.tmp"
  mv "$ax_pdir/okf/claims/px-bob-$v.tmp" "$ax_pdir/okf/claims/px-bob-$v.md"
  rc=0
  plan="$(python3 "$lin_py" retract-source-plan --project-dir "$ax_pdir" --principal alice --ref "okf/claims/px-bob-$v.md" --source sources/a.md 2>&1)" || rc=$?
  [ "$rc" -eq 66 ] || fail "retract-source-plan --principal alice on bob's $v-prefixed record returned $rc (want 66): $plan"
  not_contains "$plan" 'sources/'
done
# 12e. truly unfenced hand-written derived files keep working: bob-scoped stays for alice, shared is purged.
ax_setup
ax_claim px-unf 'brain_topic_id: none'
printf '# hand-written\ntype: ContextPack\nbrain_principal: bob\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-unf.md</code>\n' >"$ax_pdir/context-packs/unfenced-bob.md"
printf 'type: ContextPack\nbrain_evidence_refs: sources/a.md\nExpansion: <code>okf/claims/px-unf.md</code>\n' >"$ax_pdir/context-packs/unfenced-shared.md"
MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
out="$(ax_retract px-unf sources/a.md --principal alice)"
contains "$out" 'retraction_apply=ok mode=receipt'
[ -f "$ax_pdir/context-packs/unfenced-bob.md" ] || fail "unfenced bob pack deleted by alice"
[ ! -f "$ax_pdir/context-packs/unfenced-shared.md" ] || fail "unfenced shared revoked-only pack was not purged"

# 13. MEDIUM (review 20261222-0024 finding 3): a failed derived purge on last-source
# retraction leaves no tombstone, releases the lock, and the same confirm can be retried.
if [ "$(id -u)" -ne 0 ]; then
  ax_setup
  ax_claim px-last 'brain_topic_id: none'
  printf 'type: ContextPack\nbrain_evidence_refs: sources/b.md\nExpansion: <code>okf/claims/px-last.md</code>\n' >"$ax_pdir/context-packs/last-b-pack.md"
  printf 'type: EvidenceProjection\nbrain_source_ref: "okf/claims/px-last.md"\nbacked by sources/b.md\n' >"$ax_pdir/projections/last-b-proj.md"
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" index build proj_ax >/dev/null
  out="$(ax_retract px-last sources/a.md)"
  contains "$out" 'retraction_apply=ok mode=receipt'
  px_sha="$(sha "$ax_pdir/okf/claims/px-last.md")"
  px_t="$(px_tok px-last sources/b.md)"
  [ -n "$px_t" ] || fail "missing last-source preview token"
  chmod 555 "$ax_pdir/context-packs" "$ax_pdir/projections"
  rc=0
  out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-last --source sources/b.md --confirm "$px_t" --reason x 2>&1)" || rc=$?
  chmod 755 "$ax_pdir/context-packs" "$ax_pdir/projections"
  [ "$rc" -eq 75 ] || fail "failed last-source derived purge did not exit 75 (rc=$rc): $out"
  contains "$out" 'derived source purge failed'
  not_contains "$out" 'tombstone written:'
  not_contains "$out" 'retraction_apply=ok'
  [ ! -e "$ax_pdir/okf/retractions/px-last.md" ] || fail "failed last-source derived purge left a tombstone"
  [ "$(sha "$ax_pdir/okf/claims/px-last.md")" = "$px_sha" ] || fail "failed last-source derived purge changed the canonical record"
  [ -z "$(find "$ax_vault/.locks" -name '*.lock')" ] || fail "lock not released after failed last-source derived purge"
  rc=0
  out="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-last --source sources/b.md --confirm "$px_t" --reason x 2>&1)" || rc=$?
  [ "$rc" -eq 0 ] || fail "retry of the same last-source confirm failed (rc=$rc): $out"
  contains "$out" 'retraction_apply=ok'
  [ -f "$ax_pdir/okf/retractions/px-last.md" ] || fail "retried last-source confirm wrote no tombstone"
  [ ! -f "$ax_pdir/context-packs/last-b-pack.md" ] || fail "derived pack survived retried last-source confirm"
  [ ! -f "$ax_pdir/projections/last-b-proj.md" ] || fail "derived projection survived retried last-source confirm"
  [ "$(sha "$ax_pdir/okf/claims/px-last.md")" = "$px_sha" ] || fail "last-source retraction changed the canonical record"
  rc=0
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax px-last --source sources/b.md --confirm "$px_t" --reason x >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 65 ] || fail "completed last-source confirm was not refused as used (rc=$rc)"
else
  printf 'source-aware-revocation self-check: skipping unwritable-directory test as root\n'
fi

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
pe_defer=0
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
    python3 -c 'import os, sys, time
now = time.time()
for p in sys.argv[1:]: os.utime(p, (now - 3600, now - 3600))' "$pe_pdir"/sources/*.md
    python3 -c 'import os, sys, time
now = time.time()
for p in sys.argv[1:]: os.utime(p, (now - 1800, now - 1800))' "$pe_meta"
    pe_matrix "deferred=0 stale v1 sources-meta cache"
    [ "$(head -1 "$pe_meta")" = "# llm-brain evidence-sources-meta v2" ] || fail "stale v1 sources-meta cache was not rebuilt"
  fi

printf 'source-aware-revocation-packs-b self-check passed\n'
