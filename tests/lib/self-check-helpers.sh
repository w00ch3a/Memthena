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
