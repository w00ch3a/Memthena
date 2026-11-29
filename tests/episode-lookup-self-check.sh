#!/usr/bin/env bash
# episode://ID provenance resolves through the canonical capture path
# (episodes/YYYY-MM-DD/ID.md) without grepping every episode file; ids at a
# non-canonical path still resolve through the old scan, misses stay misses,
# and each id is scanned at most once per search.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/llm-brain"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-episode-lookup.XXXXXX")"
trap '[ -n "${KEEP:-}" ] || rm -rf "$fixture"' EXIT
fail() { printf 'episode lookup self-check: %s\n' "$*" >&2; exit 1; }

workspace="$fixture/workspace"; vault="$fixture/vault"; project_id=proj_episode_lookup_test
mkdir -p "$workspace"; git -C "$workspace" init -q
"$cli" --root "$vault" project ensure "$workspace" --id "$project_id" >/dev/null
project="$vault/projects/$project_id"
mkdir -p "$project/okf/claims" "$project/review" "$project/sources" "$project/episodes/2026-11-01" "$project/episodes/imported"

source_file() {
  local name="$1" body="$2" sha
  sha="$(printf '%s\n' "$body" | sha256sum | cut -d' ' -f1)"
  printf '%s\n' "$body" >"$project/sources/$sha-$name.md"
  printf 'sources/%s-%s.md' "$sha" "$name"
}
episode() {
  local path="$1" id="$2" src="$3"
  printf -- '---\ntype: Episode\ntitle: "Episode %s"\nbrain_project_id: %s\nbrain_episode_id: %s\nbrain_scope: project\nbrain_source_ref: "%s"\nbrain_review_state: captured\n---\nbody\n' "$id" "$project_id" "$id" "$src" >"$project/$path"
}
claim() {
  local id="$1" title="$2" provenance="$3"
  printf -- '---\ntype: Claim\ntitle: %s\nstatus: stable\nbrain_project_id: %s\nbrain_claim_id: %s\nbrain_review_state: approved\nbrain_sensitivity: internal\nbrain_source_authority: repository\nbrain_schema_version: 3\nbrain_provenance: "%s"\n---\n# %s\n\nOrchard irrigation note %s.\n' "$title" "$project_id" "$id" "$provenance" "$title" "$id" >"$project/okf/claims/$id.md"
}

src_a="$(source_file a 'orchard source a')"; src_b="$(source_file b 'orchard source b')"
id_a=episode_20261101_aaaaaaaaaaaa; id_b=episode_20261101_bbbbbbbbbbbb; id_missing=episode_20261101_cccccccccccc
episode "episodes/2026-11-01/$id_a.md" "$id_a" "$src_a"
episode "episodes/imported/legacy-copy.md" "$id_b" "$src_b"   # non-canonical path
for n in $(seq 1 120); do
  printf -- '---\ntype: Episode\nbrain_episode_id: episode_20261101_%012d\n---\ndecoy\n' "$n" >"$project/episodes/2026-11-01/episode_20261101_$(printf '%012d' "$n").md"
done
printf -- '---\ntype: Claim\ntitle: "Review a"\nbrain_candidate_id: claim_a\nbrain_sensitivity: internal\nbrain_provenance: "episode://%s"\nbrain_project_id: %s\nbrain_review_state: approved\n---\nreview\n' "$id_a" "$project_id" >"$project/review/claim_a.md"
claim canonical "Orchard canonical" "review://claim_a"
claim legacy "Orchard legacy" "episode://$id_b"
claim missing "Orchard missing" "episode://$id_missing"

real_find="$(command -v find)"
shim="$fixture/shim"; mkdir -p "$shim"
cat >"$shim/find" <<SHIM
#!/bin/bash
case "\$*" in *"/episodes "*) printf '%s\n' "\$1" >>"$fixture/find.log" ;; esac
exec "$real_find" "\$@"
SHIM
chmod +x "$shim/find"

search() {
  : >"$fixture/find.log"
  PATH="$shim:$PATH" "$cli" --root "$vault" search "$project_id" "$1" --limit 10 --explain >"$fixture/out.tsv"
}
group_of() { awk -F '\t' -v p="okf/claims/$1.md" 'NR == 1 { for (i = 1; i <= NF; i++) if ($i == "evidence_group") c = i; next } $1 == p { print $c }' "$fixture/out.tsv"; }
sha_of() { sha256sum "$project/$1" | cut -d' ' -f1; }

search "orchard canonical"
[ "$(group_of canonical)" = "$(sha_of "$src_a")" ] || fail "canonical episode did not resolve to its source: $(group_of canonical)"
search "orchard irrigation"
[ "$(group_of canonical)" = "$(sha_of "$src_a")" ] || fail "canonical episode lost in a multi-row search"
[ "$(group_of legacy)" = "$(sha_of "$src_b")" ] || fail "non-canonical episode path no longer resolves: $(group_of legacy)"
[ "$(group_of missing)" = unknown ] || fail "a missing episode resolved: $(group_of missing)"
# Only the two non-canonical ids scan, once each, though every row checks
# its provenance more than once.
scans="$(wc -l <"$fixture/find.log" | tr -d ' ')"
[ "$scans" -le 2 ] || fail "$scans episode scans for 2 non-canonical ids"
# A canonical id whose file lacks the id line is not trusted by name.
sed -i.bak "s/^brain_episode_id: $id_a\$/brain_episode_id: episode_20261101_dddddddddddd/" "$project/episodes/2026-11-01/$id_a.md"; rm -f "$project/episodes/2026-11-01/$id_a.md.bak"
search "orchard canonical"
[ "$(group_of canonical)" != "$(sha_of "$src_a")" ] || fail "an episode file was trusted by its name alone"
printf 'episode lookup self-check: ok\n'
