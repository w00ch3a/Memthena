#!/usr/bin/env bash
# Owner consent.md gates every automatic write, fails closed, flags expired
# records without deleting them, and yields only to a human outside MCP.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-consent.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'consent-rules self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_UPDATE=0 MEMTHENA_EMBED=0 MEMTHENA_WORK_AUTORUN=0
unset MEMTHENA_DECISIONS MEMTHENA_ACTOR MEMTHENA_VIA_MCP
vault="$fixture/vault"; mkdir -p "$fixture/ws"; pid=proj_consent
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$fixture/ws" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"; rules="$pdir/consent.md"
setc() { rm -f "$rules"; printf '%b' "$1" >"$rules"; }
refused() { if out="$("$@" 2>&1)"; then fail "accepted: $*"; fi; grep -q consent <<<"$out" || fail "no consent error for $*: $out"; }
note() { b memory working add "$pid" "$1"; }
stored() { grep -rlF "$1" "$pdir/okf/claims" >/dev/null; }
n=0
cand() { # name statement [extra]
  n=$((n + 1))
  { printf -- '---\ntype: ReviewItem\ntitle: Item %s\nbrain_review_kind: claim\nbrain_review_state: proposed\nbrain_confidence: 0.95\nbrain_risk: low\nbrain_sensitivity: internal\nbrain_loading_temperature: warm\nbrain_source_authority: repository\nbrain_provider_id: fixture-provider\nbrain_provider_version: 1\nbrain_candidate_id: %s\nbrain_provenance: "episode://%s"\n' "$1" "$1" "$ep"
    printf '%b---\n# Item %s\n\n%s\n' "${3:-}" "$1" "$2"; } >"$fixture/$1.md"
}
submit() { cand "$@"; b reflect submit "$pid" "$fixture/$1.md"; }
approve() { b review decide "$pid" "$1" approved --actor human:owner --reason override; }

printf 'Kiln workshop log.\n' >"$fixture/kiln.md"
ep="$(basename "$(b ingest-source "$pid" "$fixture/kiln.md" | sed -n 's/.*episode=\([^ ]*\).*/\1/p')" .md)"
setc '# Consent rules\n\nDo not remember:\n- payroll\n\nExpire after 0 days:\n- standup\n'
out="$(submit blocked 'The payroll ledger is stored in the finance cabinet.')"; grep -q 'reason=consent-blocked' <<<"$out" || fail 'blocked candidate not refused'
! stored 'payroll ledger' || fail 'blocked candidate written'
out="$(submit allowed 'The kiln schedule is posted on Mondays.')"; grep -q '^promotion=ok ' <<<"$out" || fail 'allowed candidate refused'
out="$(submit expiring 'Standup notes mention the oven checklist.')"; grep -q '^promotion=ok ' <<<"$out" || fail 'expiring candidate refused'
exp_file="$(grep -rlF 'oven checklist' "$pdir/okf/claims")"
out="$(b consent review "$pid")"; grep -Fq "${exp_file##*/}" <<<"$out" && [ -f "$exp_file" ] || fail 'expired record not listed and kept'
! MEMTHENA_VIA_MCP=1 approve blocked >/dev/null 2>&1 && ! b review decide "$pid" blocked approved --actor robot --reason x >/dev/null 2>&1 && ! stored 'payroll ledger' || fail 'non-human overrode consent'
cand pending 'The payroll archive moved to the annex.'; cp "$fixture/pending.md" "$pdir/review/pending.md"
out="$(MEMTHENA_VIA_MCP=1 "$cli" --root "$vault" review decide "$pid" pending approved --actor human:agent --reason x)"; grep -q consent-blocked <<<"$out" || fail 'MCP human actor exempted'
out="$(approve blocked)"; grep -q 'promotion=ok' <<<"$out" && stored 'payroll ledger' || fail 'human cannot override a dropped candidate'
out="$(submit tagged 'Harbour cranes close during autumn gales.' 'tags: [payroll]\n')"; grep -q 'reason=consent-blocked' <<<"$out" || fail 'tags not matched'
cand c1 'Orchard ladders.' 'brain_category: payroll\n'; cand c2 'Orchard ladders.' 'brain_topic_id: payroll\n'
for f in c1 c2; do refused b ingest-source "$pid" "$fixture/$f.md"; done

