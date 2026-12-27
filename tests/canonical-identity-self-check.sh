#!/usr/bin/env bash
# Case and path spelling must not alias an owner-only or revoked record.
# A variant is the same record only when the filesystem says it is the same
# file. A missing or different file stays a different identity, and a failed
# lookup stays hidden.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
core="$repo_root/bin/memthena-core"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-canonical-identity.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'canonical-identity self-check: %s\n' "$*" >&2; exit 1; }
. "$(dirname "${BASH_SOURCE[0]}")/lib/self-check-helpers.sh"

python3 - "$repo_root/lib" "$fixture" <<'PY' || exit 1
import os, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import core_yaml as vault_path

root = Path(sys.argv[2]) / "unit"
claims = root / "sources"
claims.mkdir(parents=True)
owner = claims / "OwnerOnly.md"
owner.write_text("owner-only\n", encoding="utf-8")
public = claims / "Public.md"
public.write_text("public\n", encoding="utf-8")

canonical = vault_path.vault_rel(root, owner)
assert canonical == "sources/OwnerOnly.md", canonical
for variant in (
    claims / "." / "OwnerOnly.md",
    Path(str(claims) + "//OwnerOnly.md"),
):
    assert vault_path.vault_rel(root, variant) == canonical, variant
    assert vault_path.vault_same(owner, variant), variant

link = root / "owner-link.md"
link.symlink_to(owner)
assert vault_path.vault_same(owner, link), "symlink must name the same file"
assert vault_path.vault_rel(root, link) == canonical

swapped = claims / "owneronly.md"
if swapped.exists() and os.path.samefile(owner, swapped):
    assert vault_path.vault_rel(root, swapped) == canonical
    assert vault_path.vault_same(owner, swapped)
else:
    # Case-sensitive volume: the other spelling is a different path, not an alias.
    assert not vault_path.vault_same(owner, swapped)
    if not swapped.exists():
        swapped.write_text("public twin\n", encoding="utf-8")
        assert vault_path.vault_rel(root, swapped) == "sources/owneronly.md"
        assert not vault_path.vault_same(owner, swapped)
print("vault_path identity ok")
PY

vault="$fixture/vault"
ws="$fixture/ws"
mkdir -p "$ws"
project_id="proj_ident"
b project ensure "$ws" --id "$project_id" >/dev/null
claims="$vault/projects/$project_id/okf/claims"
mkdir -p "$claims"

write_claim() { # file title body extra...
  local file="$1" title="$2" body="$3"
  shift 3
  {
    printf '%s\n' '---' 'type: Claim' "title: \"$title\"" 'status: stable' \
      'generated: {by: "human:test", at: "2026-09-01T00:00:00Z"}' \
      'sources: [{resource: "fixture"}]' "brain_project_id: $project_id" \
      "brain_claim_id: ${file%.md}" 'brain_review_state: approved' \
      'brain_source_authority: human-directive' 'brain_sensitivity: internal' \
      'brain_schema_version: 3'
    while [ $# -gt 0 ]; do printf '%s\n' "$1"; shift; done
    printf '%s\n' '---' "# $title" '' "$body"
  } >"$claims/$file"
}

write_claim OwnerOnly.md 'Owner safe' 'The owner safe code is WALNUT-441.' 'brain_owner_only: true'
write_claim Revoked.md 'Revoked latch' 'The revoked latch code is CEDAR-882.'
write_claim Public.md 'Public ferry' 'The public ferry leaves at noon.'

visible() { # path principal
  printf '%s\t0\t-\t-\t%s\n' "$2" "$1" | "$core" visible-serve | tr -d '\n'
}

owner_path="$claims/OwnerOnly.md"
[ "$(visible "$owner_path" alice)" = 0 ] || fail "owner-only record visible to alice"
[ "$(visible "$owner_path" bob)" = 0 ] || fail "owner-only record visible to bob"
for variant in \
  "$claims/./OwnerOnly.md" \
  "$claims//OwnerOnly.md"
do
  [ "$(visible "$variant" alice)" = 0 ] || fail "spelling variant disclosed owner-only record: $variant"
done
ln -s "$owner_path" "$fixture/owner-alias.md"
# A symlink outside the claim name is still the same bytes; visibility reads the file.
[ "$(visible "$fixture/owner-alias.md" alice)" = 0 ] || fail "symlink disclosed owner-only record"

swapped="$claims/owneronly.md"
if [ -e "$swapped" ] && [ "$owner_path" -ef "$swapped" ]; then
  [ "$(visible "$swapped" alice)" = 0 ] || fail "case variant disclosed owner-only record"
  python3 - "$repo_root/lib" "$vault/projects/$project_id" "$owner_path" "$swapped" <<'PY' || exit 1
import sys
sys.path.insert(0, sys.argv[1])
import core_yaml as vault_path
root, left, right = sys.argv[2:]
assert vault_path.vault_rel(root, left) == vault_path.vault_rel(root, right)
PY
else
  write_claim owneronly.md 'Public twin' 'The public twin is ordinary.'
  [ "$(visible "$swapped" alice)" = 1 ] || fail "distinct case twin was hidden as the owner-only record"
  [ "$(visible "$owner_path" alice)" = 0 ] || fail "owner-only record became visible after the twin was written"
fi

# Revoke Revoked.md, then every spelling of that record must stay out of search.
token="$(b retract "$project_id" Revoked --preview --reason identity | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
[ -n "$token" ] || fail "retract preview did not return a token"
b retract "$project_id" Revoked --confirm "$token" --reason identity >/dev/null
search="$(MEMTHENA_EMBED=0 b search "$project_id" 'revoked latch code' --principal alice --strategy lexical)"
grep -Fq CEDAR-882 <<<"$search" && fail "revoked record still searchable: $search"
grep -Fq Revoked.md <<<"$search" && fail "revoked path still listed: $search"

revoked="$claims/Revoked.md"
tomb="$vault/projects/$project_id/okf/retractions/Revoked.md"
[ -f "$tomb" ] || fail "retraction tombstone missing"
# The tombstone is the revocation identity. A case spelling of that name is
# the same tombstone only when the filesystem says so; it must not revive
# the record, and it must not hide the unrelated public record.
tomb_variant="$vault/projects/$project_id/okf/retractions/revoked.md"
if [ -e "$tomb_variant" ] && [ "$tomb" -ef "$tomb_variant" ]; then
  python3 - "$repo_root/lib" "$tomb" "$tomb_variant" <<'PY' || exit 1
import sys
sys.path.insert(0, sys.argv[1])
import core_yaml as vault_path
assert vault_path.vault_same(sys.argv[2], sys.argv[3])
PY
fi
public_search="$(MEMTHENA_EMBED=0 b search "$project_id" 'public ferry' --principal alice --strategy lexical)"
grep -Fq 'Public.md' <<<"$public_search" || fail "public record disappeared after an unrelated revocation: $public_search"
grep -Fq CEDAR-882 <<<"$public_search" && fail "revoked text leaked into a public search"
variant_search="$(MEMTHENA_EMBED=0 b search "$project_id" 'revoked latch code' --principal alice --strategy lexical)"
grep -Fq CEDAR-882 <<<"$variant_search" && fail "revoked text returned after retraction: $variant_search"
[ -f "$revoked" ] || fail "full retraction removed the raw record; the tombstone is the revocation identity"

printf 'canonical-identity self-check passed\n'
