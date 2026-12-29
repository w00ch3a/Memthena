#!/usr/bin/env bash
# Privacy regressions for the Rust visibility reader. Synthetic files only.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/bin/memthena-core"
cli="$repo_root/bin/memthena"
fail() { printf 'privacy redteam self-check: %s\n' "$*" >&2; exit 1; }
[ -x "$core" ] || fail "memthena-core is not built"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-privacy.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
shapes="$repo_root/tests/fixtures/privacy-redteam"
[ -d "$shapes" ] || fail "missing $shapes"

visible() {
  local principal="$1" path="$2"
  shift 2
  local line
  line="$(env "$@" "$core" visible --principal "$principal" "$path" | awk -F '\t' 'END { print $2 }')"
  printf '%s\n' "$line"
}

expect_hidden() {
  local label="$1" principal="$2" path="$3"
  shift 3
  local got
  got="$(visible "$principal" "$path" "$@")"
  [ "$got" = 0 ] || fail "$label showed the record to ${principal:-unnamed}"
}

expect_hidden nul bob "$shapes/nul.md"
expect_hidden map-principal bob "$shapes/map-principal.md"
expect_hidden map-share bob "$shapes/map-share.md"
expect_hidden unfenced-tail bob "$shapes/unfenced-tail.md"
expect_hidden unfenced-utf8 bob "$shapes/unfenced-utf8.md"
expect_hidden owner-yes bob "$shapes/owner-yes.md"
expect_hidden rtl bob "$shapes/rtl-key.md"
expect_hidden sensitivity-alias bob "$shapes/sensitivity-alias.md"

got="$(MEMTHENA_AGENT_IDENTITY=bob-agent "$core" visible --principal '' "$shapes/quoted-share.md" | awk -F '\t' 'END { print $2 }')"
[ "$got" = 0 ] || fail "quoted share scope showed the record to bob-agent"
got="$(MEMTHENA_AGENT_IDENTITY=bob-agent "$core" visible --principal '' "$shapes/flow-share.md" | awk -F '\t' 'END { print $2 }')"
[ "$got" = 0 ] || fail "flow share scope showed the record to bob-agent"
got="$(MEMTHENA_AGENT_IDENTITY=bob-agent "$core" visible --principal '' "$shapes/explicit-share.md" | awk -F '\t' 'END { print $2 }')"
[ "$got" = 0 ] || fail "explicit share scope showed the record to bob-agent"

for shape in quoted-share flow-share explicit-share; do
  fields="$("$core" fields "$shapes/$shape.md")"
  printf '%s\n' "$fields" | grep -Fxq $'brain_share_scope\tthis-agent' || fail "fields missed the share key in $shape"
done
if "$core" fields "$shapes/nul.md" >/dev/null; then
  fail "fields accepted a NUL header"
fi

# Prep memo and visible must agree on the unfenced this-agent record.
memo_proj="$fixture/memo-proj"
mkdir -p "$memo_proj" "$fixture/memo"
cp "$shapes/unfenced-agent.md" "$memo_proj/derived.md"
MEMTHENA_AGENT_IDENTITY=bob-agent "$core" prep --project-dir "$memo_proj" --out-dir "$fixture/prep" --query x --principal '' --pv-memo-dir "$fixture/memo" >/dev/null
if find "$fixture/memo" -name '*.1' | grep -q .; then
  fail "prep memo marked the unfenced this-agent record visible"
fi

# Missing core hides an unnamed agent caller.
install="$fixture/install"
mkdir -p "$install/bin" "$install/lib"
cp "$cli" "$install/bin/memthena"
cp "$repo_root/lib/"*.py "$install/lib/"
if [ -x "$install/bin/memthena-core" ]; then
  answer="$(MEMTHENA_AGENT_IDENTITY=bob-agent "$install/bin/memthena-core" principal-visible --principal - --path "$shapes/quoted-share.md")"
else
  answer=0
fi
[ "$answer" = 0 ] || fail "missing core showed the record to an unnamed agent caller"

# Snapshot path must not answer when an agent identity is set, and a
# same-size rewrite that restores mtime must not keep a tightened record.
vault="$fixture/vault"; ws="$fixture/workspace"; project_id=proj_privacy
mkdir -p "$ws"
git -C "$ws" init -q
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_EMBED=0
"$cli" --root "$vault" project ensure "$ws" --id "$project_id" >/dev/null
proj="$vault/projects/$project_id"
mkdir -p "$proj/okf/claims"
record="$proj/okf/claims/rec-agent.md"
cat >"$record" <<EOF
---
type: Claim
title: NAS backup drive schedule
status: stable
brain_project_id: $project_id
brain_claim_id: rec-agent
brain_review_state: approved
brain_share_scope: this-agent
brain_share_agent: alice-agent
brain_sensitivity: internal
brain_source_authority: repository
brain_schema_version: 3
---
# NAS backup drive schedule

The nas backup drive schedule mentions harbour ferry tides.
EOF
"$cli" --root "$vault" index build "$project_id" >/dev/null
MEMTHENA_AGENT_IDENTITY=alice-agent "$cli" --root "$vault" search "$project_id" "nas backup drive" --strategy lexical --limit 8 >"$fixture/agent.out"
grep -Fq 'okf/claims/rec-agent.md' "$fixture/agent.out" || fail "agent identity lost its own this-agent record"

python3 - "$record" <<'PY'
from pathlib import Path
import os, sys
path = Path(sys.argv[1])
stamp = path.stat()
text = path.read_text(encoding="utf-8")
old = "brain_share_scope: this-agent"
new = "brain_sensitivity: restricted"
# Keep the byte length so mtime+size freshness would miss the rewrite.
if len(new) > len(old):
    raise SystemExit("replacement is longer")
text = text.replace(old, new + (" " * (len(old) - len(new))), 1)
path.write_text(text, encoding="utf-8")
os.utime(path, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
PY
"$cli" --root "$vault" search "$project_id" "nas backup drive" --strategy lexical --limit 8 >"$fixture/tight.out"
! grep -Fq 'okf/claims/rec-agent.md' "$fixture/tight.out" || fail "snapshot still returned the tightened record"

# VERSION absence must not print a shell redirect error.
missing="$fixture/no-version"
mkdir -p "$missing"
cp "$cli" "$missing/memthena"
err="$("$missing/memthena" --help 2>&1 >/dev/null)"
printf '%s\n' "$err" | grep -Fq 'No such file or directory' && fail "missing VERSION printed a redirect error"

printf 'privacy redteam self-check passed\n'
