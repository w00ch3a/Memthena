#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
helper="$repo_root/lib/okf.py"
core="$repo_root/bin/memthena-core"
[ -x "$core" ] || core="$repo_root/core/target/release/memthena-core"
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

out="$("$core" validate-bundle "$b")"
contains "$out" 'concepts=1'
contains "$out" 'errors=0'
contains "$out" 'okf:warn path=README.md'
contains "$out" 'okf:warn path=NOTES.md'
contains "$out" 'okf:warn path=claims/escape.md'
contains "$out" 'unknown status value'
contains "$("$core" facts "$b/claims/lenient.md")" $'experimental	machine-confirmed	unspecified'

# 3. Lifecycle: retire and move + LifecycleResolver following superseded_by
cat >"$b/claims/old.md" <<'EOF'
---
type: Claim
title: Old Claim
status: stable
---
# Old Claim
EOF
"$core" move --bundle "$b" --source "$b/claims/old.md" --dest "$b/claims/new.md" >/dev/null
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


# 5. Belle review regressions (PR1): malformed stale_after is not fresh;
#    unknown status stays out of current knowledge even when review is approved;
#    legacy computations/*.md with no type still migrate as Attested Computation.
reg="$fixture/regress"
reg_repo="$fixture/regress-repo"
mkdir -p "$reg" "$reg_repo"
git -C "$reg_repo" init -q
reg_pid="$($cli --root "$reg" project ensure "$reg_repo" --id proj_regress | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
reg_dir="$reg/projects/$reg_pid"
mkdir -p "$reg_dir/okf/claims"
cat >"$reg_dir/okf/claims/malformed-stale.md" <<'EOF'
---
type: Claim
title: Malformed stale marker
status: stable
stale_after: not-a-date
generated: {by: "human:ads", at: "2026-12-20T00:00:00Z"}
brain_review_state: approved
---
# Malformed stale marker

This record has an unparseable stale_after.
EOF
cat >"$reg_dir/okf/claims/unknown-approved.md" <<'EOF'
---
type: Claim
title: Unknown status approved
status: experimental
generated: {by: "human:ads", at: "2026-12-20T00:00:00Z"}
brain_review_state: approved
---
# Unknown status approved

This record has an unknown status.
EOF
cat >"$reg_dir/okf/claims/fresh-ok.md" <<'EOF'
---
type: Claim
title: Fresh stable claim
status: stable
generated: {by: "human:ads", at: "2026-12-20T00:00:00Z"}
brain_review_state: approved
---
# Fresh stable claim

This record is current.
EOF
brief_out="$($cli --root "$reg" brief "$reg_pid" --max-bytes 20000)"
contains "$brief_out" 'Fresh stable claim'
grep -Fq 'Malformed stale marker' <<<"$brief_out" && fail "brief treated malformed stale_after as fresh"
grep -Fq 'Unknown status approved' <<<"$brief_out" && fail "brief included unknown status with approved review"
contains "$brief_out" 'stale record(s) omitted'
search_out="$($cli --root "$reg" search "$reg_pid" 'Unknown status approved')"
grep -Fq 'okf/claims/unknown-approved.md' <<<"$search_out" && fail "search included unknown status with approved review"
contains "$search_out" 'okf/claims/fresh-ok.md'
hist_out="$($cli --root "$reg" search "$reg_pid" 'Unknown status approved' --historical)"
contains "$hist_out" 'okf/claims/unknown-approved.md'
pack_line="$($cli --root "$reg" pack build "$reg_pid" --task 'Unknown status approved malformed stale')"
pack_file="${pack_line#*file=}"
pack_file="${pack_file%% bytes=*}"
[ -f "$pack_file" ] || fail "pack file missing: $pack_line"
grep -Fq '### Unknown status approved' "$pack_file" && fail "pack included unknown status with approved review"
grep -Fq '### Fresh stable claim' "$pack_file" || fail "pack dropped the fresh stable claim"
set +e
doctor_out="$("$cli" --root "$reg" doctor 2>&1)"
set -e
contains "$doctor_out" 'malformed canonical memory'

