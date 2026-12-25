#!/usr/bin/env bash
# 0.17 "the human is not involved": Memthena decides its own candidates.  With
# the default MEMTHENA_DECISIONS=autonomous, a memthena-extractor candidate is
# committed (confirmed), committed as tentative (ranked lower; confirmed by an
# independent episode, otherwise fully forgotten when its window ends), merged
# into the record it repeats (every source kept), dropped when it holds a
# secret, or settled by the promotion gate's own contradiction rules.  Nothing
# is left in a review queue.  Every provider is decided the same way: a
# bring-your-own model (openai-compatible, a loopback stub) and a command
# provider too.  MEMTHENA_DECISIONS=review keeps the old queue.  Free-text and
# structural contradictions are in autonomous-contradictions-self-check.sh.
# Needs no model: candidates are written the way lib/memthena_extract.py writes
# them; the Memthena embedder is bundled (pure Python).
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-autonomous.XXXXXX")"
trap 'if "$cli" service stop >/dev/null; then :; fi; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'autonomous-decisions-self-check: %s\n' "$*" >&2; exit 1; }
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

# 1. Auto-commit: confident extractor, System One not against -> confirmed record with provenance.
e1="$(episode e1 'User: The billing exports run nightly at 02:00 from the reporting replica.')"
submit "$(cand c1 "$e1" 'The billing exports run nightly at 02:00 from the reporting replica.' persist)"
printf '%s' "$out" | grep -q '^decision=confirmed ' || fail "auto-commit: $out"
r1="$(rec_for 'billing exports run nightly')"; [ -n "$r1" ] || fail 'no confirmed record'
grep -q '^status: stable' "$r1" && grep -q '^brain_commitment_action: persist' "$r1" || fail 'confirmed record fields'
grep -q '^brain_provider_id: "memthena-extractor"' "$r1" && grep -q '^brain_provenance: "review://' "$r1" || fail 'provenance missing'
[ "$(queue)" = 0 ] || fail 'auto-commit left a queue item'

# 2. Auto-merge: the same fact again (same episode) -> merged into the record, no new record.
submit "$(cand c1b "$e1" 'The billing exports run nightly at 02:00 from the reporting replica.' persist 'brain_system_one: "fixture repeat"')"
printf '%s' "$out" | grep -q '^decision=merged ' || fail "merge: $out"
[ "$(grep -rlF 'billing exports run nightly' "$pdir/okf/claims" | wc -l | tr -d ' ')" = 1 ] || fail 'merge created a second record'
grep -q "^brain_corroborating_sources: .*episode://$e1" "$r1" || fail 'merge did not keep the source'
grep -q 'autonomous-merged' "$pdir/audit.v2.tsv" || fail 'merge not audited'

# 3. Tentative then confirmed by an independent episode.
e2="$(episode e2 'User: Priya owns the fraud rules engine now.')"
submit "$(cand c2 "$e2" 'Priya owns the fraud rules engine now.' reverify)"
printf '%s' "$out" | grep -q '^decision=tentative ' || fail "tentative: $out"
r2="$(rec_for 'Priya owns the fraud rules engine')"; [ -n "$r2" ] || fail 'tentative record missing'
grep -q '^brain_commitment_action: reverify' "$r2" && grep -q '^brain_reverify_after: "20' "$r2" || fail 'tentative fields'
[ -f "$pdir/reflection/.tentative" ] || fail 'tentative marker'
# ranked lower: a tentative record scores below an equally matching confirmed one
e2b="$(episode e2b 'User: Priya owns the fraud rules dashboard too.')"
submit "$(cand c2b "$e2b" 'Priya owns the fraud rules dashboard too.' persist)"
top="$(b search "$pid" 'Priya owns fraud rules' --limit 2 | awk -F '\t' 'NR == 2 { print $1 }')"
case "$top" in *"$(basename "$(rec_for 'fraud rules dashboard')")") ;; *) fail "tentative record was not ranked lower (top=$top)" ;; esac
e3="$(episode e3 'Assistant: Noted. Priya owns the fraud rules engine now.')"
submit "$(cand c3 "$e3" 'Priya owns the fraud rules engine now.' reverify)"
printf '%s' "$out" | grep -q '^decision=confirmed ' || fail "independent repeat did not confirm: $out"
grep -q '^brain_commitment_action: persist' "$r2" && ! grep -q '^brain_reverify_after:' "$r2" || fail 'confirmation fields'
grep -q "^brain_corroborating_sources: .*episode://$e3" "$r2" || fail 'confirming source not kept'
grep -q 'tentative-confirmed' "$pdir/audit.v2.tsv" || fail 'confirmation not audited'

