#!/usr/bin/env bash
# Owner consent.md blocks automatic writes of named categories, lets allowed
# categories through, and flags expired records for review without deleting them.
# A human review decide still writes a blocked category.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-consent.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'consent-rules self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_UPDATE=0
unset MEMTHENA_DECISIONS
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"
git -C "$ws" init -q
pid=proj_consent
"$cli" --root "$vault" project ensure "$ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
cat >"$pdir/consent.md" <<'CONSENT'
# Consent rules

Do not remember:
- payroll

Expire after 0 days:
- standup
CONSENT

episode() {
  printf '%s\n' "$2" >"$fixture/$1.md"
  "$cli" --root "$vault" ingest-source "$pid" "$fixture/$1.md" | sed -n 's/.*episode=\([^ ]*\).*/\1/p' | tail -n 1
}
cand() {
  local name="$1" episode="$2" statement="$3"
  cat >"$fixture/$name.md" <<EOF
---
type: ReviewItem
title: ${statement:0:60}
brain_review_kind: claim
brain_review_state: proposed
brain_confidence: 0.95
brain_risk: low
brain_sensitivity: internal
brain_loading_temperature: warm
brain_source_authority: repository
brain_provider_id: fixture-provider
brain_provider_version: 1
brain_provenance: "episode://$(basename "$episode" .md)"
---
# ${statement:0:60}

$statement
EOF
  printf '%s\n' "$fixture/$name.md"
}

e_block="$(episode block 'Payroll notes stay out of automatic memory.')"
out="$("$cli" --root "$vault" reflect submit "$pid" "$(cand blocked "$e_block" 'The payroll ledger is stored in the finance cabinet.')")"
printf '%s\n' "$out" | grep -Eq 'reason=consent-blocked|decision=dropped' || fail "blocked category was not refused: $out"
grep -rlF 'payroll ledger' "$pdir/okf/claims" >/dev/null 2>&1 && fail 'blocked category was written automatically'

e_ok="$(episode ok 'The kiln schedule is posted on Mondays.')"
out="$("$cli" --root "$vault" reflect submit "$pid" "$(cand allowed "$e_ok" 'The kiln schedule is posted on Mondays.')")"
printf '%s\n' "$out" | grep -q '^promotion=ok ' || fail "allowed category did not promote: $out"
grep -rlF 'kiln schedule is posted' "$pdir/okf/claims" >/dev/null || fail 'allowed record missing'

e_exp="$(episode exp 'Standup notes mention the kiln checklist.')"
out="$("$cli" --root "$vault" reflect submit "$pid" "$(cand expiring "$e_exp" 'Standup notes mention the kiln checklist.')")"
printf '%s\n' "$out" | grep -q '^promotion=ok ' || fail "expiring category did not promote: $out"
exp_file="$(grep -rlF 'Standup notes mention the kiln checklist' "$pdir/okf/claims")"
[ -n "$exp_file" ] || fail 'expiring record missing'
grep -q '^brain_consent_expires_at:' "$exp_file" || fail 'expiring record was not stamped'
review="$("$cli" --root "$vault" consent review "$pid")"
printf '%s\n' "$review" | grep -Fq "$(basename "$exp_file")" || fail "expired record not listed: $review"
[ -f "$exp_file" ] || fail 'expired record was deleted'

e_man="$(episode man 'Owner records a payroll exception on purpose.')"
cand manual "$e_man" 'The payroll exception is recorded by the owner.' >/dev/null
cp "$fixture/manual.md" "$pdir/review/manual_owner.md"
out="$("$cli" --root "$vault" review decide "$pid" manual_owner approved --actor human:owner --reason 'owner override')"
printf '%s\n' "$out" | grep -q 'promotion=ok' || fail "manual write was blocked: $out"
grep -rlF 'payroll exception is recorded by the owner' "$pdir/okf/claims" >/dev/null || fail 'manual write did not create a record'
printf 'consent-rules self-check passed\n'