comp="$fixture/computations-bundle"
mkdir -p "$comp/computations" "$comp/references"
printf '%s\n' '---' 'okf_version: "0.2"' 'title: Legacy' '---' '# Legacy' >"$comp/index.md"
printf '%s\n' '---' 'title: Revenue computation' 'runtime: python' 'attester:' '  resource: checks/revenue.py' '---' '# Revenue computation' '' '# Computation' '' 'print(1)' >"$comp/computations/revenue.md"
printf '%s\n' '---' 'title: Spec reference' '---' '# Spec reference' >"$comp/references/spec.md"
"$core" migrate-bundle "$comp" --project-id proj_comp --title Legacy --actor human:ads --at 2026-12-22T00:00:00Z >/dev/null
contains "$(cat "$comp/computations/revenue.md")" 'type: Attested Computation'
contains "$(cat "$comp/references/spec.md")" 'type: Reference'


# 6. Alexis red-team regressions: symlink writes stay inside the bundle,
#    owner-only secrets stay byte-identical, move stubs keep scope.
esc="$fixture/escape"
out="$fixture/escape-outside"
mkdir -p "$esc/claims" "$out"
printf 'ORIGINAL OUTSIDE\n' >"$out/log-target.md"
printf 'TMP TARGET\n' >"$out/tmp-target.md"
printf '%s\n' '---' 'okf_version: "0.2"' 'title: Legacy' '---' '# Legacy' >"$esc/index.md"
printf '%s\n' '---' 'type: Project' 'title: P' '---' '# P' >"$esc/project.md"
ln -s "$out/log-target.md" "$esc/log.md"
printf '%s\n' '---' 'type: Claim' 'title: C1' 'timestamp: 2026-01-01' '---' '# C1' >"$esc/claims/c1.md"
ln -s "$out/tmp-target.md" "$esc/claims/.c1.md.tmp"
if "$core" migrate-bundle "$esc" --project-id proj_x --title P --actor human:ads --at 2026-12-22T00:00:00Z >/dev/null 2>&1; then
  fail "migrate followed a log.md symlink"
fi
[ "$(cat "$out/log-target.md")" = 'ORIGINAL OUTSIDE' ] || fail "log symlink target was overwritten"
[ "$(cat "$out/tmp-target.md")" = 'TMP TARGET' ] || fail "predictable temp symlink target was overwritten"

secb="$fixture/secret-v02"
mkdir -p "$secb/claims"
printf '%s\n' '---' 'okf_version: "0.2"' 'title: Legacy' '---' '# Legacy' >"$secb/index.md"
printf '%s\n' '---' 'type: Project' 'title: P' 'status: stable' '---' '# P' >"$secb/project.md"
printf '%s\n' '# Directory Update Log' '' '## 2026-12-01' '* old' >"$secb/log.md"
cat >"$secb/claims/secret.md" <<'EOF'
---
title: Owner Secret
type: Claim
brain_owner_only: true
brain_schema_version: 2
# keep this comment
timestamp: 2026-01-02
---
# Owner Secret

api_key: sk-proj-0123456789abcdef0123456789abcdef
EOF
chmod 600 "$secb/claims/secret.md"
secret_before="$(shasum -a 256 "$secb/claims/secret.md" | awk '{print $1}')"
"$core" migrate-bundle "$secb" --project-id proj_x --title P --actor human:ads --at 2026-12-22T00:00:00Z >/dev/null
[ "$(shasum -a 256 "$secb/claims/secret.md" | awk '{print $1}')" = "$secret_before" ] || fail "owner-only secret was rewritten during migration"
[ "$(python3 -c 'import os,stat,sys; print(oct(stat.S_IMODE(os.stat(sys.argv[1]).st_mode))[2:])' "$secb/claims/secret.md")" = 600 ] || fail "owner-only secret mode changed"

moveb="$fixture/move-scope"
mkdir -p "$moveb/claims"
cat >"$moveb/claims/private.md" <<'EOF'
---
type: Claim
title: Private title
status: stable
brain_owner_only: true
brain_sensitivity: restricted
brain_principal: owner
---
# Private
EOF
"$core" move --bundle "$moveb" --source "$moveb/claims/private.md" --dest "$moveb/claims/moved.md" >/dev/null
contains "$(cat "$moveb/claims/private.md")" 'brain_owner_only: true'
contains "$(cat "$moveb/claims/private.md")" 'brain_sensitivity: restricted'
contains "$(cat "$moveb/claims/private.md")" 'brain_principal: owner'

