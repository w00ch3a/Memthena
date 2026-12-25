#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
lin_core="$repo_root/bin/memthena-core"
[ -x "$lin_core" ] || lin_core="$repo_root/core/target/debug/memthena-core"
export MEMTHENA_CORE="$lin_core"
ext_py="$repo_root/lib/memthena_extract.py"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'strength-gated-contradiction self-check: %s\n' "$*" >&2; exit 1; }

vault="$fixture/vault"
work="$fixture/work"
mkdir -p "$vault" "$work"
git -C "$work" init -q
pid="$($cli --root "$vault" project ensure "$work" --id proj_str | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

# 1. Strongly corroborated record (young: 1h old) vs (old: 180d old)
for label_ts in "young:2026-12-22T05:00:00Z" "old:2026-06-20T00:00:00Z"; do
  label="${label_ts%%:*}"
  ts="${label_ts#*:}"
  cat >"$pdir/okf/claims/strong-$label.md" <<EOF
---
type: Claim
title: Strong $label fact
status: stable
generated: {by: "llm-brain/0.18.0", at: "$ts"}
sources:
  - resource: sources/s1-$label.md
  - resource: sources/s2-$label.md
brain_project_id: proj_str
brain_source_ref: sources/s1-$label.md
brain_corroborating_sources: "sources/s2-$label.md"
brain_commitment_action: persist
brain_review_state: approved
brain_schema_version: 3
---
# Strong $label fact

Backup window is 02:00 UTC.
EOF
  cat >"$pdir/review/cand-strong-$label.md" <<EOF
---
type: ReviewItem
title: Challenge strong $label
brain_project_id: proj_str
brain_review_kind: claim
brain_review_state: proposed
brain_supersedes: okf/claims/strong-$label.md
brain_source_ref: sources/challenger-$label.md
brain_schema_version: 3
---
# Challenge strong $label

Backup window is 04:00 UTC.
EOF
done

# 2. Weak/tentative single-source record (young vs old) — must yield immediately regardless of age
for label_ts in "young:2026-12-22T05:00:00Z" "old:2026-06-20T00:00:00Z"; do
  label="${label_ts%%:*}"
  ts="${label_ts#*:}"
  cat >"$pdir/okf/claims/weak-$label.md" <<EOF
---
type: Claim
title: Weak $label fact
status: stable
generated: {by: "llm-brain/0.18.0", at: "$ts"}
brain_project_id: proj_str
brain_source_ref: sources/w1-$label.md
brain_commitment_action: reverify
brain_confidence: 0.75
brain_review_state: approved
brain_schema_version: 3
---
# Weak $label fact

Staging cache TTL is 60 seconds.
EOF
  cat >"$pdir/review/cand-weak-$label.md" <<EOF
---
type: ReviewItem
title: Challenge weak $label
brain_project_id: proj_str
brain_review_kind: claim
brain_review_state: proposed
brain_supersedes: okf/claims/weak-$label.md
brain_source_ref: sources/w-challenger-$label.md
brain_schema_version: 3
---
# Challenge weak $label

Staging cache TTL is 300 seconds.
EOF
done

# Run belief-check via Python and verify strength-gated, age-invariant outcomes + thresholds unchanged
python3 - "$lin_core" "$ext_py" "$pdir" <<'PY'
import importlib.util, json, subprocess, sys
from pathlib import Path

lin_py, ext_py, pdir = sys.argv[1], sys.argv[2], Path(sys.argv[3])

def check(cand):
    out = subprocess.check_output(
        [lin_py, "belief-check", "--project-dir", str(pdir), "--review", str(pdir / "review" / cand), "--json"],
        text=True,
    )
    return json.loads(out)

# Strong records resist single-source contradiction regardless of age (1h vs 180d)
sy = check("cand-strong-young.md")
so = check("cand-strong-old.md")
assert sy["verdict"] == "hold" and sy["strength"] == "strong" and sy["support"] >= 2, sy
assert so["verdict"] == "hold" and so["strength"] == "strong" and so["support"] >= 2, so

# Weak/tentative single-source records yield immediately regardless of age (1h vs 180d)
wy = check("cand-weak-young.md")
wo = check("cand-weak-old.md")
assert wy["verdict"] == "ok" and wy["strength"] == "weak" and wy["needed"] == 1, wy
assert wo["verdict"] == "ok" and wo["strength"] == "weak" and wo["needed"] == 1, wo

# Add a second independent challenger for strong-old -> support matched -> verdict=ok
(pdir / "review" / "cand-strong-old-2.md").write_text(
    "---\ntype: ReviewItem\ntitle: Second challenger\nbrain_project_id: proj_str\n"
    "brain_review_kind: claim\nbrain_review_state: proposed\n"
    "brain_supersedes: okf/claims/strong-old.md\n"
    "brain_source_ref: sources/challenger-old-2.md\nbrain_schema_version: 3\n---\n"
    "Backup window is 04:00 UTC.\n",
    encoding="utf-8",
)
so2 = check("cand-strong-old.md")
assert so2["verdict"] == "ok" and so2["challengers"] == 2, so2

# Verify thresholds unchanged: CONTRADICT_COS == 0.70
spec = importlib.util.spec_from_file_location("memthena_extract", ext_py)
ext = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ext)
assert ext.CONTRADICT_COS == 0.70, ext.CONTRADICT_COS
print("strength-gated contradiction checks ok")
PY

# 3. A promoted tentative single-source record carries sources: [{resource: "review record <id>"}].
# That pointer is not an independent source, so the record stays weak.
cat >"$pdir/okf/claims/weak-promoted.md" <<'EOF'
---
type: Claim
title: Weak promoted fact
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources: [{resource: "review record rev-weak-1"}]
brain_project_id: proj_str
brain_source_ref: sources/wp1.md
brain_commitment_action: reverify
brain_confidence: 0.75
brain_review_state: approved
brain_schema_version: 3
---
# Weak promoted fact

Staging cache TTL is 60 seconds.
EOF
cat >"$pdir/review/cand-weak-promoted.md" <<'EOF'
---
type: ReviewItem
title: Challenge weak promoted
brain_project_id: proj_str
brain_review_kind: claim
brain_review_state: proposed
brain_supersedes: okf/claims/weak-promoted.md
brain_source_ref: sources/wp-challenger.md
brain_schema_version: 3
---
# Challenge weak promoted

Staging cache TTL is 300 seconds.
EOF
python3 - "$lin_core" "$pdir" <<'PY'
import json, subprocess, sys
lin_py, pdir = sys.argv[1], sys.argv[2]
out = json.loads(subprocess.check_output(
    [lin_py, "belief-check", "--project-dir", pdir, "--review", pdir + "/review/cand-weak-promoted.md", "--json"],
    text=True))
assert out["support"] == 1, out
assert out["strength"] == "weak" and out["verdict"] == "ok" and out["needed"] == 1, out
print("promoted review-record source not counted as corroboration")
PY

printf 'strength-gated-contradiction self-check passed\n'
