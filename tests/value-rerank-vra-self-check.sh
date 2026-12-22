#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
sig_py="$repo_root/lib/memory_signals.py"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'value-rerank-vra self-check: %s\n' "$*" >&2; exit 1; }

vault="$fixture/vault"
work="$fixture/work"
mkdir -p "$vault" "$work"
git -C "$work" init -q
pid="$($cli --root "$vault" project ensure "$work" --id proj_vam | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
pdir="$vault/projects/$pid"

# Two records with close lexical relevance; B will get strong positive trajectory utility, A gets negative
cat >"$pdir/okf/claims/guide-a.md" <<'EOF'
---
type: Claim
title: Deploy guide alpha
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_vam
brain_review_state: approved
brain_schema_version: 3
---
# Deploy guide alpha

Deploy guide alpha checklist deploy checklist.
EOF
cat >"$pdir/okf/claims/guide-b.md" <<'EOF'
---
type: Claim
title: Deploy guide beta
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
brain_project_id: proj_vam
brain_review_state: approved
brain_schema_version: 3
---
# Deploy guide beta

Deploy guide beta checklist.
EOF

ranked="$fixture/ranked.tsv"
printf 'okf/claims/guide-a.md\t1.000000\tClaim\tcurrent\tstable\tunverified\n' >"$ranked"
printf 'okf/claims/guide-b.md\t0.920000\tClaim\tcurrent\tstable\tunverified\n' >>"$ranked"

# 1. Zero feedback -> VRA unreliable -> strictly neutral (exact byte-for-byte identity)
out_empty="$(python3 "$sig_py" value-rerank --project-dir "$pdir" --ranked "$ranked")"
[ "$out_empty" = "$(cat "$ranked")" ] || fail "VRA was not neutral with zero feedback"

# 2. Only 3 feedback files (< min_samples=5) -> VRA unreliable -> strictly neutral
mkdir -p "$pdir/feedback" "$pdir/context-packs"
for i in 1 2 3; do
  cat >"$pdir/context-packs/pack-$i.md" <<EOF
---
type: ContextPack
---

Expansion: <code>okf/claims/guide-b.md</code>
EOF
  cat >"$pdir/feedback/fb-$i.md" <<EOF
---
type: RetrievalFeedback
brain_project_id: proj_vam
brain_pack_ref: context-packs/pack-$i.md
brain_usefulness: useful
brain_recorded_at: "2026-12-20T0$i:00:00Z"
brain_schema_version: 3
---
EOF
done
out_low="$(python3 "$sig_py" value-rerank --project-dir "$pdir" --ranked "$ranked")"
[ "$out_low" = "$(cat "$ranked")" ] || fail "VRA was not neutral below min_samples=5"

# 3. Add 3 more feedback files (total 6 >= 5 across 6 distinct packs): guide-b useful, guide-a not-useful -> VRA reliable -> guide-b promoted above guide-a!
for i in 4 5 6; do
  cat >"$pdir/context-packs/pack-$i.md" <<EOF
---
type: ContextPack
---

Expansion: <code>okf/claims/guide-b.md</code>
EOF
  cat >"$pdir/feedback/fb-$i.md" <<EOF
---
type: RetrievalFeedback
brain_project_id: proj_vam
brain_pack_ref: context-packs/pack-$i.md
brain_usefulness: useful
brain_recorded_at: "2026-12-20T0$i:00:00Z"
brain_schema_version: 3
---
EOF
done
for i in 1 2 3 4 5; do
  cat >"$pdir/context-packs/pack-a-$i.md" <<EOF
---
type: ContextPack
---

Expansion: <code>okf/claims/guide-a.md</code>
EOF
  cat >"$pdir/feedback/fb-a-$i.md" <<EOF
---
type: RetrievalFeedback
brain_project_id: proj_vam
brain_pack_ref: context-packs/pack-a-$i.md
brain_usefulness: not-useful
brain_recorded_at: "2026-12-20T1$i:00:00Z"
brain_schema_version: 3
---
EOF
done