# 7. Alexis residual regressions: move stubs keep every scoping key and stay
#    owner-only when only the body was secret; move refuses symlinks before
#    creating the destination; migrate reads brain_owner_only like owner_only_flag.
res="$fixture/residual"
mkdir -p "$res"
python3 - "$helper" "$res" <<'PY'
import importlib.util
import os
import subprocess
import sys
from pathlib import Path

spec = importlib.util.spec_from_file_location("okf", sys.argv[1])
okf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(okf)
base = Path(sys.argv[2])
helper = sys.argv[1]


def fail(msg):
    print(f"residual regression failed: {msg}", file=sys.stderr)
    sys.exit(1)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def move(bundle, src, dst):
    return subprocess.run(
        [sys.executable, helper, "move", "--bundle", str(bundle), "--source", str(src), "--dest", str(dst)],
        capture_output=True, text=True,
    )


def visible(path, principal):
    raw = path.read_text(encoding="utf-8")
    meta, _ = okf.split_frontmatter_text(raw)

    def field(name):
        if name == "brain_sensitivity":
            return meta.get("brain_sensitivity", meta.get("sensitivity"))
        return meta.get(name)

    return okf.disclosed(field, principal, secret=okf.secret_bearing(raw), strict=True)


FAKE = "sk-proj-0123456789abcdef0123456789abcdef"

# A1: body-only secret, no brain_owner_only -> stub becomes owner-only.
b = base / "a1"
src = b / "claims/sec.md"
write(src, f"---\ntype: Claim\ntitle: Notes\nstatus: stable\n---\n# Notes\n\napi_key: {FAKE}\n")
assert okf.secret_bearing(src.read_text())
if move(b, src, b / "claims/sec-new.md").returncode != 0:
    fail("A1 move failed")
stub = src.read_text()
meta, _ = okf.split_frontmatter_text(stub)
if not okf.owner_only_flag(meta.get("brain_owner_only")):
    fail("A1 stub of body-only secret record is not owner-only")
if FAKE in stub:
    fail("A1 stub copied secret text")
if visible(src, "other-user"):
    fail("A1 stub disclosed to another principal")

# A1b: explicit brain_owner_only false on a secret record is overridden on the stub.
b = base / "a1b"
src = b / "claims/sec.md"
write(src, f"---\ntype: Claim\ntitle: Notes\nstatus: stable\nbrain_owner_only: false\n---\n# Notes\n\napi_key: {FAKE}\n")
if move(b, src, b / "claims/sec-new.md").returncode != 0:
    fail("A1b move failed")
if visible(src, "other-user"):
    fail("A1b stub disclosed to another principal")

# A1c: title itself carries a secret pattern; stub must still not be visible to others.
b = base / "a1c"
src = b / "claims/sec.md"
write(src, "---\ntype: Claim\ntitle: 'token: abcdefghijklmnopqrstuvwxyz'\nstatus: stable\n---\n# x\n")
if not okf.secret_bearing(src.read_text()):
    fail("A1c fixture title is not detected as secret-bearing")
if move(b, src, b / "claims/sec-new.md").returncode != 0:
    fail("A1c move failed")
if visible(src, "other-user"):
    fail("A1c stub with secret in title disclosed to another principal")

# A2: legacy sensitivity alias copied.
b = base / "a2"
src = b / "claims/p.md"
write(src, "---\ntype: Claim\ntitle: Legacy\nstatus: stable\nsensitivity: private\n---\n# Legacy\n")
if move(b, src, b / "claims/p-new.md").returncode != 0:
    fail("A2 move failed")
meta, _ = okf.split_frontmatter_text(src.read_text())
if meta.get("sensitivity") != "private":
    fail("A2 legacy sensitivity dropped from stub")
if visible(src, "other-user"):
    fail("A2 stub disclosed to another principal")

# A3: brain_origin copied.
b = base / "a3"
src = b / "claims/g.md"
write(src, "---\ntype: Claim\ntitle: Mail\nstatus: stable\nbrain_origin: gmail\n---\n# Mail\n")
if move(b, src, b / "claims/g-new.md").returncode != 0:
    fail("A3 move failed")