# Every other intake path goes through the same gate.
printf 'The payroll ledger is red.\n' >"$fixture/cap.md"
refused b intention add "$pid" --action 'Check payroll books' --trigger keyword:kiln
refused b ruled-out add "$pid" --approach 'payroll sheets' --reason slow
refused b bridge capture --source-root "$fixture/ws" --project-id "$pid" --record "$fixture/cap.md"
refused b topic add "$pid" 'payroll topics'
refused b label add "$pid" okf/claims/allowed.md payroll --reason tagging
mkdir -p "$fixture/home/.claude"; cp "$fixture/cap.md" "$fixture/home/.claude/CLAUDE.md"
b host-memory snapshot "$pid" --host claude-code --home "$fixture/home" >/dev/null || :
! grep -rqF 'payroll ledger is red' "$pdir" || fail 'host-memory capture bypassed consent'

# Normalised, bounded matching.
for v in 'PAYROLL run' 'p\xd0\xb0yroll run' 'pay\xe2\x80\x8broll run' '\xef\xbd\x90\xef\xbd\x81\xef\xbd\x99roll run' 'pay\xc2\xadroll run' 'pay-roll run'; do refused note "$(printf %b "$v")"; done
setc 'Do not remember:\n- pay\n- category: health\n- sensitivity: restricted\n'
note 'payment reminder for the kiln' >/dev/null || fail 'matching ignores word boundaries'
refused note 'medication dose changed'
printf -- '---\ntitle: t\nbrain_sensitivity: restricted\n---\nbarn doors\n' >"$fixture/s.md"
refused b ingest-source "$pid" "$fixture/s.md"

# Accepted spellings of the policy; everything unparseable fails closed.
for v in '## Do not remember:\n- payroll' 'Do not remember\n  * payroll' "DON\xe2\x80\x99T REMEMBER:\n-\tpayroll" '\xef\xbb\xbfDO NOT REMEMBER:\r\n- payroll\r\n'; do setc "$v"; refused note 'payroll v'; done
for v in 'Never store:\n- payroll' '- payroll' 'Do not remember:\npayroll' 'Do not remember:\n- e' 'Expire after ten days:\n- payroll'; do setc "$v"; refused note "unrelated $v"; done
refused submit inv 'Garden hoses are coiled in shed four.'
rm "$rules"; printf 'Do not remember:\n- payroll\n' >"$fixture/real.md"; ln -s "$fixture/real.md" "$rules"
refused note 'garden hoses'
rm "$rules"; ln -s "$fixture/missing" "$rules"; refused note 'garden hoses'
setc 'Do not remember:\n- payroll\n'; chmod 000 "$rules"
[ -r "$rules" ] || refused note 'garden hoses'

# Expiry is clamped; a failing helper stamps nothing.
setc 'Expire after 99999999999999999999 days:\n- ferry\n'
printf '#!/bin/sh\ncase "$*" in *consent.md*) exit 1 ;; esac\nexec %s "$@"\n' "$(command -v python3)" >"$fixture/nopy"; chmod +x "$fixture/nopy"
refused env MEMTHENA_OKF_PYTHON="$fixture/nopy" "$cli" --root "$vault" working add "$pid" 'ferry timetable'
submit h2 'The ferry departs pier nine hourly.' >/dev/null
grep -q '^brain_consent_expire_days: "*3650' "$pdir/okf/claims/h2.md" && grep -Eq '^brain_consent_expires_at: "?[0-9]{4}-' "$pdir/okf/claims/h2.md" || fail 'expiry not clamped'
printf 'consent-rules self-check passed\n'
