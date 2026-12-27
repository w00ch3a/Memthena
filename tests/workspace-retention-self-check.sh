#!/usr/bin/env bash
# Google Workspace 30-day rule.  Gmail / Drive-origin captures are
# tagged with an expiry, lessons drawn from them inherit it, they stay out of
# exports and the personal eval set, and `workspace purge` lists (default) or
# deletes (--apply) expired content.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"; cli="$root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-workspace.XXXXXX")"; trap 'if "$cli" service stop >/dev/null; then :; fi; rm -rf "$fixture"' EXIT
export MEMTHENA_DEFER_EVIDENCE_INDEX=1 MEMTHENA_CACHE_DIR="$fixture/cache"
export MEMTHENA_SERVICE_SOCKET="$fixture/.svc/service.sock" MEMTHENA_SERVICE_CACHE="$fixture/.svc/cache"
fail() { printf 'workspace-retention self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; project_id="proj_gws"
b project ensure "$ws" --id "$project_id" >/dev/null
project="$vault/projects/$project_id"

printf 'Email from the landlord: the lease renewal for unit 4 is due in March.\n' >"$fixture/mail.md"
out="$(b bridge capture --source-root "$ws" --project-id "$project_id" --record "$fixture/mail.md" --origin gmail)"
episode_rel="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["episode_ref"])' <<<"$out")"
episode="$project/$episode_rel"
grep -Fxq 'brain_origin: gmail' "$episode" || fail "origin not tagged: $(cat "$episode")"
expires="$(sed -n 's/^brain_expires_at: "\(.*\)"$/\1/p' "$episode")"
python3 - "$expires" <<'PY' || fail "expiry not about 30 days out: $expires"
import datetime, sys
at = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
days = (at - datetime.datetime.now(datetime.timezone.utc)).total_seconds() / 86400
assert 29.9 < days <= 30.01, days
PY
set +e; b bridge capture --source-root "$ws" --project-id "$project_id" --record "$fixture/mail.md" --origin dropbox >/dev/null 2>&1; rc=$?; set -e
[ "$rc" = 64 ] || fail "bad origin accepted (rc=$rc)"

episode_id="$(sed -n 's/^brain_episode_id: //p' "$episode")"
printf '%s\n' '---' 'type: ReviewItem' 'title: "Lease renewal month"' "brain_project_id: $project_id" 'brain_candidate_id: lease_month' \
  'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' \
  'brain_loading_temperature: warm' 'brain_source_authority: user' 'brain_provider_id: fixture' 'brain_provider_version: "1"' \
  "brain_provenance: \"episode://$episode_id\"" 'brain_schema_version: 3' '---' '# Lease renewal month' '' 'The unit 4 lease renewal is due in March.' >"$project/review/lease_month.md"
b review decide "$project_id" lease_month approved --actor human:test --reason fixture >/dev/null || fail 'promotion failed'
record="$project/okf/claims/lease_month.md"
[ -f "$record" ] || fail 'lesson not promoted'
grep -Eq '^brain_origin: "?gmail"?$' "$record" && grep -Fq "brain_expires_at: \"$expires\"" "$record" || fail "lesson did not inherit origin/expiry: $(cat "$record")"
grep -Fq 'workspace-origin-carried' "$project/audit.v2.tsv" || fail 'carry not audited'

# Kept out of exports and the personal eval set.
b export knowledge-catalog "$project_id" >/dev/null
! find "$project/exports/knowledge-catalog" -name 'lease_month.md' | grep -q . || fail 'Gmail-origin lesson exported'
python3 - "$root/scripts/personal-eval.py" <<'PY' || fail 'personal eval would use Gmail-origin record'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("pe", sys.argv[1]); pe = importlib.util.module_from_spec(spec); spec.loader.exec_module(pe)
assert not pe.is_target_safe({"brain_review_state": "approved", "brain_origin": "gmail"})
assert pe.is_target_safe({"brain_review_state": "approved"})
PY

# Not yet expired: nothing listed.
out="$(b workspace purge "$project_id")"
grep -Fq 'workspace_purge=dry-run' <<<"$out" && grep -Fq 'expired=0' <<<"$out" || fail "unexpired content listed: $out"
# Dry run after expiry lists everything and deletes nothing.
later="2099-01-01T00:00:00Z"
before="$(find "$project" -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256)"
out="$(b workspace purge "$project_id" --now "$later")"
for rel in okf/claims/lease_month.md "$episode_rel" review/lease_month.md; do grep -Fq "$rel" <<<"$out" || fail "dry run misses $rel: $out"; done
grep -Eq '^source	sources/' <<<"$out" || fail "dry run misses the stored source: $out"
[ "$before" = "$(find "$project" -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256)" ] || fail 'dry run changed the vault'
# --apply deletes it and recall no longer finds it.
b search "$project_id" 'lease renewal unit' | grep -Fq lease_month || fail 'fixture not searchable before purge'
out="$(b workspace purge "$project_id" --now "$later" --apply)"
grep -Fq 'workspace_purge=applied' <<<"$out" && grep -Fq 'kept=0' <<<"$out" || fail "apply failed: $out"
[ ! -f "$record" ] && [ ! -f "$episode" ] && [ ! -f "$project/review/lease_month.md" ] || fail 'expired files remain'
! ls "$project"/sources/*mail* >/dev/null 2>&1 || fail 'stored Gmail source remains'
! b search "$project_id" 'lease renewal unit' | grep -Fq lease_month || fail 'purged lesson still searchable'
! grep -rqF 'unit 4 lease' "$MEMTHENA_CACHE_DIR" 2>/dev/null || fail 'record cache still holds the text'
grep -Fq 'workspace-purged' "$project/audit.v2.tsv" || fail 'purge not audited'
b lint --project "$project_id" >/dev/null || fail 'lint failed after purge'
printf 'workspace-retention self-check passed\n'
