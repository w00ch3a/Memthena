#!/usr/bin/env bash
# #6 (30 Nov ideas): first-seen dates do not move on re-ingest.  Re-ingesting
# the same bytes, or re-extracting the same fact, keeps the earliest
# first-seen date; packs and recall that show age use it, not the re-sync
# time.  Supersession order (latest write wins) is unchanged.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/llm-brain"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-first-seen.XXXXXX")"
trap '[ "${LLM_BRAIN_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
export LLM_BRAIN_CACHE_DIR="$fixture/cache"
unset LLM_BRAIN_FIRST_SEEN
fail() { printf 'first seen self-check: %s\n' "$*" >&2; exit 1; }
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"
b() { "$cli" --root "$vault" "$@"; }
b project ensure "$ws" --id proj_f >/dev/null
pdir="$vault/projects/proj_f"
checks=()
field() { sed -n "s/^$2: *\"\{0,1\}\([^\"]*\)\"\{0,1\}$/\1/p" "$1" | head -n 1; }

# 1. Ingest, age the episode to 1 March, re-ingest the same bytes.
printf '%s\n' '# Release notes' '' 'The build server runs nightly at 02:00.' >"$fixture/notes.md"
b ingest-source proj_f "$fixture/notes.md" >/dev/null
ep1="$(find "$pdir/episodes" -name '*.md' | head -n 1)"
[ -n "$(field "$ep1" brain_first_seen_at)" ] || fail 'episode has no first-seen date'
mkdir -p "$pdir/episodes/2026-03-01"
old_ep="$pdir/episodes/2026-03-01/$(basename "$ep1")"
sed -e 's/^brain_first_seen_at: .*/brain_first_seen_at: "2026-03-01T09:00:00Z"/' -e 's/^timestamp: .*/timestamp: "2026-03-01T09:00:00Z"/' "$ep1" >"$old_ep"; rm -f "$ep1"
b ingest-source proj_f "$fixture/notes.md" >/dev/null
ep2="$(find "$pdir/episodes" -name '*.md' ! -path '*2026-03-01*' | head -n 1)"
[ -n "$ep2" ] || fail 're-ingest did not write a new episode'
[ "$(field "$ep2" brain_first_seen_at)" = 2026-03-01T09:00:00Z ] || fail "re-ingest moved first-seen: $(field "$ep2" brain_first_seen_at)"
[ "$(field "$ep2" timestamp)" != 2026-03-01T09:00:00Z ] || fail 'fixture did not re-ingest'
checks+=(reingest_keeps_first_seen=ok)

# 2. A fact extracted from the re-ingested episode carries the first-seen date.
mkreview() { printf '%s\n' '---' 'type: ReviewItem' "title: \"$2\"" 'brain_project_id: proj_f' "brain_candidate_id: $1" 'brain_review_kind: claim' 'brain_review_state: proposed' 'brain_confidence: 0.9' 'brain_risk: low' 'brain_sensitivity: internal' 'brain_loading_temperature: warm' 'brain_source_authority: user' 'brain_provider_id: fixture' 'brain_provider_version: "1"' "brain_provenance: \"$4\"" 'brain_schema_version: 3' '---' "# $2" '' "$3" >"$pdir/review/$1.md"; }
ep2_id="$(field "$ep2" brain_episode_id)"
mkreview r-build 'Nightly build time' 'The build server runs nightly at 02:00.' "episode://$ep2_id"
b review decide proj_f r-build approved --actor human:test --reason t >/dev/null
[ "$(field "$pdir/okf/claims/r-build.md" brain_first_seen_at)" = 2026-03-01T09:00:00Z ] || fail "promotion lost first-seen: $(grep first_seen "$pdir/okf/claims/r-build.md" || true)"
checks+=(promotion_carries=ok)

# 3. Re-extraction of an identical fact keeps the older record's date.
printf '%s\n' '---' 'type: Claim' 'title: "Deploy window"' 'status: stable' 'generated: {by: "agent:x", at: "2026-02-01T00:00:00Z"}' 'sources: [{resource: "fixture"}]' 'brain_project_id: proj_f' 'brain_claim_id: deploy-old' 'brain_review_state: approved' 'brain_source_authority: human-directive' 'brain_sensitivity: internal' 'brain_schema_version: 3' '---' '# Deploy window' '' 'Deploys happen in the Tuesday afternoon window.' >"$pdir/okf/claims/deploy-old.md"
mkreview r-deploy 'Deploy window again' 'Deploys happen in the  Tuesday afternoon window.' 'human://fixture'
b review decide proj_f r-deploy approved --actor human:test --reason t --overrule-belief >/dev/null
[ "$(field "$pdir/okf/claims/r-deploy.md" brain_first_seen_at)" = 2026-02-01T00:00:00Z ] || fail "re-extraction got a fresh date: $(grep first_seen "$pdir/okf/claims/r-deploy.md" || true)"
checks+=(reextraction_keeps_date=ok)

# 4. Packs that show age use it (timeline layout), recall shows it.
p="$(b pack build proj_f --task 'when did the nightly build time change' --layout timeline | sed -n 's/.*file=\([^ ]*\).*/\1/p')"
grep -Fq -- '- 2026-03-01 — Nightly build time' "$p" || fail "timeline uses the re-sync date: $(grep -F 'Nightly build' "$p" | head -n 2)"
checks+=(pack_age_uses_first_seen=ok)
printf '%s\n' 'nightly build server time' >"$fixture/q.txt"
ctx="$(b bridge recall --source-root "$ws" --project-id proj_f --query-file "$fixture/q.txt" | python3 -c 'import json,sys; print(json.load(sys.stdin)["context_markdown"])')"
grep -Fq 'First seen: `2026-03-01T09:00:00Z`' <<<"$ctx" || fail "recall lacks first-seen: $ctx"
checks+=(recall_shows_first_seen=ok)

# 5. Off switch: a new re-ingest gets a fresh date again (0.14 behaviour).
rm -f "$ep2"
LLM_BRAIN_FIRST_SEEN=0 "$cli" --root "$vault" ingest-source proj_f "$fixture/notes.md" >/dev/null
ep3="$(find "$pdir/episodes" -name '*.md' ! -path '*2026-03-01*' | head -n 1)"
[ "$(field "$ep3" brain_first_seen_at)" != 2026-03-01T09:00:00Z ] || fail 'off switch ignored'
checks+=(off_switch=ok)
printf 'first seen self-check passed: %s\n' "${checks[*]}"