# 4. Tentative then decayed: full forget after the window, with an audit trail.
e4="$(episode e4 'User: Tom moved to the mobile team.')"
submit "$(cand c4 "$e4" 'Tom moved to the mobile team.' reverify)"
r4="$(rec_for 'Tom moved to the mobile team')"; [ -n "$r4" ] || fail 'tentative record 4 missing'
id4="$(basename "$r4" .md)"
sweep="$(b work decisions sweep "$pid")"; printf '%s' "$sweep" | grep -q 'forgotten=0' || fail "early sweep forgot something: $sweep"
sweep="$(b work decisions sweep "$pid" --now 2099-01-01T00:00:00Z)"
printf '%s' "$sweep" | grep -q 'forgotten=1' || fail "decay: $sweep"
[ ! -f "$r4" ] && [ ! -f "$pdir/review/$id4.md" ] || fail 'decayed memory not fully forgotten'
[ -f "$pdir/okf/retractions/$id4.md" ] || fail 'no retraction tombstone'
grep -q 'tentative-forgotten' "$pdir/audit.v2.tsv" || fail 'forget not audited'
[ -f "$r1" ] && [ -f "$r2" ] || fail 'decay touched a confirmed record'
! b search "$pid" 'Tom mobile team' | grep -q "$id4" || fail 'forgotten memory still searchable'

# 5. Secret: dropped automatically, nothing queued or committed, no secret printed.
e5="$(episode e5 'User: deploy notes for the staging box.')"
fake="api_key = \"$(printf 'Z%.0s' $(seq 1 24))\""
cand c5 "$e5" "The staging $fake is in the notes." persist >/dev/null
before="$(ls "$pdir/review" | wc -l | tr -d ' ')"
out="$(b reflect submit "$pid" "$fixture/c/c5.md" 2>&1 || true)"
printf '%s' "$out" | grep -q 'reflection=blocked .*decision=dropped' || fail "secret not dropped: $out"
! printf '%s' "$out" | grep -q 'ZZZZZZZZ' || fail 'secret printed'
[ "$(ls "$pdir/review" | wc -l | tr -d ' ')" = "$before" ] || fail 'secret candidate created a review item'
! grep -rq 'ZZZZZZZZZZZZ' "$pdir/okf" "$pdir/review" || fail 'secret copied into memory'
grep -q 'decision=dropped' "$pdir/audit.v2.tsv" || fail 'secret drop not audited'

# 6. Contradiction: A -> B -> A on one state key is settled by the flip-flop guard (current value kept).
ea="$(episode ea 'User: The office kettle colour is crimson enamel.')"
submit "$(cand ka "$ea" 'The office kettle colour is crimson enamel.' persist 'brain_state_key: kettle.colour')"; sleep 1
eb="$(episode eb 'User: The office kettle colour is cobalt steel.')"
submit "$(cand kb "$eb" 'The office kettle colour is cobalt steel.' persist 'brain_state_key: kettle.colour')"; sleep 1
printf '%s' "$out" | grep -q '^decision=confirmed ' || fail "B: $out"
ec="$(episode ec 'User: Office kettle colour: crimson enamel again, per facilities.')"
submit "$(cand kc "$ec" 'Office kettle colour: crimson enamel again, per facilities.' persist 'brain_state_key: kettle.colour')"
printf '%s' "$out" | grep -q '^decision=contradiction-kept-current ' || fail "flip-flop: $out"
grep -q 'flip-flop-held' "$pdir/audit.v2.tsv" || fail 'flip-flop not audited'
! grep -rqF 'crimson enamel again' "$pdir/okf/claims" || fail 'flip-flop reversal was committed'

