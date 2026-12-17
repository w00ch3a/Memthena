#!/usr/bin/env bash
# 0.17 autonomous decisions, contradictions half (split out of
# autonomous-decisions-self-check.sh so neither file is the quick gate's long
# pole): free-text contradictions found with the Memthena embedder and settled
# by the deterministic changed-value / negation check, and structural ones
# (a single holder changing hands, a person moving team, a changed set of days).
# Needs no model: candidates are written the way lib/memthena_extract.py writes
# them; the Memthena embedder is bundled (pure Python).
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-autonomous-contra.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'autonomous-contradictions-self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_UPDATE=0 PYTHONPYCACHEPREFIX="${PYTHONPYCACHEPREFIX:-$fixture/pycache}"
unset MEMTHENA_LOCAL_LLM_URL MEMTHENA_LOCAL_LLM_MODEL MEMTHENA_LOCAL_LLM_ALLOW_HOSTS MEMTHENA_OFFLINE MEMTHENA_CONTRADICT_COS MEMTHENA_SECRET_CUSTODY
unset MEMTHENA_DECISIONS MEMTHENA_TENTATIVE_DAYS MEMTHENA_TENTATIVE_WEIGHT MEMTHENA_MERGE_COS MEMTHENA_REVIEW_POLICY MEMTHENA_REQUIRE_QUOTE MEMTHENA_COMMITMENT_POLICY MEMTHENA_BELIEF_MIN_SUPPORT MEMTHENA_REFLECTOR
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws" "$fixture/c"; pid=proj_auto
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
episode() { # name text -> prints episode id
  printf '%s\n' "$2" >"$fixture/$1.md"
  local path; path="$(b ingest-source "$pid" "$fixture/$1.md" | sed -n 's/.* episode=\([^ ]*\).*/\1/p' | tail -n 1)"
  sed -n 's/^brain_episode_id: "\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$path" | head -n 1
}
cand() { # name episode-id statement action [extra frontmatter line]
  printf '%s\n' '---' 'type: ReviewItem' "title: \"${3:0:60}\"" 'brain_review_kind: claim' 'brain_confidence: 0.97' 'brain_risk: low' \
    'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: provider' 'brain_authority_origin: provider' \
    'brain_provider_id: memthena-extractor' 'brain_provider_version: "1"' "brain_provenance: \"episode://$2\"" "brain_evidence_quote: \"$3\"" \
    'brain_writer_model: "memthena-extractor-int8"' 'brain_extract_kind: fact' 'brain_extract_score: 0.970' \
    "brain_commitment_action: $4" 'brain_commitment_reason: "fixture"' ${5:+"$5"} '---' "# ${3:0:60}" '' "$3" >"$fixture/c/$1.md"
  printf '%s\n' "$fixture/c/$1.md"
}
submit() { out="$(b reflect submit "$pid" "$1" 2>&1)" || fail "submit failed: $out"; }
queue() { grep -lE '^brain_review_state: (proposed|needs-validation)$' "$pdir"/review/*.md 2>/dev/null | wc -l | tr -d ' '; }
rec_for() { grep -rlF -- "$1" "$pdir/okf/claims" 2>/dev/null | head -n 1; }

# 1. Free-text contradictions (no state key): found with the Memthena embedder,
#    confirmed by a deterministic changed-value / negation check.  The newer fact
#    replaces the older one; compatible facts both stay.
eo="$(episode eo 'User: The checkout API timeout is 30 seconds.')"
submit "$(cand co "$eo" 'The checkout API timeout is 30 seconds.' persist)"
ro="$(rec_for 'checkout API timeout is 30 seconds')"; [ -n "$ro" ] || fail 'old timeout record missing'
ek="$(episode ek 'User: The checkout API retries three times on a 502.')"
submit "$(cand ck "$ek" 'The checkout API retries three times on a 502.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed ' || fail "compatible fact not kept: $out"
en="$(episode en 'User: The checkout API timeout is 60 seconds.')"
submit "$(cand cn "$en" 'The checkout API timeout is 60 seconds.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed-replaced .*replaced=okf/claims/' || fail "contradiction not replaced: $out"
rn="$(rec_for 'checkout API timeout is 60 seconds')"; [ -n "$rn" ] || fail 'new timeout record missing'
grep -q "^brain_supersedes: \"${ro#"$pdir"/}\"" "$rn" || fail 'new fact does not name the old one'
grep -q 'contradiction-detected' "$pdir/audit.v2.tsv" && grep -q 'contradiction-replaced' "$pdir/audit.v2.tsv" || fail 'contradiction not audited'
hits="$(b search "$pid" 'checkout API timeout seconds' --limit 5 | cut -f1)"
printf '%s' "$hits" | grep -q "$(basename "$rn")" || fail 'new value not found'
! printf '%s' "$hits" | grep -q "$(basename "$ro")" || fail 'replaced value still current in search'
[ -f "$(rec_for 'retries three times on a 502')" ] || fail 'compatible fact was touched'
#    Compatible near-neighbours are never contradictions.
es="$(episode es 'User: The search service runs on Postgres 16.')"
ep16="$(episode ep16 'User: The payments service runs on Postgres 16.')"
submit "$(cand cp16 "$ep16" 'The payments service runs on Postgres 16.' persist)"
submit "$(cand cs16 "$es" 'The search service runs on Postgres 16.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed ' && ! printf '%s' "$out" | grep -q replaced || fail "compatible fact treated as a contradiction: $out"
#    A reversal to the replaced value is settled by the gate: the current value is kept.
er="$(episode er 'User: Old note. The checkout API timeout is 30 seconds.')"
submit "$(cand cr "$er" 'The checkout API timeout is 30 seconds.' persist)"
printf '%s' "$out" | grep -q "^decision=contradiction-kept-current " || fail "reversal not labelled contradiction-kept-current: $out"
grep -rqF 'timeout is 60 seconds' "$pdir/okf/claims" || fail 'reversal removed the current value'
#    Better-sourced old fact: a newer, less-supported contradiction is contested
#    (parked, not queued), the old value stays current, and it decays.
ew1="$(episode ew1 'User: The staging cluster has 12 worker nodes.')"
submit "$(cand cw1 "$ew1" 'The staging cluster has 12 worker nodes.' persist)"
ew2="$(episode ew2 'Assistant: Checked the console. The staging cluster has 12 worker nodes.')"
submit "$(cand cw2 "$ew2" 'The staging cluster has 12 worker nodes.' persist)"
printf '%s' "$out" | grep -q '^decision=merged ' || fail "second source not merged: $out"
ew3="$(episode ew3 'User: The staging cluster has 4 worker nodes.')"
submit "$(cand cw3 "$ew3" 'The staging cluster has 4 worker nodes.' persist)"
printf '%s' "$out" | grep -q '^decision=contested ' || fail "less-supported contradiction not contested: $out"
! grep -rqF 'cluster has 4 worker nodes' "$pdir/okf/claims" || fail 'less-supported contradiction was committed'
grep -rqF 'cluster has 12 worker nodes' "$pdir/okf/claims" || fail 'better-sourced value lost'
[ "$(queue)" = 0 ] || fail "contested candidate left in the review queue"
sweep="$(b work decisions sweep "$pid" --now 2099-01-01T00:00:00Z)"
printf '%s' "$sweep" | grep -qE 'expired=[1-9]' || fail "contested candidate did not decay: $sweep"
#    Deterministic check, directly (no model needed).
py="$(command -v python3)"
for pair in 'days|Production deploys happen on Mondays.|Production deploys happen on Fridays.' \
  'value|The checkout API timeout is 60 seconds.|The checkout API timeout is 30 seconds.' \
  'holder|Tom owns the docs portal now.|Jules owns the docs portal.' \
  'moved|Tom moved to the mobile team.|Tom works on the billing team.' \
  'compatible|Jules and Tom own the docs portal.|Jules owns the docs portal.' \
  'compatible|Nothing ships on Mondays.|Nothing ships on Thursdays.' \
  'negation|Deploys never happen on Fridays.|Deploys happen on Fridays.' \
  'stopped|We no longer use Redis for the session cache; it is Memcached now.|We use Redis for the session cache.' \
  'compatible|Priya owns the billing dashboard.|Priya owns the fraud rules engine.' \
  'compatible|The payments service runs on Postgres 16, not MySQL any more.|The payments service runs on Postgres 16.' \
  'compatible|Production deploys also need a second reviewer.|Production deploys need a reviewer on Fridays.' \
  'compatible|From now on the push service releases are cut every two weeks.|From now on the invoice worker releases are cut every two weeks.'; do
  IFS='|' read -r want new old <<<"$pair"
  got="$("$py" "$repo_root/lib/memthena_extract.py" contradicts "$new" "$old")"
  [ "$got" = "$want" ] || fail "contradicts '$new' vs '$old': got $got, want $want"
done

# 2. Structural contradictions (found without a cosine floor): a single-holder
#     role changing hands, a person moving team, a changed set of days.  Co-holders,
#     "too"/"also" and one person on two things stay compatible.
eh1="$(episode eh1 'User: Jules owns the docs portal.')"
submit "$(cand ch1 "$eh1" 'Jules owns the docs portal.' persist)"
rh1="$(rec_for 'Jules owns the docs portal')"; [ -n "$rh1" ] || fail 'holder record missing'
eh0="$(episode eh0 'User: Jules owns the release calendar.')"
submit "$(cand ch0 "$eh0" 'Jules owns the release calendar.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed ' && ! printf '%s' "$out" | grep -q replaced || fail "one person on two things treated as a contradiction: $out"
eh2="$(episode eh2 'User: Tom owns the docs portal now.')"
submit "$(cand ch2 "$eh2" 'Tom owns the docs portal now.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed-replaced .*replaced=okf/claims/' || fail "holder change not replaced: $out"
grep -q 'reason=holder' "$pdir/audit.v2.tsv" || fail 'holder contradiction not audited'
eh3="$(episode eh3 'User: Ana owns the release calendar too.')"
submit "$(cand ch3 "$eh3" 'Ana owns the release calendar too.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed ' && ! printf '%s' "$out" | grep -q replaced || fail "co-owner (too) treated as a contradiction: $out"
eh4="$(episode eh4 'User: Jules and Ana own the status page.')"
submit "$(cand ch4 "$eh4" 'Jules and Ana own the status page.' persist)"
eh5="$(episode eh5 'User: Ana owns the status page.')"
submit "$(cand ch5 "$eh5" 'Ana owns the status page.' persist)"
! printf '%s' "$out" | grep -q replaced || fail "co-owners treated as a contradiction: $out"
em1="$(episode em1 'User: Tom works on the billing team.')"
submit "$(cand cm1 "$em1" 'Tom works on the billing team.' persist)"
em2="$(episode em2 'User: Tom moved to the mobile team.')"
submit "$(cand cm2 "$em2" 'Tom moved to the mobile team.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed-replaced ' || fail "team move not replaced: $out"
grep -q 'reason=moved' "$pdir/audit.v2.tsv" || fail 'move not audited'
em3="$(episode em3 'User: Tom works on the payments API as well.')"
submit "$(cand cm3 "$em3" 'Tom works on the payments API as well.' persist)"
! printf '%s' "$out" | grep -q replaced || fail "a person on two things treated as a move: $out"
#     Days narrowed; the tentative assistant echo of the old days goes with it.
ed1="$(episode ed1 'User: Release builds run on Mondays and Thursdays from the main branch.')"
submit "$(cand cd1 "$ed1" 'Release builds run on Mondays and Thursdays from the main branch.' persist)"
ed2="$(episode ed2 'Assistant: Noted: release builds run Monday and Thursday from main.')"
submit "$(cand cd2 "$ed2" 'Noted: release builds run Monday and Thursday from main.' reverify)"
printf '%s' "$out" | grep -q '^decision=tentative ' || fail "echo not tentative: $out"
re2="$(rec_for 'release builds run Monday and Thursday from main')"; [ -n "$re2" ] || fail 'echo record missing'
ed3="$(episode ed3 'User: Release builds run on Mondays from the main branch.')"
submit "$(cand cd3 "$ed3" 'Release builds run on Mondays from the main branch.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed-replaced ' || fail "narrowed days not replaced: $out"
printf '%s' "$out" | grep -q '^decision=forgotten-stale ' || fail "stale echo not forgotten: $out"
[ ! -f "$re2" ] || fail 'stale echo still on disk'
grep -q 'tentative-contradicted' "$pdir/audit.v2.tsv" || fail 'stale echo not audited'
hits="$(b search "$pid" 'release builds Monday Thursday' --limit 5 | cut -f1)"
! printf '%s' "$hits" | grep -q "$(basename "$re2")" || fail 'stale echo still searchable'

printf 'autonomous-contradictions-self-check=ok\n'