out_rel="$(python3 "$sig_py" value-rerank --project-dir "$pdir" --ranked "$ranked")"
top="$(printf '%s\n' "$out_rel" | head -n 1 | cut -f1)"
[ "$top" = "okf/claims/guide-b.md" ] || fail "VRA did not promote proven high-utility guide-b: $out_rel"

# 4. End-to-end CLI search with MEMTHENA_VALUE_RERANK=1 vs 0
MEMTHENA_EMBED=0 $cli --root "$vault" index build "$pid" >/dev/null
s_off="$(MEMTHENA_EMBED=0 MEMTHENA_VALUE_RERANK=0 $cli --root "$vault" search "$pid" "deploy guide checklist")"
s_on="$(MEMTHENA_EMBED=0 MEMTHENA_VALUE_RERANK=1 $cli --root "$vault" search "$pid" "deploy guide checklist")"
[ -n "$s_off" ] && [ -n "$s_on" ] || fail "empty search output"

printf 'value-rerank-vra self-check passed\n'

# 5. The distinct-pack threshold counts packs, not feedback files: six feedback
#    files that all rate one pack are one pack, so VRA stays neutral.
rp_vault="$fixture/repeat-vault"; mkdir -p "$rp_vault/feedback" "$rp_vault/context-packs" "$rp_vault/okf/claims"
for g in a b; do
  printf -- '---\ntype: Claim\ntitle: Deploy guide %s\nstatus: stable\nbrain_review_state: approved\nbrain_schema_version: 3\n---\n# Deploy guide %s\n\nDeploy guide %s checklist.\n' "$g" "$g" "$g" >"$rp_vault/okf/claims/guide-$g.md"
  u=useful; [ "$g" = a ] && u=not-useful
  printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$g" >"$rp_vault/context-packs/pack-$g.md"
  for i in 1 2 3 4 5 6; do
    printf -- '---\ntype: RetrievalFeedback\nbrain_pack_ref: context-packs/pack-%s.md\nbrain_usefulness: %s\nbrain_schema_version: 3\n---\n' "$g" "$u" >"$rp_vault/feedback/fb-$g-$i.md"
  done
done
out_repeat="$(python3 "$sig_py" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$out_repeat" = "$(cat "$ranked")" ] || fail "repeated feedback on one pack passed the distinct-pack threshold: $out_repeat"
# Same packs named with a ./ prefix are still the same packs.
for x in "$rp_vault"/feedback/fb-*-{1,2,3}.md; do sed -i 's#brain_pack_ref: context-packs/#brain_pack_ref: ./context-packs/#' "$x"; done
out_repeat="$(python3 "$sig_py" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$out_repeat" = "$(cat "$ranked")" ] || fail "./ prefix made one pack count as two: $out_repeat"
# Other spellings of the same path (doubled slash, /./ segment, trailing slash)
# are still the same pack.
sp_i=0
for x in "$rp_vault"/feedback/fb-*.md; do
  case $((sp_i % 3)) in
    0) sp='context-packs//' ;;
    1) sp='context-packs/./' ;;
    2) sp='./context-packs/' ;;
  esac
  sed -i "s#^brain_pack_ref: .*context-packs/\(.*\)\$#brain_pack_ref: $sp\1#" "$x"
  sp_i=$((sp_i + 1))
done
sed -i 's#^brain_pack_ref: \(.*pack-b\.md\)$#brain_pack_ref: \1/#' "$rp_vault"/feedback/fb-b-2.md
out_repeat="$(python3 "$sig_py" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$out_repeat" = "$(cat "$ranked")" ] || fail "other spellings (//, /./, trailing slash) made one pack count as several: $out_repeat"
# Six distinct packs spelled with redundant separators still count as six.
for g in a b; do
  for i in 1 2 3 4 5 6; do
    printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$g" >"$rp_vault/context-packs/pack-$g-$i.md"
    printf -- '---\ntype: RetrievalFeedback\nbrain_pack_ref: context-packs//pack-%s-%s.md\nbrain_usefulness: %s\nbrain_schema_version: 3\n---\n' "$g" "$i" "$([ "$g" = a ] && echo not-useful || echo useful)" >"$rp_vault/feedback/fb-$g-$i.md"
  done
