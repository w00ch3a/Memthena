#!/usr/bin/env bash
# 0.17 #4: quote-grounded candidates.  A candidate from the Memthena extractor
# or the openai-compatible reflector (or any provider with
# MEMTHENA_REQUIRE_QUOTE=1) must carry a
# verbatim brain_evidence_quote from its episode or cited source.  A made-up
# quote is rejected (audit quote-not-found); a real one is kept.  With the
# variable unset, other providers behave exactly as in 0.16.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-quote.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'quote-grounding self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0
unset MEMTHENA_REQUIRE_QUOTE MEMTHENA_REVIEW_POLICY MEMTHENA_QUOTE_MIN_CHARS
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_quote
b project ensure "$ws" --id "$pid" >/dev/null
printf '%s\n' '# Notes' '' 'The staging database is restored from the nightly snapshot at 02:00 UTC.' >"$fixture/src.md"
ep="$(b ingest-source "$pid" "$fixture/src.md" | sed -n 's/.*episode=\([^ ]*\).*/\1/p' | tail -1)"
eid="$(basename "$ep" .md)"; pdir="$vault/projects/$pid"
cand() { # file id provider quote
  { printf '%s\n' '---' 'type: ReviewItem' "title: \"Staging restore $2\"" "brain_candidate_id: $2" 'brain_review_kind: claim' 'brain_confidence: 0.6' 'brain_risk: medium' 'brain_sensitivity: internal' 'brain_source_authority: provider' "brain_provider_id: $3" 'brain_provider_version: "1"' "brain_provenance: \"episode://$eid\""
    [ -z "$4" ] || printf 'brain_evidence_quote: "%s"\n' "$4"
    printf '%s\n' '---' "# Staging restore $2" '' 'Staging is restored nightly from a snapshot.'; } >"$1"
}
# Local-reflector candidates: fabricated quote rejected and audited.
cand "$fixture/c1.md" q_fake memthena-extractor 'staging is wiped every Sunday by the ops team'
out="$(b reflect submit "$pid" "$fixture/c1.md")"
printf '%s' "$out" | grep -q 'reason=quote-not-found' || fail "fabricated quote not rejected: $out"
[ ! -f "$pdir/review/q_fake.md" ] || fail 'fabricated candidate reached review'
grep -q 'quote-not-found' "$pdir/audit.v2.tsv" || fail 'rejection not audited'
# Missing quote is rejected too.
cand "$fixture/c2.md" q_none memthena-openai-compatible ''
b reflect submit "$pid" "$fixture/c2.md" | grep -q 'quote=missing' || fail 'missing quote not rejected'
# A real quote (whitespace differs, NFC-equal) is accepted and kept.
cand "$fixture/c3.md" q_real memthena-extractor 'restored from the  nightly snapshot at 02:00 UTC'
b reflect submit "$pid" "$fixture/c3.md" >/dev/null
[ -f "$pdir/review/q_real.md" ] || fail 'grounded candidate was rejected'
grep -q '^brain_evidence_quote: "restored from the  nightly snapshot' "$pdir/review/q_real.md" || fail 'quote not stored'
# Other providers: unchanged unless MEMTHENA_REQUIRE_QUOTE=1.
cand "$fixture/c4.md" g_plain fixture ''
b reflect submit "$pid" "$fixture/c4.md" >/dev/null; [ -f "$pdir/review/g_plain.md" ] || fail 'generic provider changed without the opt-in'
cand "$fixture/c5.md" g_req fixture 'a sentence that is not in the episode'
MEMTHENA_REQUIRE_QUOTE=1 b reflect submit "$pid" "$fixture/c5.md" | grep -q 'reason=quote-not-found' || fail 'MEMTHENA_REQUIRE_QUOTE=1 not applied'
cand "$fixture/c6.md" g_ok fixture 'nightly snapshot at 02:00 UTC'
MEMTHENA_REQUIRE_QUOTE=1 b reflect submit "$pid" "$fixture/c6.md" >/dev/null; [ -f "$pdir/review/g_ok.md" ] || fail 'grounded generic candidate rejected'
# A too-short quote does not count.
cand "$fixture/c7.md" q_short memthena-local-reflector 'UTC'
b reflect submit "$pid" "$fixture/c7.md" | grep -q 'quote=too-short' || fail 'too-short quote accepted'
b lint >/dev/null 2>&1 || fail 'lint failed'
printf '%s\n' 'quote-grounding-self-check=ok'