# 8. Bring-your-own model (openai-compatible, a stdlib stub on 127.0.0.1, no network):
#    decided by Memthena exactly like its own extractor; nothing is queued.
state="$fixture/stub"; mkdir -p "$state"
python3 "$repo_root/tests/fixtures/openai_stub.py" "$state" &
stub_pid=$!
trap '[ -z "${stub_pid:-}" ] || kill "$stub_pid" 2>/dev/null || true; if "$cli" service stop >/dev/null; then :; fi; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
# Up to 30 s: a cold Python on a loaded CI runner can take more than 5 s.
for _ in $(seq 1 300); do [ -s "$state/port" ] && break; ps -p "$stub_pid" >/dev/null || break; sleep 0.1; done
[ -s "$state/port" ] || fail 'stub server did not start'
export MEMTHENA_LOCAL_LLM_URL="http://127.0.0.1:$(cat "$state/port")/v1" MEMTHENA_LOCAL_LLM_MODEL=stub-model
printf '%s\n' 'User: the invoice worker retries failed webhooks five times.' 'User: maybe the archive bucket gets cleaned up in spring.' >"$fixture/byo.md"
b ingest-source "$pid" "$fixture/byo.md" >/dev/null
cat >"$state/reply.txt" <<'JSON'
{"candidates": [
 {"kind": "claim", "title": "Invoice webhook retries", "statement": "The invoice worker retries failed webhooks five times.", "quote": "the invoice worker retries failed webhooks five times", "confidence": 0.97, "risk": "low", "sensitivity": "internal"},
 {"kind": "claim", "title": "Archive bucket clean-up", "statement": "The archive bucket may be cleaned up in spring.", "quote": "maybe the archive bucket gets cleaned up in spring", "confidence": 0.4, "risk": "low", "sensitivity": "internal"}
]}
JSON
out="$(b reflect run "$pid" --provider openai-compatible 2>&1)" || fail "BYO run failed: $out"
printf '%s' "$out" | grep -q '^decision=confirmed ' || fail "BYO confident candidate not confirmed: $out"
printf '%s' "$out" | grep -q '^decision=tentative ' || fail "BYO unsure candidate not tentative: $out"
rb="$(rec_for 'retries failed webhooks five times')"; [ -n "$rb" ] || fail 'BYO record missing'
grep -q '^brain_commitment_action: persist' "$rb" && grep -q '^brain_confidence: 0.89' "$rb" || fail 'BYO confidence not capped at 0.89 (no outside model rates itself)'
grep -q '^brain_decided_by: "process:memthena-autonomous"' "$rb" || fail 'BYO record not marked as decided by Memthena'
rt="$(rec_for 'archive bucket may be cleaned up')"; [ -n "$rt" ] || fail 'BYO tentative record missing'
grep -q '^brain_commitment_action: reverify' "$rt" && grep -q '^brain_confidence: 0.4' "$rt" || fail 'BYO tentative fields'
[ "$(queue)" = 0 ] || fail "BYO left $(queue) queue item(s)"
#    A BYO candidate holding a secret is dropped: hash-only quarantine note and audit row, no review item.
before="$(ls "$pdir/review" | wc -l | tr -d ' ')"
printf '{"candidates": [{"kind": "claim", "title": "Deploy key", "statement": "The deploy key is AKIAABCDEFGHIJKLMNOP for billing.", "quote": "the invoice worker retries failed webhooks five times", "confidence": 0.9, "risk": "low", "sensitivity": "internal"}]}' >"$state/reply.txt"
out="$(b reflect run "$pid" --provider openai-compatible --force 2>&1 || true)"
! printf '%s' "$out" | grep -q 'AKIAABCDEFGHIJKLMNOP' || fail 'BYO secret printed'
printf '%s' "$out" | grep -q 'reflection=blocked .*decision=dropped' || fail "BYO secret not dropped: $out"
[ "$(ls "$pdir/review" | wc -l | tr -d ' ')" = "$before" ] || fail 'BYO secret created a review item'
! grep -rq 'AKIAABCDEFGHIJKLMNOP' "$pdir/okf" "$pdir/review" || fail 'BYO secret copied into memory'
printf '{"candidates": []}' >"$state/reply.txt"
#    Any other (command) provider: the same flow, through work run-once too.
mkdir -p "$fixture/cmd"
cat >"$fixture/cmd-provider" <<SH
#!/bin/sh
cp "$fixture"/cmd/*.md "\$2"/ 2>/dev/null || true
SH
chmod +x "$fixture/cmd-provider"
ecm="$(episode ecm 'User: the nightly report email goes to the finance-ops list.')"
printf '%s\n' '---' 'type: ReviewItem' 'title: "Nightly report recipients"' 'brain_review_kind: claim' 'brain_confidence: 0.92' 'brain_risk: low' \
  'brain_sensitivity: internal' 'brain_source_authority: provider' 'brain_provider_id: fixture-command' 'brain_provider_version: "1"' \
  "brain_provenance: \"episode://$ecm\"" '---' '# Nightly report recipients' '' 'The nightly report email goes to the ops-reports list.' >"$fixture/cmd/one.md"
out="$(b reflect run "$pid" --provider "$fixture/cmd-provider" --force --limit 1 2>&1)" || fail "command provider run failed: $out"
printf '%s' "$out" | grep -qE '^decision=(confirmed|tentative)' || fail "command provider candidate not decided: $out"
grep -rqF 'nightly report email goes to the ops-reports list' "$pdir/okf/claims" || fail 'command provider candidate not committed'
rm -f "$fixture/cmd"/*.md
[ "$(queue)" = 0 ] || fail "command provider left $(queue) queue item(s)"

# 10. A secret-bearing source under autonomous decisions: blocked, no review item.
printf 'deploy notes\npassword = "%s"\n' "$(printf 'Q%.0s' $(seq 1 20))" >"$fixture/secret-src.md"
before="$(ls "$pdir/review" | wc -l | tr -d ' ')"
out="$(b ingest-source "$pid" "$fixture/secret-src.md" 2>&1 || true)"
! printf '%s' "$out" | grep -q 'QQQQQQQQ' || fail 'source secret printed'
[ "$(ls "$pdir/review" | wc -l | tr -d ' ')" = "$before" ] || fail 'blocked source created a review item'
grep 'ingest-blocked' "$pdir/audit.v2.tsv" | grep -q 'decision=dropped' || fail 'blocked source not audited as dropped'
! grep -rq 'QQQQQQQQ' "$pdir/okf" "$pdir/review" "$pdir/sources" || fail 'source secret copied'

# 12. MCP agent capture (brain_capture through mcp serve) is decided automatically:
#     reflected by the configured provider, committed, nothing queued; a sensitive
#     memory is owner-only; a secret is dropped with a hash-only audit row.
cat >"$fixture/mcp-provider" <<'SH'
#!/bin/sh
ep="$(awk '/^brain_episode_id:/ { gsub(/"/, "", $2); print $2; exit }' "$1")"
ref="$(awk '/^brain_source_ref:/ { gsub(/"/, "", $2); print $2; exit }' "$1")"
src="$(cat "$1"; cat @VAULT@/projects/*/"$ref" 2>/dev/null)"
case "$src" in *"medical leave"*) stmt='Ana has medical leave booked for May.' ;; *) stmt='Marco owns the invoice exporter.' ;; esac
printf '%s\n' '---' 'type: ReviewItem' "title: \"$stmt\"" 'brain_review_kind: claim' 'brain_confidence: 0.92' 'brain_risk: low' \
  'brain_sensitivity: internal' 'brain_source_authority: provider' 'brain_provider_id: fixture-mcp-reflector' 'brain_provider_version: "1"' \
  "brain_provenance: \"episode://$ep\"" '---' "# $stmt" '' "$stmt" >"$2/candidate.md"