meta, _ = okf.split_frontmatter_text(src.read_text())
if not okf.workspace_origin(meta.get("brain_origin")):
    fail("A3 brain_origin dropped from stub")

# A4: share owner / agent copied, so the legitimate owner/agent is not locked out.
os.environ["MEMTHENA_AGENT_IDENTITY"] = "kira"
for scope, extra in (("this-owner", "brain_share_owner: ads\n"), ("this-agent", "brain_share_owner: ads\nbrain_share_agent: kira\n")):
    b = base / f"a4-{scope}"
    src = b / "claims/s.md"
    write(src, f"---\ntype: Claim\ntitle: Shared\nstatus: stable\nbrain_share_scope: {scope}\n{extra}---\n# Shared\n")
    if not visible(src, "ads"):
        fail(f"A4 fixture {scope} not visible to owner before move")
    if move(b, src, b / "claims/s-new.md").returncode != 0:
        fail(f"A4 move failed for {scope}")
    if not visible(src, "ads"):
        fail(f"A4 stub locked out owner for {scope}")
    if visible(src, "other-user"):
        fail(f"A4 stub disclosed to another principal for {scope}")

# B1: symlink source pointing inside the bundle is refused before dest creation.
b = base / "b1"
write(b / "claims/real.md", "---\ntype: Claim\ntitle: Real\nstatus: stable\n---\n# Real\n")
(b / "claims/link.md").symlink_to("real.md")
r = move(b, b / "claims/link.md", b / "archive/deep/copy.md")
if r.returncode == 0 or "symlink" not in r.stderr:
    fail("B1 symlink source was not refused")
if (b / "archive").exists():
    fail("B1 failed move created destination path")
if not (b / "claims/link.md").is_symlink():
    fail("B1 symlink source was replaced")

# B2: dangling symlink destination is refused and left alone.
b = base / "b2"
write(b / "claims/real.md", "---\ntype: Claim\ntitle: Real\nstatus: stable\n---\n# Real\n")
before = (b / "claims/real.md").read_bytes()
(b / "claims/dangling.md").symlink_to(b / "claims/missing.md")
r = move(b, b / "claims/real.md", b / "claims/dangling.md")
if r.returncode == 0 or "symlink" not in r.stderr:
    fail("B2 symlink destination was not refused")
if not (b / "claims/dangling.md").is_symlink() or (b / "claims/missing.md").exists():
    fail("B2 symlink destination was replaced or followed")
if (b / "claims/real.md").read_bytes() != before:
    fail("B2 source changed after refused move")

# C: migrate treats brain_owner_only "' true '" as owner-only (shared helper).
b = base / "c"
write(b / "index.md", '---\nokf_version: "0.2"\ntitle: Legacy\n---\n# Legacy\n')
write(b / "project.md", "---\ntype: Project\ntitle: P\n---\n# P\n")
write(b / "log.md", "# Directory Update Log\n\n## 2026-12-01\n* old\n")
q = b / "claims/quoted.md"
write(q, "---\ntitle: Quoted\ntype: Claim\nbrain_owner_only: \"' true '\"\nbrain_schema_version: 2\ntimestamp: 2026-01-02\n---\n# Quoted\n")
assert okf.owner_only_flag("' true '")
q_before = q.read_bytes()
r = subprocess.run([sys.executable, helper, "migrate-bundle", str(b), "--project-id", "proj_x", "--title", "P",
                    "--actor", "human:ads", "--at", "2026-12-22T00:00:00Z"], capture_output=True, text=True)
if r.returncode != 0:
    fail("C migrate-bundle failed")
if q.read_bytes() != q_before:
    fail("C owner-only record with quoted spaced true was rewritten")
print("residual regressions ok")
PY


