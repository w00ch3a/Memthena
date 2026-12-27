#!/usr/bin/env bash
# Memthena NAS trust mode (MEMTHENA_NAS_TRUST_SECONDS / LLM_BRAIN_NAS_TRUST_SECONDS,
# opt-in, default 0 = off). Search output stays identical with the window on
# or off. Every write through the CLI (which Hermes and MCP use) is visible
# on the next search. The Python record-cache window is still checked
# directly, because other helpers still open that cache.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-nas-trust.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset LLM_BRAIN_NAS_TRUST_SECONDS MEMTHENA_NAS_TRUST_SECONDS
fail() { printf 'nas-trust-self-check: %s\n' "$*" >&2; exit 1; }
vault="$fixture/v"; mkdir -p "$fixture/ws"; "$cli" --root "$vault" project ensure "$fixture/ws" --id proj_t >/dev/null
project="$vault/projects/proj_t"; mkdir -p "$project/okf/claims"
for i in 1 2 3 4 5 6; do
  printf -- '---\ntype: Claim\ntitle: Ferry %s\nbrain_review_state: approved\nbrain_sensitivity: internal\nbrain_schema_version: 3\n---\n# Ferry %s\n\nThe harbour ferry %s leaves at pier %s.\n' "$i" "$i" "$i" "$i" >"$project/okf/claims/c$i.md"
done
touch -t "$(python3 -c 'import time; print(time.strftime("%Y%m%d%H%M.%S", time.localtime(time.time()-60)))')" "$project"/okf/claims/*.md
search() { "$cli" --root "$vault" search proj_t "harbour ferry" --limit 10 "$@"; }
plain="$(MEMTHENA_NAS_TRUST_SECONDS=0 search)"
# Default off (unset = 0): repeated searches keep the same output.
one="$(search)"; two="$(search)"
[ "$plain" = "$one" ] && [ "$one" = "$two" ] || fail 'default search output changed'
# Opt-in (30 s): same output as the default path, including the LLM_BRAIN alias.
export MEMTHENA_NAS_TRUST_SECONDS=30
one="$(search)"; two="$(search)"
[ "$plain" = "$one" ] && [ "$one" = "$two" ] || fail 'trust mode changed search output'
alias_out="$(LLM_BRAIN_NAS_TRUST_SECONDS=30 MEMTHENA_NAS_TRUST_SECONDS= search)"
[ "$plain" = "$alias_out" ] || fail 'LLM_BRAIN alias changed search output'
junk_out="$(MEMTHENA_NAS_TRUST_SECONDS=junk search)"
[ "$plain" = "$junk_out" ] || fail 'an invalid trust value changed search output'
python3 - "$repo_root" <<'PY' || fail 'default must be 0 (off)'
import os, sys
sys.path.insert(0, os.path.join(sys.argv[1], "lib")); import okf
for k in ("MEMTHENA_NAS_TRUST_SECONDS", "LLM_BRAIN_NAS_TRUST_SECONDS"): os.environ.pop(k, None)
assert okf._trust_seconds() == 0
os.environ["MEMTHENA_NAS_TRUST_SECONDS"] = "5"; os.environ["LLM_BRAIN_NAS_TRUST_SECONDS"] = "99"; assert okf._trust_seconds() == 5
PY
# Every CLI write is visible on the next search.
mkrev() { printf -- '---\ntype: ReviewItem\ntitle: "%s"\nbrain_project_id: proj_t\nbrain_candidate_id: %s\nbrain_review_kind: claim\nbrain_review_state: proposed\nbrain_confidence: 0.9\nbrain_risk: low\nbrain_sensitivity: internal\nbrain_loading_temperature: warm\nbrain_source_authority: user\nbrain_provider_id: fixture\nbrain_provider_version: "1"\nbrain_provenance: "episode://fixture"\nbrain_schema_version: 3\n---\n# %s\n\nThe harbour ferry %s has a new timetable.\n' "$1" "$1" "$1" "$1" >"$project/review/$1.md"; }
mkrev claim_trust01
"$cli" --root "$vault" review decide proj_t claim_trust01 approved --actor human:test --reason fixture >/dev/null
[ -f "$project/okf/claims/claim_trust01.md" ] || fail 'promotion fixture failed'
after="$(search)"; grep -q 'claim_trust01' <<<"$after" || fail 'promoted record missing from search after write'
printf -- '---\ntitle: Hermes note\n---\nThe harbour ferry capture from Hermes.\n' >"$fixture/ws/note.md"
"$cli" --root "$vault" bridge capture --source-root "$fixture/ws" --project-id proj_t --record "$fixture/ws/note.md" >/dev/null
"$cli" --root "$vault" --project-id proj_t ingest "$fixture/ws/note.md" >/dev/null
"$cli" --root "$vault" index build proj_t >/dev/null
after="$(search)"; grep -q 'claim_trust01' <<<"$after" || fail 'promoted record missing after later writes'
# A record edited in place by a writer that does not use the CLI is seen at once
# when the trust window is off.
python3 - "$project/okf/claims/c1.md" <<'PY'
import os, sys
p = sys.argv[1]; st = os.stat(p); t = open(p).read().replace("Ferry 1", "Ferry One")
open(p, "w").write(t)
PY
grep -q 'Ferry One' <<<"$(MEMTHENA_NAS_TRUST_SECONDS=0 search)" || fail 'default (off) must see the edit at once'
python3 - "$repo_root" "$project" <<'PY'
import os, sys, time
sys.path.insert(0, os.path.join(sys.argv[1], "lib")); import okf
def fail(m): print("nas-trust-self-check:", m, file=sys.stderr); sys.exit(1)
project = sys.argv[2]
os.environ["MEMTHENA_NAS_TRUST_SECONDS"] = "30"
if okf.RecordCache(project).trusted: fail("only callers asking for trust may get it")
c = okf.RecordCache(project, trust=True); c.save()
if not okf.RecordCache(project, trust=True).trusted: fail("opt-in window must trust after a saved sweep")
os.environ["MEMTHENA_NAS_TRUST_SECONDS"] = "0"
if okf.RecordCache(project, trust=True).trusted: fail("=0 must disable trust")
os.environ.pop("MEMTHENA_NAS_TRUST_SECONDS", None)
os.environ["MEMTHENA_NAS_TRUST_SECONDS"] = "1"
c = okf.RecordCache(project, trust=True); c.save()
time.sleep(1.2)
if okf.RecordCache(project, trust=True).trusted: fail("expired window must force a sweep")
print("nas-trust-self-check: ok")
PY
