# Shared helpers for tests/*-self-check.sh. Source it; do not copy these
# functions into a test (tests/test-helpers-self-check.sh fails on a copy).
# Callers set the variables each helper reads: fixture, cli, vault, pid, pdir, cdir.

# Remove the fixture unless MEMTHENA_KEEP_TEST_FIXTURE=1. Use as: trap remove_test_fixture EXIT
remove_test_fixture() { [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"; }

# Run the CLI against $vault.
b() { "$cli" --root "$vault" "$@"; }

# rec ID TITLE: write an approved claim $cdir/ID.md with the body read from stdin.
rec() { printf '%s\n' '---' 'type: Claim' "title: \"$2\"" 'status: stable' "brain_project_id: $pid" "brain_claim_id: $1" 'brain_review_state: approved' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' "# $2" '' >"$cdir/$1.md"; cat >>"$cdir/$1.md"; }

# episode NAME TEXT: store TEXT as a source and ingest it; print the episode id.
episode() {
  printf '%s\n' "$2" >"$fixture/$1.md"
  local path; path="$(b ingest-source "$pid" "$fixture/$1.md" | sed -n 's/.* episode=\([^ ]*\).*/\1/p' | tail -n 1)"
  sed -n 's/^brain_episode_id: "\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$path" | head -n 1
}

# cand NAME EPISODE TEXT [persist|reverify] [FRONTMATTER...]: write an extractor
# candidate to $fixture/c/NAME.md and print its path. The action defaults to
# persist; extra frontmatter lines follow it. A caller-supplied
# brain_sensitivity line replaces the default "internal".
cand() {
  local name="$1" ep="$2" text="$3" action=persist; shift 3
  case "${1:-}" in persist|reverify) action="$1"; shift ;; esac
  { printf '%s\n' '---' 'type: ReviewItem' "title: \"${text:0:60}\"" 'brain_review_kind: claim' 'brain_confidence: 0.97' 'brain_risk: low' \
      'brain_loading_temperature: warm' 'brain_source_authority: provider' 'brain_authority_origin: provider' \
      'brain_provider_id: memthena-extractor' 'brain_provider_version: "1"' "brain_provenance: \"episode://$ep\"" "brain_evidence_quote: \"$text\"" \
      'brain_writer_model: "memthena-extractor-int8"' 'brain_extract_kind: fact' 'brain_extract_score: 0.970' \
      "brain_commitment_action: $action" 'brain_commitment_reason: "fixture"'
    case " $* " in *" brain_sensitivity:"*) ;; *) printf '%s\n' 'brain_sensitivity: internal' ;; esac
    [ "$#" -eq 0 ] || printf '%s\n' "$@"
    printf '%s\n' '---' "# ${text:0:60}" '' "$text"; } >"$fixture/c/$name.md"
  printf '%s\n' "$fixture/c/$name.md"
}

# submit FILE: reflect submit FILE; keep its output in $out. TRACE=1 echoes it.
submit() { out="$(b reflect submit "$pid" "$1" 2>&1)" || fail "submit failed: $out"; [ -z "${TRACE:-}" ] || printf 'trace %s: %s\n' "$(basename "$1")" "$out" >&2; }

# rec_for TEXT: print the first claim under $pdir/okf/claims containing TEXT.
rec_for() {
  local found
  # No match (or no claims dir yet) is an empty answer, not a failure.
  found="$(grep -rlF -- "$1" "$pdir/okf/claims")" || found=""
  [ -z "$found" ] || printf "%s\n" "$found" | head -n 1
}

# contains HAYSTACK NEEDLE: fail unless HAYSTACK contains NEEDLE.
contains() { grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"; }
# not_contains HAYSTACK NEEDLE: fail if HAYSTACK contains NEEDLE.
not_contains() { ! grep -Fq -- "$2" <<<"$1" || fail "unexpected: $2"; }

# Source-aware revocation packs b and c (section 14).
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
