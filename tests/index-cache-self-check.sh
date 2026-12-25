#!/usr/bin/env bash
# Derived indexes live in the user's cache, never in the vault. An index an
# older release left in the vault is still read until the cache has one, and
# `doctor --remove-vault-indexes` moves it out (with --dry-run and an undo).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
# Physical path: macOS TMPDIR ends in "/" and sits under the /var symlink, and
# the plugin (Python) normalises both, so string comparisons need one spelling.
fixture="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-index-cache.XXXXXX")" && pwd -P)"
trap 'if "$cli" service stop >/dev/null; then :; fi; [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'index-cache self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_CACHE_DIR="$fixture/cache" MEMTHENA_BACKUP_ROOT="$fixture/backups"
export MEMTHENA_SERVICE_SOCKET="$fixture/.svc/service.sock" MEMTHENA_SERVICE_CACHE="$fixture/.svc/cache"

vault="$fixture/vault"; workspace="$fixture/workspace"; pid="proj_ixcache"
mkdir -p "$workspace"
"$cli" --root "$vault" project ensure "$workspace" --id "$pid" >/dev/null
pdir="$vault/projects/$pid"
b() { (cd "$workspace" && "$cli" --root "$vault" "$@"); }
mkdir -p "$pdir/okf/claims"
cat >"$pdir/okf/claims/kiln.md" <<CLAIM
---
type: Claim
title: "Kiln firing schedule"
status: stable
generated: {by: "human:test", at: "2026-10-01T00:00:00Z"}
sources: [{resource: "self-check fixture"}]
brain_project_id: $pid
brain_claim_id: kiln
brain_review_state: approved
brain_source_authority: human-directive
brain_sensitivity: internal
brain_schema_version: 3
---
# Kiln firing schedule

The kiln fires on Thursdays at cone six.
CLAIM

# 1. Building writes the cache only: no indexes/ folder, no audit row.
audit_before="$(cat "$pdir/audit.v2.tsv" 2>/dev/null || true)"
b index build "$pid" >/dev/null
[ ! -e "$pdir/indexes" ] || fail 'index build wrote an indexes/ folder into the vault'
[ "$(cat "$pdir/audit.v2.tsv" 2>/dev/null || true)" = "$audit_before" ] || fail 'index build appended to the vault audit'
ix="$(b index path "$pid")"
case "$ix" in "$MEMTHENA_CACHE_DIR"/*) ;; *) fail "index path is not in the cache: $ix" ;; esac
[ -f "$ix/current" ] && [ -f "$ix/documents.tsv" ] || fail 'cache index missing after build'
[ "$(stat -c '%a' "$ix" 2>/dev/null || stat -f '%Lp' "$ix")" = 700 ] || fail 'cache index folder is not owner-only'
grep -Fq 'okf/claims/kiln.md' <<<"$(b search "$pid" 'kiln thursdays')" || fail 'search missed the record'
grep -Fq 'index_health=current' <<<"$(b index status "$pid")" || fail 'index status did not see the cache index'

# 2. The same brain through MEMTHENA_ROOT finds the same cache.
[ "$(cd "$workspace" && MEMTHENA_ROOT="$vault" "$cli" index path "$pid")" = "$ix" ] || fail 'MEMTHENA_ROOT and --root disagree on the cache'
# The Hermes plugin derives the same folder.
py_ix="$(python3 - "$repo_root/integrations/hermes/llm-brain/__init__.py" "$vault" "$pid" <<'PY'
import ast, os, sys
from pathlib import Path
tree = ast.parse(Path(sys.argv[1]).read_text(encoding="utf-8"))
fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "_index_parent")
ns = {"Path": Path, "os": os}
exec(compile(ast.Module(body=[fn], type_ignores=[]), "plugin", "exec"), ns)
print(ns["_index_parent"](Path(sys.argv[2]), sys.argv[3]) / "indexes")
PY
)"
[ "$py_ix" = "$ix" ] || fail "Hermes plugin derives another index folder: $py_ix"

# 3. An index an older release left in the vault is still read.
cp -R "$ix" "$pdir/indexes"
rm -rf "$MEMTHENA_CACHE_DIR"
grep -Fq 'okf/claims/kiln.md' <<<"$(b search "$pid" 'kiln thursdays')" || fail 'search broke with only an in-vault index'
status="$(b index status "$pid")"
grep -Fq 'graph_index=current' <<<"$status" || fail "old in-vault index not read: $status"
legacy_hash="$(find "$pdir/indexes" -type f -exec sha256sum {} + | sort | sha256sum)"
b index build "$pid" >/dev/null
[ "$(find "$pdir/indexes" -type f -exec sha256sum {} + | sort | sha256sum)" = "$legacy_hash" ] || fail 'index build wrote into the old in-vault index'

# 4. doctor names it, --dry-run only lists, removal moves it out, undo restores.
doctor_err="$("$cli" doctor --no-audit-replay "$vault" 2>&1 >/dev/null || true)"
grep -Fq 'old in-vault index' <<<"$doctor_err" || fail "doctor did not mention the old in-vault index: $doctor_err"
dry="$("$cli" doctor --remove-vault-indexes --dry-run "$vault")"
grep -Fq "vault_index=found project_id=$pid" <<<"$dry" || fail "dry run did not list the project: $dry"
grep -Fq 'vault_indexes=dry-run found=1' <<<"$dry" || fail "dry run summary: $dry"
[ -d "$pdir/indexes" ] || fail 'dry run removed the index'
removed="$("$cli" doctor --remove-vault-indexes "$vault")"
grep -Fq "vault_index=moved project_id=$pid" <<<"$removed" || fail "removal: $removed"
[ ! -e "$pdir/indexes" ] || fail 'in-vault index still present after removal'
grep -Fq 'vault-index-removed' "$pdir/audit.v2.tsv" || fail 'removal not audited'
stamp="$(sed -n 's/.*stamp=\([^ ]*\).*/\1/p' <<<"$removed")"
[ -n "$stamp" ] && [ -d "$MEMTHENA_BACKUP_ROOT/vault-indexes/$stamp/$pid/indexes" ] || fail 'backup missing'
grep -Fq 'okf/claims/kiln.md' <<<"$(b search "$pid" 'kiln thursdays')" || fail 'search broke after removal'
restored="$("$cli" doctor --restore-vault-indexes "$stamp" "$vault")"
grep -Fq "vault_index=restored project_id=$pid" <<<"$restored" || fail "restore: $restored"
[ "$(find "$pdir/indexes" -type f -exec sha256sum {} + | sort | sha256sum)" = "$legacy_hash" ] || fail 'restore changed the index files'
[ "$("$cli" doctor --remove-vault-indexes "$vault" | tail -n 1 | cut -d' ' -f1)" = 'vault_indexes=removed' ] || fail 'second removal failed'
[ "$("$cli" doctor --remove-vault-indexes "$vault")" = 'vault_indexes=none' ] || fail 'removal is not idempotent'

printf 'index-cache-self-check=ok\n'
