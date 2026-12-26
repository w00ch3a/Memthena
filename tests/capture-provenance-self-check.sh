#!/usr/bin/env bash
# And #10: bridge capture records the writer model
# (--writer-model or the record's brain_writer_model) and flags zero-width or
# bidi control characters without changing a byte; scheduled and subagent
# sessions are read-only unless they opt in.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"; cli="$root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-capture-prov.XXXXXX")"; trap 'rm -rf "$fixture"' EXIT
export MEMTHENA_DEFER_EVIDENCE_INDEX=1
unset MEMTHENA_SESSION_KIND MEMTHENA_NONINTERACTIVE_WRITES
fail() { printf 'capture-provenance self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"
vault="$fixture/vault"; ws="$fixture/ws"; mkdir -p "$ws"; project_id="proj_prov"
b project ensure "$ws" --id "$project_id" >/dev/null
project="$vault/projects/$project_id"
cap() { b bridge capture --source-root "$ws" --project-id "$project_id" "$@"; }
episode_of() { python3 -c 'import json,sys; print(json.load(sys.stdin)["episode_ref"])'; }

printf 'Plain note about the ferry timetable.\n' >"$fixture/plain.md"
out="$(cap --record "$fixture/plain.md" --writer-model 'grok-4.3-fast')"
grep -Fq 'brain_writer_model: "grok-4.3-fast"' "$project/$(episode_of <<<"$out")" || fail "writer model not recorded: $out"

printf -- '---\nbrain_writer_model: model-from-record\n---\nAnother ferry note.\n' >"$fixture/fm.md"
out="$(cap --record "$fixture/fm.md")"
grep -Fq 'brain_writer_model: "model-from-record"' "$project/$(episode_of <<<"$out")" || fail 'record brain_writer_model not carried'

printf 'Pay \xe2\x80\xaeinvoice\xe2\x80\xac now.\nzero\xe2\x80\x8bwidth here\nclean line\n' >"$fixture/bidi.md"
before="$(shasum -a 256 <"$fixture/bidi.md" | cut -d' ' -f1)"
out="$(cap --record "$fixture/bidi.md" 2>"$fixture/bidi.err")"
episode="$project/$(episode_of <<<"$out")"
grep -Fq 'brain_hidden_unicode: 2' "$episode" || fail "hidden Unicode not flagged: $(cat "$episode")"
grep -Fq '"hidden-unicode"' <<<"$out" && grep -Fq '"hidden_unicode":2' <<<"$out" || fail "JSON lacks hidden-unicode warning: $out"
grep -Fq 'hidden-unicode' "$fixture/bidi.err" || fail 'no stderr warning'
stored="$project/$(sed -n 's/^brain_source_ref: "\(.*\)"$/\1/p' "$episode")"
[ "$(shasum -a 256 <"$stored" | cut -d' ' -f1)" = "$before" ] || fail 'flagged content was altered'
grep -Fq 'hidden-unicode-flagged' "$project/audit.v2.tsv" || fail 'flag not audited'

for kind in scheduled subagent; do
  printf 'A %s note that must not be written.\n' "$kind" >"$fixture/$kind.md"
  n_before="$(find "$project/episodes" -name '*.md' | wc -l | tr -d ' ')"
  out="$(cap --record "$fixture/$kind.md" --session-kind "$kind")"
  grep -Fq '"status":"skipped"' <<<"$out" && grep -Fq '"read-only-session"' <<<"$out" || fail "$kind capture not skipped: $out"
  [ "$(find "$project/episodes" -name '*.md' | wc -l | tr -d ' ')" = "$n_before" ] || fail "$kind session wrote an episode"
done
out="$(MEMTHENA_SESSION_KIND=scheduled cap --record "$fixture/scheduled.md")"
grep -Fq '"status":"skipped"' <<<"$out" || fail "MEMTHENA_SESSION_KIND ignored: $out"
out="$(cap --record "$fixture/scheduled.md" --session-kind scheduled --allow-write)"
grep -Fq '"status":"ok"' <<<"$out" && grep -Fq 'brain_session_kind: scheduled' "$project/$(episode_of <<<"$out")" || fail "opt-in write failed: $out"
out="$(MEMTHENA_NONINTERACTIVE_WRITES=1 cap --record "$fixture/subagent.md" --session-kind subagent)"
grep -Fq '"status":"ok"' <<<"$out" || fail "env opt-in ignored: $out"
out="$(cap --record "$fixture/plain.md" --session-kind interactive)"
grep -Fq '"status":"ok"' <<<"$out" || fail "interactive refused: $out"
set +e; cap --record "$fixture/plain.md" --session-kind cron >/dev/null 2>&1; rc=$?; set -e
[ "$rc" = 64 ] || fail "bad session kind accepted (rc=$rc)"
b lint --project "$project_id" >/dev/null || fail 'lint failed'
printf 'capture-provenance self-check passed\n'
