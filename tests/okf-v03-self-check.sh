#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
helper="$repo_root/lib/okf.py"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'okf-v03 self-check: %s\n' "$*" >&2; exit 1; }
contains() { grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"; }

# 1. Core Python unit checks for OKF v0.3 spec conformance
python3 - "$helper" "$fixture" <<'PY'
import datetime as dt
import importlib.util
import os
import sys
from pathlib import Path

spec = importlib.util.spec_from_file_location("okf", sys.argv[1])
okf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(okf)
root = Path(sys.argv[2])

# Actor convention (§7)
assert okf.valid_actor("human:ads")
assert okf.valid_actor("team:finance-fpa")
assert okf.valid_actor("process:nightly")
assert okf.valid_actor("bot:custom-ci")
assert okf.valid_actor("reference_agent/gemini-2.5-pro")
assert not okf.valid_actor("not-an-actor")

# Timestamps (§5)
assert okf.valid_timestamp("2026-06-20T22:53:05Z")
assert okf.valid_timestamp("2026-06-20T22:53:05+10:00")
assert okf.valid_timestamp("2026-06-20")
assert okf.valid_timestamp(dt.date(2026, 6, 20))
assert okf.valid_timestamp(dt.datetime(2026, 6, 20, 0, 0, tzinfo=dt.timezone.utc))
assert not okf.valid_timestamp("2026-06-20T22:53:05")  # naive datetime invalid
assert not okf.valid_timestamp(dt.datetime(2026, 6, 20, 0, 0))  # naive native invalid

# Trust tiers (§5.3): current-only for BOTH human and non-human!
t_edit = "2026-06-20T12:00:00Z"
t_before = "2026-06-19T12:00:00Z"
t_after = "2026-06-21T12:00:00Z"
assert okf.trust_tier({"generated": {"by": "agent/1", "at": t_edit}, "verified": {"by": "human:ads", "at": t_after}}) == "human-reviewed"
assert okf.trust_tier({"generated": {"by": "agent/1", "at": t_edit}, "verified": {"by": "human:ads", "at": t_before}}) == "unverified"
assert okf.trust_tier({"generated": {"by": "agent/1", "at": t_edit}, "verified": {"by": "process:ci", "at": t_before}}) == "unverified"
assert okf.trust_tier({"generated": {"by": "agent/1", "at": t_edit}, "verified": {"by": "team:finance", "at": t_after}}) == "machine-confirmed"
assert okf.trust_tier({"generated": {"by": "agent/1", "at": t_edit}, "verified": {"by": "custom:verifier", "at": t_after}}) == "machine-confirmed"
# Missing required key in verified entry is ignored (§5.2, §11.2)
assert okf.trust_tier({"verified": [{"by": "human:ads"}, {"by": "process:ci", "at": t_after}]}) == "machine-confirmed"

# Freshness (§5.5)
now = dt.datetime(2026, 6, 20, 12, 0, tzinfo=dt.timezone.utc)
assert okf.freshness({"stale_after": None}, today=now) == "unspecified"
assert okf.freshness({"stale_after": ""}, today=now) == "unspecified"
assert okf.freshness({"stale_after": "not-a-date"}, today=now) == "malformed"
assert okf.freshness({"stale_after": "2026-06-20T12:00:00Z"}, today=now) == "stale"
assert okf.freshness({"stale_after": "2026-06-20T12:00:01Z"}, today=now) == "fresh"

# Lenient consumer rules (§11.2)
assert okf._as_list("a, b") == ["a, b"]  # scalar tags MUST NOT split at commas
assert okf._is_absent(None) and okf._is_absent("") and okf._is_absent([])
assert okf.status_value({"status": ""}) == "stable"
assert okf.status_value({"status": None}) == "stable"
assert okf.status_value({"status": "experimental"}) == "experimental"

# Path resolution (§6, §6.2, §12.1)
b = root / "path-bundle"
(b / "sub").mkdir(parents=True)
(b / "refs").mkdir(parents=True)
(b / "refs" / "my note.md").write_text("---\ntype: Reference\n---\n# Ref\n", encoding="utf-8")
(b / "sub" / "local.md").write_text("---\ntype: Reference\n---\n# Local\n", encoding="utf-8")
doc = b / "sub" / "doc.md"
doc.write_text("---\ntype: Claim\n---\n# Doc\n", encoding="utf-8")

assert okf.resolve_okf_path("https://example.com/x", doc, b, okf_version="0.3")[0] == "url"
assert okf.resolve_okf_path("local.md", doc, b, okf_version="0.3") == ("bundle", b / "sub" / "local.md")
assert okf.resolve_okf_path("/refs/my%20note.md", doc, b, okf_version="0.3") == ("bundle", b / "refs" / "my note.md")
assert okf.resolve_okf_path("../../etc/passwd", doc, b, okf_version="0.3") == ("external", None)
# v0.2 fallback vs v0.3 strict
assert okf.resolve_okf_path("refs/my%20note.md", doc, b, okf_version="0.2") == ("v02-fallback", b / "refs" / "my note.md")
k03, p03 = okf.resolve_okf_path("refs/my%20note.md", doc, b, okf_version="0.3")
assert k03 == "bundle" and p03 == b / "sub" / "refs" / "my note.md" and not p03.exists()
print("python v0.3 conformance checks ok")
PY

# 2. Bundle conformance: non-concept .md skipped + warned, dot-dirs skipped, symlink escape blocked, bundle metadata + license
b="$fixture/v03-bundle"
mkdir -p "$b/claims" "$b/.hidden"
cat >"$b/index.md" <<'EOF'
---
okf_version: "0.3"
title: Test Knowledge Bundle
description: Self-describing v0.3 test bundle.
license: CC-BY-4.0
x-acme-owner: team:platform
---
# Test Knowledge Bundle

* [Claims](claims/) - Claims.
EOF
cat >"$b/log.md" <<'EOF'
# Directory Update Log

## 2026-12-22
* **Creation**: Initialized v0.3 bundle.
EOF
printf '# README\n\nNot a concept.\n' >"$b/README.md"
printf -- '---\ntitle: No type\n---\n# Also not a concept\n' >"$b/NOTES.md"
printf -- '---\ntype: [broken\n' >"$b/.hidden/ignored.md"
cat >"$b/claims/lenient.md" <<'EOF'
---
type: Claim
title: Lenient concept
status: experimental
tags: "alpha, beta"
stale_after: ""
sources:
  resource: https://example.invalid/doc
  author: "team:docs"
verified:
  - { by: "human:ads" }
  - { by: "team:docs", at: "2026-12-22T00:00:00Z" }
x-custom-ext: { nested: true }
---
# Lenient concept
EOF
outside="$fixture/outside.md"
printf 'secret outside\n' >"$outside"
ln -s "$outside" "$b/claims/escape.md"

out="$(python3 "$helper" validate-bundle "$b")"
contains "$out" 'concepts=1'
contains "$out" 'errors=0'
contains "$out" 'okf:warn path=README.md'
contains "$out" 'okf:warn path=NOTES.md'
contains "$out" 'okf:warn path=claims/escape.md'
contains "$out" 'unknown status value'
contains "$(python3 "$helper" facts "$b/claims/lenient.md")" $'experimental	machine-confirmed	unspecified'

# 3. Lifecycle: retire and move + LifecycleResolver following superseded_by
cat >"$b/claims/old.md" <<'EOF'
---
type: Claim
title: Old Claim
status: stable
---
# Old Claim
EOF
python3 "$helper" move --bundle "$b" --source "$b/claims/old.md" --dest "$b/claims/new.md" >/dev/null
contains "$(cat "$b/claims/old.md")" 'status: deprecated'
contains "$(cat "$b/claims/old.md")" 'superseded_by: /claims/new.md'
[ -f "$b/claims/new.md" ] || fail "move did not create destination"

# 4. End-to-end v0.2 -> v0.3 migration on a vault COPY:
#    migrate check (read-only), migrate stage, migrate apply --all, secrets byte-for-byte, bare path rewrite, idempotency
vault="$fixture/v02-vault"
repo="$fixture/v02-repo"
mkdir -p "$vault" "$repo"
git -C "$repo" init -q
pid="$($cli --root "$vault" project ensure "$repo" --id proj_v02 | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

# Downgrade root index.md to v0.2 with custom metadata & license to prove preservation
cat >"$pdir/okf/index.md" <<'EOF'
---
okf_version: "0.2"
title: Legacy v0.2 Vault
description: Vault before v0.3 migration.
license: MIT
x-owner-tag: keep-me
---
# Legacy v0.2 Vault

* [Project](project.md) - Project identity.
* [Claims](claims/) - Claims.
EOF

# Add a target reference at bundle root and a subdirectory concept with a v0.2 bare path
mkdir -p "$pdir/okf/references" "$pdir/okf/claims"
cat >"$pdir/okf/references/spec.md" <<'EOF'
---
type: Reference
title: Spec Reference
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_v02
brain_schema_version: 3
---
# Spec Reference
EOF
cat >"$pdir/okf/claims/bare-path-claim.md" <<'EOF'
---
type: Claim
title: Bare Path Claim
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources:
  - resource: references/spec.md
    title: Spec
brain_project_id: proj_v02
brain_schema_version: 3
---
# Bare Path Claim
EOF
# Add an owner-only secret-bearing concept to verify byte-for-byte preservation
cat >"$pdir/okf/claims/secret-claim.md" <<'EOF'
---
type: Claim
title: Owner Secret
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_v02
brain_owner_only: true
brain_sensitivity: restricted
brain_schema_version: 3
---
# Owner Secret

api_key: sk-proj-0123456789abcdef0123456789abcdef
EOF
secret_sha_before="$(shasum -a 256 "$pdir/okf/claims/secret-claim.md" | awk '{print $1}')"

# migrate check must be read-only and report okf_v02_bundles=1 bare_path_fields=1
chk_before="$($cli --root "$vault" migrate check)"
contains "$chk_before" 'okf_v02_bundles=1'
contains "$chk_before" 'bare_path_fields=1'
contains "$(cat "$pdir/okf/index.md")" 'okf_version: "0.2"'

# migrate stage on a separate copy
staged="$fixture/v02-staged"
$cli --root "$vault" migrate stage --all --output "$staged" >/dev/null
contains "$(cat "$staged/projects/$pid/okf/index.md")" 'okf_version: "0.3"'
contains "$(cat "$staged/projects/$pid/okf/index.md")" 'license: MIT'
contains "$(cat "$staged/projects/$pid/okf/index.md")" 'x-owner-tag: keep-me'
contains "$(cat "$staged/projects/$pid/okf/claims/bare-path-claim.md")" 'resource: /references/spec.md'
[ "$(shasum -a 256 "$staged/projects/$pid/okf/claims/secret-claim.md" | awk '{print $1}')" = "$secret_sha_before" ] ||
  fail "secret-bearing record was altered during staged migration"

# migrate apply --all (creates backup, cutover, strict verify)
export MEMTHENA_BACKUP_ROOT="$fixture/backups"
apply_out="$($cli --root "$vault" migrate apply --all)"
contains "$apply_out" 'migration=ok'
$cli --root "$vault" migrate verify >/dev/null
chk_after="$($cli --root "$vault" migrate check)"
contains "$chk_after" 'okf_v02_bundles=0'
contains "$chk_after" 'bare_path_fields=0'
[ "$(shasum -a 256 "$pdir/okf/claims/secret-claim.md" | awk '{print $1}')" = "$secret_sha_before" ] ||
  fail "secret-bearing record was altered during apply migration"

# Idempotency: second migrate apply --all keeps okf/ identical
okf_sha_1="$(shasum -a 256 "$pdir/okf/index.md" "$pdir/okf/claims/bare-path-claim.md" "$pdir/okf/claims/secret-claim.md" | shasum -a 256 | awk '{print $1}')"
$cli --root "$vault" migrate apply --all >/dev/null
okf_sha_2="$(shasum -a 256 "$pdir/okf/index.md" "$pdir/okf/claims/bare-path-claim.md" "$pdir/okf/claims/secret-claim.md" | shasum -a 256 | awk '{print $1}')"
[ "$okf_sha_1" = "$okf_sha_2" ] || fail "v0.2->v0.3 migration was not idempotent"

printf 'memthena OKF v0.3 self-check passed\n'
