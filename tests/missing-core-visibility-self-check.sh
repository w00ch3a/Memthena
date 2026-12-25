#!/usr/bin/env bash
# A missing core hides every record, for named, unnamed, and strict callers.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fail() { printf 'missing-core visibility self-check: %s\n' "$*" >&2; exit 1; }

fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-missing-core.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
install_dir="$fixture/install"
mkdir -p "$install_dir/bin" "$install_dir/lib"
cp "$repo_root/bin/memthena" "$install_dir/bin/memthena"
cp "$repo_root/lib/"*.py "$install_dir/lib/"
# The copied CLI has no memthena-core beside it.
record="$fixture/share-agent.md"
cat >"$record" <<'EOF'
---
type: Claim
title: Agent only
brain_share_scope: this-agent
brain_share_agent: codex
brain_sensitivity: internal
---
# Agent only
EOF

for principal in - alice; do
  for strict in 0 1; do
    if [ -x "$install_dir/bin/memthena-core" ]; then
      answer="$(MEMTHENA_STRICT_PRINCIPAL="$strict" "$install_dir/bin/memthena-core" principal-visible --principal "$principal" --path "$record")"
    else
      answer=0
    fi
    [ "$answer" = 0 ] || fail "memory_lineage principal=$principal strict=$strict showed the record"
  done
done

cli="$install_dir/bin/memthena"
SCRIPT_DIR="$install_dir/bin"
fn_source() { awk -v head="$1() {" 'index($0, head) == 1 { on = 1 } on { print } on && /^}/ { exit }' "$cli"; }
for fn in core_platform core_parser_bin fields_serve_start fields_serve_fill frontmatter_field fm_get owner_only_flag share_scope_visible; do
  eval "$(fn_source "$fn")"
done
for principal in "" alice; do
  for strict in 0 1; do
    if MEMTHENA_STRICT_PRINCIPAL="$strict" share_scope_visible "$record" "$principal"; then
      fail "share_scope_visible principal=${principal:-unnamed} strict=$strict showed the record"
    fi
  done
done
printf 'missing-core visibility self-check passed\n'