done
out_distinct="$(python3 "$sig_py" value-rerank --project-dir "$rp_vault" --ranked "$ranked")"
[ "$(printf '%s\n' "$out_distinct" | head -n 1 | cut -f1)" = "okf/claims/guide-b.md" ] || fail "six distinct packs with // spelling did not pass the distinct-pack threshold: $out_distinct"

# 6. Non-numeric MEMTHENA_VRA_MIN_SAMPLES: CLI search exits 0, prints no stderr
#    noise, and falls back to 5 like Python (reranks here, where 5 is met).
vr_vault="$fixture/cli-vault"; vr_work="$fixture/cli-work"
mkdir -p "$vr_vault" "$vr_work"; git -C "$vr_work" init -q
vr_pid="$($cli --root "$vr_vault" project ensure "$vr_work" --id proj_vam_cli | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
vr_dir="$vr_vault/projects/$vr_pid"; mkdir -p "$vr_dir/feedback" "$vr_dir/context-packs"
for g in a b; do
  printf -- '---\ntype: Claim\ntitle: Deploy guide %s\nstatus: stable\nbrain_project_id: %s\nbrain_review_state: approved\nbrain_schema_version: 3\n---\n# Deploy guide %s\n\nDeploy guide %s checklist.\n' "$g" "$vr_pid" "$g" "$g" >"$vr_dir/okf/claims/guide-$g.md"
  u=useful; [ "$g" = a ] && u=not-useful
  for i in 1 2 3 4 5; do
    printf -- '---\ntype: ContextPack\n---\n\nExpansion: <code>okf/claims/guide-%s.md</code>\n' "$g" >"$vr_dir/context-packs/pack-$g-$i.md"
    printf -- '---\ntype: RetrievalFeedback\nbrain_pack_ref: context-packs/pack-%s-%s.md\nbrain_usefulness: %s\nbrain_schema_version: 3\n---\n' "$g" "$i" "$u" >"$vr_dir/feedback/fb-$g-$i.md"
  done
done
MEMTHENA_EMBED=0 "$cli" --root "$vr_vault" index build "$vr_pid" >/dev/null
vr_off="$(MEMTHENA_EMBED=0 MEMTHENA_VALUE_RERANK=0 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist")"
vr_default="$(MEMTHENA_EMBED=0 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist")"
[ "$vr_default" != "$vr_off" ] || fail "fixture: default VRA should rerank with 5 samples across 5 packs"
for bad in abc 5x ''; do
  vr_bad="$(MEMTHENA_EMBED=0 MEMTHENA_VRA_MIN_SAMPLES="$bad" "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist" 2>"$fixture/vr.err")" || fail "search failed with MEMTHENA_VRA_MIN_SAMPLES='$bad'"
  [ ! -s "$fixture/vr.err" ] || fail "MEMTHENA_VRA_MIN_SAMPLES='$bad' wrote stderr: $(cat "$fixture/vr.err")"
  [ "$vr_bad" = "$vr_default" ] || fail "MEMTHENA_VRA_MIN_SAMPLES='$bad' did not fall back to 5"
done
vr_octal="$(MEMTHENA_EMBED=0 MEMTHENA_VRA_MIN_SAMPLES=08 "$cli" --root "$vr_vault" search "$vr_pid" "deploy guide checklist" 2>"$fixture/vr.err")" || fail "search failed with MEMTHENA_VRA_MIN_SAMPLES=08"
[ ! -s "$fixture/vr.err" ] || fail "MEMTHENA_VRA_MIN_SAMPLES=08 wrote stderr: $(cat "$fixture/vr.err")"
[ "$vr_octal" = "$vr_off" ] || fail "MEMTHENA_VRA_MIN_SAMPLES=08 was not read as 8"

printf 'value-rerank-vra self-check passed (extended)\n'
