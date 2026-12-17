#!/usr/bin/env bash
# Audience-scoped autonomous matching.  A candidate may only merge into, confirm,
# contradict or replace a record that has the same visibility: the same
# owner-only status, brain_principal, brain_audience and share scope.  Otherwise
# a write by one audience would merge into, retire or reveal (through the
# decision line's record path and score) a record that audience may not see
# (arXiv 2612.12108, memory write paths leaking other users' private values).
# Synthetic data in a temporary vault only.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-audience-match.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'audience-scoped-match-self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 PYTHONDONTWRITEBYTECODE=1
unset MEMTHENA_LOCAL_LLM_URL MEMTHENA_LOCAL_LLM_MODEL MEMTHENA_LOCAL_LLM_ALLOW_HOSTS MEMTHENA_OFFLINE MEMTHENA_CONTRADICT_COS MEMTHENA_SECRET_CUSTODY
unset MEMTHENA_DECISIONS MEMTHENA_TENTATIVE_DAYS MEMTHENA_TENTATIVE_WEIGHT MEMTHENA_MERGE_COS MEMTHENA_REVIEW_POLICY MEMTHENA_REQUIRE_QUOTE MEMTHENA_COMMITMENT_POLICY MEMTHENA_BELIEF_MIN_SUPPORT MEMTHENA_REFLECTOR MEMTHENA_OWNER_PRINCIPAL
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws" "$fixture/c"; pid=proj_aud
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
episode() { # name text -> episode id
  printf '%s\n' "$2" >"$fixture/$1.md"
  local path; path="$(b ingest-source "$pid" "$fixture/$1.md" | sed -n 's/.* episode=\([^ ]*\).*/\1/p' | tail -n 1)"
  sed -n 's/^brain_episode_id: "\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$path" | head -n 1
}
cand() { # name episode statement [extra frontmatter line]...
  local name="$1" ep="$2" text="$3"; shift 3
  { printf '%s\n' '---' 'type: ReviewItem' "title: \"${text:0:60}\"" 'brain_review_kind: claim' 'brain_confidence: 0.97' 'brain_risk: low' \
      'brain_loading_temperature: warm' 'brain_source_authority: provider' 'brain_authority_origin: provider' \
      'brain_provider_id: memthena-extractor' 'brain_provider_version: "1"' "brain_provenance: \"episode://$ep\"" "brain_evidence_quote: \"$text\"" \
      'brain_writer_model: "memthena-extractor-int8"' 'brain_extract_kind: fact' 'brain_extract_score: 0.970' \
      'brain_commitment_action: persist' 'brain_commitment_reason: "fixture"'
    case " $* " in *" brain_sensitivity:"*) ;; *) printf '%s\n' 'brain_sensitivity: internal' ;; esac
    [ "$#" -eq 0 ] || printf '%s\n' "$@"
    printf '%s\n' '---' "# ${text:0:60}" '' "$text"; } >"$fixture/c/$name.md"
  printf '%s\n' "$fixture/c/$name.md"
}
submit() { out="$(b reflect submit "$pid" "$1" 2>&1)" || fail "submit failed: $out"; [ -z "${TRACE:-}" ] || printf 'trace %s: %s\n' "$(basename "$1")" "$out" >&2; }
rec_for() { grep -rlF -- "$1" "$pdir/okf/claims" | head -n 1; }
superseded_by_other() { # record -> 0 when another record names it in brain_supersedes
  local base; base="$(basename "$1" .md)"
  grep -rlE "^brain_supersedes: .*${base}" "$pdir/okf" | grep -qv -- "$1"
}
leaks() { case "$out" in *"$1"*) return 0 ;; esac; return 1; }

# 1. Another audience repeating a scoped fact never merges into it, and learns nothing of it.
ea="$(episode ea 'Alice: The Atlas deploy window is every Tuesday at 10:00.')"
submit "$(cand a1 "$ea" 'The Atlas deploy window is every Tuesday at 10:00.' 'brain_audience: "alice"')"
printf '%s' "$out" | grep -q '^decision=confirmed ' || fail "scoped record not created: $out"
ra="$(rec_for 'Atlas deploy window is every Tuesday')"; [ -n "$ra" ] || fail 'alice record missing'
eb="$(episode eb 'Bob: The Atlas deploy window is every Tuesday at 10:00.')"
submit "$(cand b1 "$eb" 'The Atlas deploy window is every Tuesday at 10:00.' 'brain_audience: "bob"')"
leaks "$(basename "$ra" .md)" && fail "1: decision line names another audience's record: $out"
printf '%s' "$out" | grep -q '^decision=merged' && fail "1: bob's repeat merged into alice's record: $out"
grep -q "episode://$eb" "$ra" && fail '1: bob episode attached to alice record'

