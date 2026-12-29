# Shared setup for tests/source-aware-revocation-self-check.sh (sections 1-8)
# and tests/source-aware-revocation-packs-self-check.sh (sections 9-16) and tests/source-aware-revocation-principal-self-check.sh (sections 17-22).
# Sourced, not run.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d)"
# Own TMPDIR so the helper-lifecycle checks (section 22) only count this
# test's memthena-pv* dirs, not those of other tests running in parallel.
TMPDIR="$(mktemp -d "$fixture/tmp.XXXXXX")"
export TMPDIR
trap 'rm -rf "$fixture"' EXIT

fail() { printf 'source-aware-revocation self-check: %s\n' "$*" >&2; exit 1; }
contains() { grep -Fq -- "$2" <<<"$1" || fail "expected: $2 (got: $1)"; }
not_contains() { ! grep -Fq -- "$2" <<<"$1" || fail "unexpected: $2"; }

lin_core="$repo_root/bin/memthena-core"
[ -x "$lin_core" ] || lin_core="$repo_root/core/target/debug/memthena-core"
export MEMTHENA_CORE="$lin_core"
sha() { shasum -a 256 "$1" | awk '{print $1}'; }

ax_setup() { # fresh vault; sets ax_vault ax_pdir
  ax_vault="$(mktemp -d "$fixture/ax.XXXXXX")"
  local ax_work; ax_work="$(mktemp -d "$fixture/axw.XXXXXX")"
  git -C "$ax_work" init -q
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" project ensure "$ax_work" --id proj_ax >/dev/null
  ax_pdir="$ax_vault/projects/proj_ax"
  mkdir -p "$ax_pdir/sources" "$ax_pdir/context-packs" "$ax_pdir/projections"
  printf 'TLS 1.3 required.\n' >"$ax_pdir/sources/a.md"
  printf 'TLS 1.3 confirmed.\n' >"$ax_pdir/sources/b.md"
}
ax_claim() { # id extra-frontmatter
  cat >"$ax_pdir/okf/claims/$1.md" <<EOF
---
type: Claim
title: Claim $1
status: stable
generated: {by: "llm-brain/0.18.0", at: "2026-12-20T00:00:00Z"}
sources:
  - id: src-a
    resource: sources/a.md
    title: Source A
  - id: src-b
    resource: sources/b.md
    title: Source B
brain_project_id: proj_ax
$2
brain_source_ref: sources/a.md
brain_corroborating_sources: "sources/b.md"
brain_review_state: approved
brain_schema_version: 3
---
# Claim $1

Production ingress requires TLS 1.3.[^src-a][^src-b]

[^src-a]: Source A
[^src-b]: Source B
EOF
}
ax_retract() { # id source [extra args]; prints preview and confirm output
  local id="$1" src="$2"; shift 2
  local prev tok
  set +e
  prev="$(MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$id" --source "$src" --preview --reason x "$@" 2>&1)"
  set -e
  printf '%s\n' "$prev"
  tok="$(printf '%s\n' "$prev" | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1)"
  [ -n "$tok" ] || return 0
  set +e
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$id" --source "$src" --confirm "$tok" --reason x "$@" 2>&1
  set -e
}

px_tok() { # id source [extra args]
  MEMTHENA_EMBED=0 $cli --root "$ax_vault" retract proj_ax "$1" --source "$2" --preview --reason x "${@:3}" 2>&1 | sed -n 's/.*token=\([^ ]*\).*/\1/p' | head -n 1
}
