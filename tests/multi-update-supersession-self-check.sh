#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
okf_py="$repo_root/lib/okf.py"
ext_py="$repo_root/lib/memthena_extract.py"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'multi-update-supersession self-check: %s\n' "$*" >&2; exit 1; }
contains() { grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"; }
not_contains() { ! grep -Fq -- "$2" <<<"$1" || fail "unexpected: $2"; }

# Stage 1: Contradiction detection across 6 chained updates (arXiv 2612.28115)
for i in 1 2 3 4 5; do
  next=$((i + 1))
  why="$(python3 "$ext_py" contradicts "The production deploy port is 844$next." "The production deploy port is 844$i.")"
  [ "$why" != "compatible" ] || fail "stage 1 failed: v$i -> v$next not detected as contradiction"
done

vault="$fixture/vault"
work="$fixture/work"
mkdir -p "$vault" "$work"
git -C "$work" init -q
pid="$($cli --root "$vault" project ensure "$work" --id proj_multi | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

# Chain A: 6 chained updates via brain_supersedes on shared state_key.
# Deliberately give v1 extra query keywords to test the Monotonic Retrieval Paradox!
for i in 1 2 3 4 5 6; do
  prev_line=""
  [ "$i" -gt 1 ] && prev_line="brain_supersedes: okf/claims/port-v$((i - 1)).md"
  extra=""
  [ "$i" = 1 ] && extra=" deploy port production service deploy port"
  cat >"$pdir/okf/claims/port-v$i.md" <<EOF
---
type: Claim
title: Production deploy port v$i
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-0${i}T00:00:00Z"}
brain_project_id: proj_multi
brain_state_key: prod-deploy-port
brain_valid_from: "2026-12-0${i}T00:00:00Z"
brain_valid_to: "2099-01-01T00:00:00Z"
$prev_line
brain_review_state: approved
brain_schema_version: 3
---
# Production deploy port v$i

The production deploy port is 844$i.$extra
EOF
done

# Chain B: 4 chained updates via OKF v0.3 status: deprecated + superseded_by
regions=("us-east-1" "eu-west-1" "ap-northeast-1" "ap-southeast-4")
for idx in 0 1 2 3; do
  n=$((idx + 1))
  reg="${regions[$idx]}"
  if [ "$n" -lt 4 ]; then
    st="deprecated"
    sup_line="superseded_by: /claims/region-v$((n + 1)).md"
  else
    st="stable"
    sup_line=""
  fi
  cat >"$pdir/okf/claims/region-v$n.md" <<EOF
---
type: Claim
title: Primary cloud region v$n
status: $st
$sup_line
generated: {by: "llm-brain/0.18.0", at: "2026-12-1${n}T00:00:00Z"}
brain_project_id: proj_multi
brain_review_state: approved
brain_schema_version: 3
---
# Primary cloud region v$n

Primary cloud region is $reg.
EOF
done

# Stage 2: State rewrite — LifecycleResolver resolves every old version to the latest
python3 - "$okf_py" "$pdir" <<'PY'
import importlib.util, sys
from pathlib import Path

spec = importlib.util.spec_from_file_location("okf", sys.argv[1])
okf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(okf)
pdir = Path(sys.argv[2])
resolver = okf.LifecycleResolver(pdir)

for i in range(1, 6):
    r = resolver.resolve(pdir / f"okf/claims/port-v{i}.md")
    assert r["state"] == "historical" and r["reason"] == "superseded" and r["effective_ref"] == "okf/claims/port-v6.md", f"port-v{i}: {r}"
r6 = resolver.resolve(pdir / "okf/claims/port-v6.md")
assert r6["state"] == "current", f"port-v6: {r6}"

for i in range(1, 4):
    r = resolver.resolve(pdir / f"okf/claims/region-v{i}.md")
    assert r["state"] == "historical" and r["reason"] == "superseded" and r["effective_ref"] == "okf/claims/region-v4.md", f"region-v{i}: {r}"
r4 = resolver.resolve(pdir / "okf/claims/region-v4.md")
assert r4["state"] in ("current", "unknown-validity"), f"region-v4: {r4}"
print("stage 2 lifecycle resolution ok")
PY

# Stage 3: Retrieval suppression — default search returns ONLY v6 and region-v4
MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null
port_hits="$(MEMTHENA_EMBED=0 $cli --root "$vault" search "$pid" "production deploy port")"
contains "$port_hits" 'okf/claims/port-v6.md'
for i in 1 2 3 4 5; do
  not_contains "$port_hits" "okf/claims/port-v$i.md"
done

reg_hits="$(MEMTHENA_EMBED=0 $cli --root "$vault" search "$pid" "primary cloud region")"
contains "$reg_hits" 'okf/claims/region-v4.md'
for i in 1 2 3; do
  not_contains "$reg_hits" "okf/claims/region-v$i.md"
done

# Stage 4: Pack readout — context pack contains ONLY latest values, zero superseded values
pack_raw="$(MEMTHENA_EMBED=0 $cli --root "$vault" pack build "$pid" --agent generic --task "production deploy port and primary cloud region" --budget-tokens 600)"
pack_path="$(printf '%s\n' "$pack_raw" | sed -n 's/.*file=\([^ ]*\).*/\1/p' | tail -n 1)"
[ -n "$pack_path" ] || pack_path="$(printf '%s\n' "$pack_raw" | tail -n 1)"
[ -f "$pack_path" ] || fail "stage 4 pack missing: $pack_raw"
pack_text="$(cat "$pack_path")"
contains "$pack_text" '8446'
contains "$pack_text" 'ap-southeast-4'
for old_val in "is 8441." "is 8442." "is 8443." "is 8444." "is 8445." "us-east-1" "eu-west-1" "ap-northeast-1"; do
  not_contains "$pack_text" "$old_val"
done

printf 'multi-update-supersession self-check passed\n'