# 2. Another audience contradicting a scoped fact never replaces it.
ec="$(episode ec 'Bob: The Atlas deploy window is every Thursday at 10:00 now.')"
submit "$(cand b2 "$ec" 'The Atlas deploy window is every Thursday at 10:00 now.' 'brain_audience: "bob"')"
leaks "$(basename "$ra" .md)" && fail "2: decision line names another audience's record: $out"
superseded_by_other "$ra" && fail '2: alice record was superseded by bob'
grep -q '^status: stable' "$ra" || fail '2: alice record no longer stable'
grep 'contradiction-detected' "$pdir/audit.v2.tsv" | grep -q "$(basename "$ra" .md)" && fail '2: contradiction audited against another audience record'

# 3. An unscoped writer cannot merge into or replace an owner-only record, and it is not named back.
eo="$(episode eo 'Owner: The Orion vendor contract renews in March.')"
submit "$(cand o1 "$eo" 'The Orion vendor contract renews in March.' 'brain_owner_only: true' 'brain_sensitivity: restricted')"
ro="$(rec_for 'Orion vendor contract renews in March')"; [ -n "$ro" ] || fail 'owner-only record missing'
ep="$(episode ep 'Guest: The Orion vendor contract renews in March.')"
submit "$(cand p1 "$ep" 'The Orion vendor contract renews in March.')"
leaks "$(basename "$ro" .md)" && fail "3: decision line names an owner-only record: $out"
printf '%s' "$out" | grep -q '^decision=merged' && fail "3: public repeat merged into owner-only record: $out"
grep -q "episode://$ep" "$ro" && fail '3: public episode attached to owner-only record'
eq="$(episode eq 'Guest: The Orion vendor contract renews in June now.')"
submit "$(cand p2 "$eq" 'The Orion vendor contract renews in June now.')"
leaks "$(basename "$ro" .md)" && fail "3: contradiction names an owner-only record: $out"
grep -q '^status: stable' "$ro" || fail '3: owner-only record was retired by a public writer'
superseded_by_other "$ro" && fail '3: owner-only record superseded by a public writer'

# 4. An owner-only writer's repeat is not merged into a public record (its source stays out of the public record).
ee="$(episode ee 'Anyone: The Vega build cache lives on the shared runner.')"
submit "$(cand v1 "$ee" 'The Vega build cache lives on the shared runner.')"
rv="$(rec_for 'Vega build cache lives')"; [ -n "$rv" ] || fail 'public record missing'
ef="$(episode ef 'Owner: The Vega build cache lives on the shared runner.')"
submit "$(cand v2 "$ef" 'The Vega build cache lives on the shared runner.' 'brain_owner_only: true' 'brain_sensitivity: restricted')"
grep -q "episode://$ef" "$rv" && fail '4: owner-only episode attached to a public record'
printf '%s' "$out" | grep -q '^decision=merged' && fail "4: owner-only repeat merged into a public record: $out"

# 5. Same audience still merges and corrects, and an unrelated sibling survives the correction.
eg="$(episode eg 'Alice: Nimbus alerts page the platform on-call team.')"
submit "$(cand s1 "$eg" 'Nimbus alerts page the platform on-call team.' 'brain_audience: "alice"')"
eh="$(episode eh 'Alice: The Helios retention period is 30 days.')"
submit "$(cand s2 "$eh" 'The Helios retention period is 30 days.' 'brain_audience: "alice"')"
rs1="$(rec_for 'Nimbus alerts page')"; rs2="$(rec_for 'Helios retention period is 30 days')"
[ -n "$rs1" ] && [ -n "$rs2" ] || fail '5: sibling records missing'
ei="$(episode ei 'Alice said again: Nimbus alerts page the platform on-call team.')"
submit "$(cand s3 "$ei" 'Nimbus alerts page the platform on-call team.' 'brain_audience: "alice"')"
printf '%s' "$out" | grep -q '^decision=merged ' || fail "5: same-audience repeat did not merge: $out"
ej="$(episode ej 'Alice: The Helios retention period is now 90 days.')"
submit "$(cand s4 "$ej" 'The Helios retention period is now 90 days.' 'brain_audience: "alice"')"
printf '%s' "$out" | grep -q 'replaced' || fail "5: same-audience correction did not replace: $out"
superseded_by_other "$rs2" || fail '5: corrected record not superseded'
grep -q '^status: stable' "$rs1" && ! superseded_by_other "$rs1" || fail '5: unrelated sibling did not survive the correction'
{ grep -q '^status: stable' "$ra" && grep -q '^status: stable' "$ro" && grep -q '^status: stable' "$rv"; } || fail '5: an unrelated audience record changed'
printf 'audience-scoped-match-self-check: ok\n'
