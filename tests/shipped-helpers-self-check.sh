#!/usr/bin/env bash
# Every lib/*.py helper must ship: in both package archives, through
# `upgrade repair-standalone`, and every helper the CLI names must exist.
# A probe helper added only to a scratch copy proves the lists are derived
# from lib/*.py rather than hand-kept (lookup_service.py, memthena_s1.py and
# host_plugin_health.py were each missed by a hand-kept list once).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-shipped-helpers.XXXXXX")"
fixture="$(cd "$fixture" && pwd -P)"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'shipped-helpers-self-check: %s\n' "$1" >&2; exit 1; }

# 1. Every helper file the CLI refers to is one the release ships.
for helper in $(grep -oE '(sibling_helper |lib/)[a-z_0-9]+\.py' "$repo_root/bin/memthena" | sed -E 's/^(sibling_helper |lib\/)//' | sort -u); do
  [ -f "$repo_root/lib/$helper" ] || fail "bin/memthena names lib/$helper, which is not in lib/"
done

# 2. A scratch copy of the repo with an extra probe helper.
copy="$fixture/repo"
mkdir -p "$copy"
(cd "$repo_root" && tar --exclude=./.git --exclude=./dist --exclude='__pycache__' -cf - .) | (cd "$copy" && tar -xf -)
printf '"""probe helper for shipped-helpers-self-check"""\n' >"$copy/lib/zz_probe_helper.py"
version="$(tr -d '[:space:]' <"$copy/VERSION")"
bash "$copy/scripts/package-ai-skill.sh" >"$fixture/package.log" 2>&1 || { cat "$fixture/package.log" >&2; fail 'packaging the scratch copy failed'; }

extract="$fixture/extract"
mkdir -p "$extract/plugin" "$extract/standalone"
tar -xzf "$copy/dist/llm-brain-${version}-plugin.tar.gz" -C "$extract/plugin"
tar -xzf "$copy/dist/llm-brain-${version}-standalone.tar.gz" -C "$extract/standalone"
for helper in "$copy"/lib/*.py; do
  helper="$(basename "$helper")"
  [ -f "$extract/plugin/llm-brain/skills/llm-brain/scripts/$helper" ] || fail "plugin archive lacks $helper"
  [ -f "$extract/standalone/llm-brain/lib/$helper" ] || fail "standalone archive lacks lib/$helper"
done

# 3. repair-standalone restores every helper (incl. the probe) into an
#    installed standalone tree that only has lib/okf.py.
home="$fixture/home"
install_root="$home/.local/lib/llm-brain"
target="$install_root/$version"
mkdir -p "$target/lib" "$fixture/vault"
install -m 0755 "$copy/bin/memthena" "$target/llm-brain"
install -m 0644 "$copy/lib/okf.py" "$target/lib/okf.py"
install -m 0644 "$copy/VERSION" "$copy/requirements-okf.lock" "$target/"
run() { env -u MEMTHENA_ROOT HOME="$home" XDG_CACHE_HOME="$fixture/cache" MEMTHENA_STANDALONE_ROOT="$install_root" MEMTHENA_UPDATE=0 "$@"; }
repair="$(run "$target/llm-brain" --root "$fixture/vault" upgrade repair-standalone --source "$copy")" || fail "repair-standalone failed: $repair"
for helper in "$copy"/lib/*.py; do
  helper="$(basename "$helper")"
  cmp -s "$copy/lib/$helper" "$target/lib/$helper" || fail "repair-standalone did not restore lib/$helper"
done
grep -Fq 'lib/zz_probe_helper.py' <<<"$repair" || fail "repair did not report the probe helper: $repair"
[ -x "$target/memthena-core" ] || fail "repair-standalone did not install memthena-core"
grep -Fq 'already-complete' <<<"$(run "$target/llm-brain" --root "$fixture/vault" upgrade repair-standalone --source "$copy")" || fail 'repair-standalone is not idempotent'

printf 'shipped-helpers-self-check: ok helpers=%s\n' "$(ls "$repo_root"/lib/*.py | wc -l | tr -d ' ')"