# Regression: status casing/whitespace normalised consistently across brief, search, and pack
cased_root="$fixture/cased-status-vault"
mkdir -p "$cased_root/src"
MEMTHENA_EMBED=0 "$cli" --root "$cased_root/vault" project ensure "$cased_root/src" --id demo >/dev/null
mkdir -p "$cased_root/vault/projects/demo/okf/decisions"
cat >"$cased_root/vault/projects/demo/okf/decisions/cased-status.md" <<'EOF'
---
type: Decision
title: Cased status approved
status: " Stable "
brain_review_state: approved
brain_schema_version: 3
---
Cased status body token_cased_status_ok.
EOF
MEMTHENA_EMBED=0 "$cli" --root "$cased_root/vault" brief demo | grep -Fq "Cased status approved" || fail "brief missed cased Stable status"
MEMTHENA_EMBED=0 "$cli" --root "$cased_root/vault" search demo "token_cased_status_ok" | grep -Fq "Cased status approved" || fail "search missed cased Stable status"
pack_out="$(MEMTHENA_EMBED=0 "$cli" --root "$cased_root/vault" pack build demo --task "token_cased_status_ok")"
pack_path="${pack_out##* }"
grep -Fq "Cased status approved" "$cased_root/vault/projects/demo/context-packs/"*.md || fail "pack missed cased Stable status ($pack_out / $pack_path)"

# Regression: migrate_log preserves preamble and continuation lines; add-verification refuses symlinks & preserves 0600
python3 - "$helper" "$fixture" <<'PY'
import importlib.util, os, pathlib, stat, subprocess, sys
spec = importlib.util.spec_from_file_location("okf", sys.argv[1])
okf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(okf)
base = pathlib.Path(sys.argv[2]) / "low-regressions"
base.mkdir(parents=True, exist_ok=True)
lp = base / "log.md"
lp.write_text("# Directory Update Log\n\nIntro note kept as preamble.\n\n## 2026-12-20\n\n* Entry one\n  continuation line\n", encoding="utf-8")
core = pathlib.Path(sys.argv[1]).resolve().parent.parent / "bin" / "memthena-core"
if not core.is_file():
    core = pathlib.Path(sys.argv[1]).resolve().parent.parent / "core" / "target" / "release" / "memthena-core"
migrated = subprocess.run([str(core), "migrate-log", "--file", str(lp), "--date", "2026-12-22"], capture_output=True, text=True)
assert migrated.returncode == 0, migrated.stderr
out = lp.read_text(encoding="utf-8")
assert out.index("Intro note kept as preamble.") < out.index("## 2026-12-20"), out
assert "\n  continuation line\n" in out, out
assert "* continuation line" not in out, out

rec = base / "sec.md"
rec.write_text("---\ntype: Claim\ntitle: Sec\nstatus: stable\n---\nBody\n", encoding="utf-8")
os.chmod(rec, 0o600)
r = subprocess.run([sys.executable, sys.argv[1], "add-verification", "--file", str(rec), "--by", "human:ads", "--at", "2026-12-22T00:00:00Z"], capture_output=True, text=True)
assert r.returncode == 0, r.stderr
assert stat.S_IMODE(rec.stat().st_mode) == 0o600, oct(rec.stat().st_mode)
sym = base / "sym.md"
sym.symlink_to(rec)
r2 = subprocess.run([sys.executable, sys.argv[1], "add-verification", "--file", str(sym), "--by", "human:ads", "--at", "2026-12-22T00:00:00Z"], capture_output=True, text=True)
assert r2.returncode != 0, "add-verification should refuse symlink"
PY

# A moved owner-only record written to a new path must stay 0600 (mkstemp parity).
modeb="$fixture/move-mode"
mkdir -p "$modeb/claims"
cat >"$modeb/claims/private.md" <<'EOF'
---
type: Claim
title: Private title
status: stable
brain_owner_only: true
---
# Private
EOF
chmod 600 "$modeb/claims/private.md"
( umask 022; "$core" move --bundle "$modeb" --source "$modeb/claims/private.md" --dest "$modeb/claims/moved.md" >/dev/null )
[ "$(python3 -c 'import os,stat,sys; print(oct(stat.S_IMODE(os.stat(sys.argv[1]).st_mode))[2:])' "$modeb/claims/moved.md")" = 600 ] || fail "moved owner-only record is not 0600"
[ "$(python3 -c 'import os,stat,sys; print(oct(stat.S_IMODE(os.stat(sys.argv[1]).st_mode))[2:])' "$modeb/claims/private.md")" = 600 ] || fail "retired owner-only stub is not 0600"

printf 'memthena OKF v0.3 self-check passed\n'
