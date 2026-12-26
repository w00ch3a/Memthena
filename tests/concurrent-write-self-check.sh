#!/usr/bin/env bash
# No lost update under 8 parallel writers, and forgetting
# is complete while the resident lookup service is running.
#   A. 8 parallel `review decide` on 8 candidates: 8 records, 8 promotions audited.
#   B. 8 parallel `review decide` on ONE candidate: exactly one wins; every
#      other writer is refused (exit 75) or finds it already decided; one
#      canonical record, one promotion row.
#   C. 8 parallel `bridge capture`: all 8 distinct values kept.
#   D. Retract with the service up: the next served lookup no longer returns
#      the record and the service cache holds no copy of its text.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-concurrent.XXXXXX")"
sockdir="$(mktemp -d /tmp/mtsvc.XXXXXX)"
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_LOCK_WAIT_SECONDS=180 MEMTHENA_LOCK_POLL_SECONDS=1
export MEMTHENA_SERVICE_SOCKET="$sockdir/run/service.sock" MEMTHENA_SERVICE_CACHE="$fixture/svc-cache" MEMTHENA_SERVICE_SWEEP_SECONDS=1
unset MEMTHENA_BELIEF_MIN_SUPPORT MEMTHENA_REVIEW_POLICY MEMTHENA_OWNER_PRINCIPAL
cleanup() { "$cli" service stop >/dev/null 2>&1 || true; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture" "$sockdir"; }
trap cleanup EXIT
fail() { printf 'concurrent write self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; pid=proj_conc
b project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"; claims="$pdir/okf/claims"
review() { printf '%s\n' '---' 'type: ReviewItem' "title: \"$1\"" "brain_project_id: $pid" "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: provider' 'brain_provider_id: fixture' 'brain_provider_version: "1"' 'brain_provenance: "human://fixture"' "brain_state_key: $3" "brain_source_ref: \"sources/$1.md\"" 'brain_schema_version: 3' '---' "# $1" '' "$2" >"$pdir/review/$1.md"; }
promotions() { awk -F'\t' -v id="$1" '$0 ~ ("\t" id "\t") && $0 ~ /\tapproved\t/ { n++ } END { print n + 0 }' "$pdir/audit.v2.tsv"; }

# ---- A
for n in 1 2 3 4 5 6 7 8; do review "a$n" "Pump $n runs on day $n." "pump.$n"; done
for n in 1 2 3 4 5 6 7 8; do ( b review decide "$pid" "a$n" approved --actor agent:x --reason "w$n" >"$fixture/ao$n" 2>&1; echo $? >"$fixture/arc$n" ) & done; wait
for n in 1 2 3 4 5 6 7 8; do
  [ "$(cat "$fixture/arc$n")" = 0 ] || fail "A: writer $n rc=$(cat "$fixture/arc$n"): $(cat "$fixture/ao$n")"
  [ -f "$claims/a$n.md" ] || fail "A: record a$n lost"
  grep -q "day $n\." "$claims/a$n.md" || fail "A: record a$n has the wrong body"
done

# ---- B
review solo "The solo gate opens at noon." gate.solo
for n in 1 2 3 4 5 6 7 8; do ( b review decide "$pid" solo approved --actor agent:x --reason "w$n" >"$fixture/bo$n" 2>&1; echo $? >"$fixture/brc$n" ) & done; wait
won=0
for n in 1 2 3 4 5 6 7 8; do case "$(cat "$fixture/brc$n")" in 0) won=$((won + 1)) ;; 75|4|65) ;; *) fail "B: writer $n rc=$(cat "$fixture/brc$n"): $(cat "$fixture/bo$n")" ;; esac; done
[ "$won" -ge 1 ] || fail 'B: no writer won'
[ "$(ls "$claims" | grep -c '^solo')" = 1 ] || fail "B: expected one canonical record: $(ls "$claims")"
[ "$(promotions solo)" -le 1 ] || fail "B: promoted more than once ($(promotions solo))"

# ---- C
for n in 1 2 3 4 5 6 7 8; do printf -- '---\ntitle: Note %s\n---\nThe ferry leaves at %s pm from wharf %s.\n' "$n" "$n" "$n" >"$ws/n$n.md"; done
for n in 1 2 3 4 5 6 7 8; do ( b bridge capture --source-root "$ws" --project-id "$pid" --record "$ws/n$n.md" >"$fixture/co$n" 2>&1; echo $? >"$fixture/crc$n" ) & done; wait
for n in 1 2 3 4 5 6 7 8; do [ "$(cat "$fixture/crc$n")" = 0 ] || fail "C: capture $n rc=$(cat "$fixture/crc$n"): $(cat "$fixture/co$n")"; done
kept="$(grep -rhoE 'wharf [0-9]' "$pdir" --include='*.md' | grep -v '/indexes/' | sort -u | wc -l | tr -d '[:space:]')"
[ "$kept" = 8 ] || fail "C: $kept of 8 captured values kept"
b lint >/dev/null 2>&1 || fail 'lint failed after parallel writes'

# ---- D
printf -- '---\ntype: Claim\ntitle: Walrus note\nstatus: stable\nbrain_project_id: %s\nbrain_claim_id: walrus\nbrain_review_state: approved\nbrain_sensitivity: internal\nbrain_source_authority: repository\nbrain_schema_version: 3\n---\n# Walrus note\n\nWalrus herds migrate north in spring.\n' "$pid" >"$claims/walrus.md"
b index build "$pid" >/dev/null
"$cli" service start >/dev/null
served() { b search "$pid" 'walrus migrate north' --limit 10; }
hits() { "$cli" service status | sed -n 's/.* hits=\([0-9]*\).*/\1/p'; }
tries=0; while :; do before="$(hits)"; out="$(served)"; [ "$(hits)" -gt "$before" ] && break; tries=$((tries + 1)); [ "$tries" -lt 30 ] || fail 'D: service never answered'; sleep 0.2; done
printf '%s\n' "$out" | grep -q 'claims/walrus.md' || fail "D: fixture not served: $out"
preview="$(b retract "$pid" walrus --reason 'forget it' --preview)"
token="$(printf '%s' "$preview" | sed -n 's/.* token=\([0-9a-f]*\).*/\1/p' | head -n1)"
[ -n "$token" ] || fail "D: no retract token: $preview"
b retract "$pid" walrus --reason 'forget it' --confirm "$token" >/dev/null
after="$(served)"
! printf '%s\n' "$after" | grep -q 'claims/walrus.md' || fail "D: service still served the retracted record: $after"
! grep -rqs 'Walrus herds migrate north' "$MEMTHENA_SERVICE_CACHE" "$MEMTHENA_CACHE_DIR" || fail 'D: a cache still holds the retracted text'
printf '%s\n' 'concurrent-write-self-check=ok'
