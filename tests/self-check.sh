#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

mkdir -p \
  "$fixture/registry" \
  "$fixture/projects/proj_demo/okf" \
  "$fixture/projects/proj_demo/episodes" \
  "$fixture/projects/proj_demo/concepts" \
  "$fixture/projects/proj_demo/claims" \
  "$fixture/projects/proj_demo/review"

external_root="$fixture/external-source-root"
mkdir -p "$external_root/wiki/concepts"
cat >"$fixture/registry/projects.tsv" <<REGISTRY
schema_version	project_id	alias	fingerprint	git_root	remote	status	updated_at
1	proj_demo	demo	path:$external_root	$external_root		active	2026-07-01T00:00:00Z
REGISTRY

: >"$fixture/projects/proj_demo/audit.log"
cat >"$fixture/projects/proj_demo/okf/index.md" <<'INDEX'
# Demo

See [[External Concept]].
INDEX
cat >"$external_root/wiki/concepts/External Concept.md" <<'EXTERNAL'
# External Concept
EXTERNAL
: >"$fixture/projects/proj_demo/episodes/episode_1.md"
: >"$fixture/projects/proj_demo/concepts/concept_1.md"
: >"$fixture/projects/proj_demo/claims/claim_1.md"
: >"$fixture/projects/proj_demo/review/review_1.md"

doctor_output="$("$repo_root/bin/llm-brain" doctor "$fixture")"
stats_output="$("$repo_root/bin/llm-brain" stats "$fixture")"

case "$doctor_output" in
  *"doctor=ok"*) ;;
  *) printf 'doctor failed: %s\n' "$doctor_output" >&2; exit 1 ;;
esac

case "$stats_output" in
  *"projects=1"*"episodes=1"*"concepts=1"*"claims=1"*"review_items=1"*) ;;
  *) printf 'stats failed: %s\n' "$stats_output" >&2; exit 1 ;;
esac

source_file="$fixture/input-source.md"
cat >"$source_file" <<'SOURCE'
# Source

This is a synthetic source for the self-check.
SOURCE

ingest_output="$("$repo_root/bin/llm-brain" ingest-source proj_demo "$source_file" "$fixture")"
case "$ingest_output" in
  *"ingest-source=ok"*"project=proj_demo"*"source_hash="*"episode="*"review="*) ;;
  *) printf 'ingest failed: %s\n' "$ingest_output" >&2; exit 1 ;;
esac
[ ! -f "$fixture/projects/proj_demo/schema.version" ] || { printf 'legacy ingest silently changed schema\n' >&2; exit 1; }
[ ! -f "$fixture/projects/proj_demo/okf/project.md" ] || { printf 'legacy ingest silently changed canonical memory\n' >&2; exit 1; }

# map was removed in the 30 Nov command cut (no callers): it exits 64 with a note and writes nothing.
if "$repo_root/bin/llm-brain" map proj_demo "$fixture" >"$fixture/map-removed.out" 2>&1; then
  printf 'removed map command unexpectedly passed\n' >&2
  exit 1
fi
grep -Fq 'map was removed' "$fixture/map-removed.out" || { printf 'map removal note missing\n' >&2; exit 1; }
[ ! -e "$fixture/projects/proj_demo/INDEX.md" ] || { printf 'removed map still wrote INDEX.md\n' >&2; exit 1; }

# About 20 visible commands (21 + help since `update` joined); older names stay as hidden aliases (not listed one by one).
help_out="$("$repo_root/bin/llm-brain" help)"
visible="$(printf '%s\n' "$help_out" | sed -n '/^Commands:/,/^$/p' | awk '/^  [a-z]/{print $1}' | sort -u | wc -l | tr -d ' ')"
[ "$visible" -le 22 ] || { printf 'too many visible commands: %s\n' "$visible" >&2; exit 1; }
for hidden in validate-source host-memory decide-serve ingest-source; do
  if printf '%s\n' "$help_out" | grep -Eq "^  $hidden( |$)"; then printf 'hidden alias listed in usage: %s\n' "$hidden" >&2; exit 1; fi
done
[ "$("$repo_root/bin/llm-brain" --root "$fixture" --cwd "$external_root" detect 2>/dev/null)" = "$("$repo_root/bin/llm-brain" --root "$fixture" --cwd "$external_root" project detect 2>/dev/null)" ] || { printf 'project detect differs from detect alias\n' >&2; exit 1; }

lint_output="$("$repo_root/bin/llm-brain" lint "$fixture")"
case "$lint_output" in
  *"errors=0"*"warnings=0"*) ;;
  *) printf 'lint failed: %s\n' "$lint_output" >&2; exit 1 ;;
esac

secret_file="$fixture/secret-source.md"
cat >"$secret_file" <<'SECRET'
token="sk-123456789012345678901234"
SECRET

if "$repo_root/bin/llm-brain" ingest-source proj_demo "$secret_file" "$fixture" >"$fixture/secret.out" 2>&1; then
  printf 'secret scan unexpectedly passed\n' >&2
  exit 1
fi

case "$(cat "$fixture/secret.out")" in
  *"secret-scan-blocked"*) ;;
  *) printf 'secret scan did not report block\n' >&2; exit 1 ;;
esac

printf 'llm-brain self-check passed\n'