SH
sed -i.bak "s|@VAULT@|$vault|" "$fixture/mcp-provider" && rm -f "$fixture/mcp-provider.bak"
chmod +x "$fixture/mcp-provider"
mcp_call() { # text -> mcp responses on stdout
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' \
    '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
    "$(python3 -c 'import json,sys; print(json.dumps({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"brain_capture","arguments":{"title":"Agent note","text":sys.argv[1],"project_id":sys.argv[2]}}}))' "$1" "$pid")" \
    | (cd "$ws" && MEMTHENA_REFLECTOR="$fixture/mcp-provider" MEMTHENA_WORK_AUTORUN=0 MEMTHENA_SERVICE_SOCKET="$fixture/.svc/s.sock" MEMTHENA_SERVICE_CACHE="$fixture/.svc/c" "$cli" --root "$vault" mcp serve)
}
mout="$(mcp_call 'User: heads up, Marco owns the invoice exporter.')"
printf '%s' "$mout" | grep -q '"isError": *false\|\\"status\\": *\\"ok\\"' || fail "MCP capture failed: $mout"
MEMTHENA_REFLECTOR="$fixture/mcp-provider" MEMTHENA_WORK_AUTORUN=0 b work run-once "$pid" >/dev/null || fail 'work run-once after MCP capture failed'
rmc="$(rec_for 'Marco owns the invoice exporter')"; [ -n "$rmc" ] || fail 'MCP capture was not decided into memory'
grep -q '^brain_decided_by: "process:memthena-autonomous"' "$rmc" || fail 'MCP capture not decided by Memthena'
[ "$(queue)" = 0 ] || fail "MCP capture left $(queue) queue item(s)"
mcp_call 'User: Ana has medical leave booked for May.' >/dev/null
MEMTHENA_REFLECTOR="$fixture/mcp-provider" MEMTHENA_WORK_AUTORUN=0 b work run-once "$pid" >/dev/null || fail 'work run-once (sensitive) failed'
rpv="$(rec_for 'medical leave booked for May')"; [ -n "$rpv" ] || fail 'sensitive MCP capture not decided'
grep -q '^brain_sensitivity: private' "$rpv" || fail 'sensitive MCP memory is not owner-only private'
before="$(ls "$pdir/review" | wc -l | tr -d ' ')"
mout="$(mcp_call "User: the deploy token = \"$(printf 'W%.0s' $(seq 1 24))\" for staging.")"
! printf '%s' "$mout" | grep -q 'WWWWWWWW' || fail 'MCP secret echoed'
[ "$(ls "$pdir/review" | wc -l | tr -d ' ')" = "$before" ] || fail 'MCP secret created a review item'
! grep -rq 'WWWWWWWWWWWW' "$pdir/okf" "$pdir/review" "$pdir/sources" "$pdir/episodes" || fail 'MCP secret stored'
[ "$(grep -c 'ingest-blocked.*decision=dropped' "$pdir/audit.v2.tsv")" -ge 2 ] || fail 'MCP secret not audited as dropped'

[ "$(queue)" = 0 ] || fail "review queue not empty: $(queue)"

# 7. MEMTHENA_DECISIONS=review keeps the old behaviour (queued, nothing committed).
e7="$(episode e7 'User: The coffee machine is descaled every Friday.')"
out="$(MEMTHENA_DECISIONS=review b reflect submit "$pid" "$(cand c7 "$e7" 'The coffee machine is descaled every Friday.' persist)" 2>&1)"
printf '%s' "$out" | grep -q '^review=queued .*state=proposed' || fail "review mode: $out"
! grep -rqF 'descaled every Friday' "$pdir/okf/claims" || fail 'review mode committed'
set +e; MEMTHENA_DECISIONS=bogus b reflect submit "$pid" "$fixture/c/c7.md" >/dev/null 2>&1; rc=$?; set -e
[ "$rc" = 64 ] || fail "bad MEMTHENA_DECISIONS must exit 64 (rc=$rc)"
printf '%s\n' 'autonomous-decisions-self-check=ok'
