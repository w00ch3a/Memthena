#!/usr/bin/env bash
# rename-compat-self-check.sh: the LLM-Brain -> Memthena rename keeps every old
# entry point working. Goes in tests/ with the rename commit. Throwaway vaults only.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd -P)"
work="$(mktemp -d "${TMPDIR:-/tmp}/memthena-rename-compat.XXXXXX")"; trap 'rm -rf "$work"' EXIT
fail() { printf 'rename-compat: %s\n' "$*" >&2; exit 1; }
unset $(compgen -e | grep -E '^(MEMTHENA|LLM_BRAIN)_' || true)
export XDG_CACHE_HOME="$work/cache" XDG_STATE_HOME="$work/state" XDG_CONFIG_HOME="$work/config" HOME="$work/home"
mkdir -p "$HOME" "$work/src"; git -C "$work/src" init -q
v_new="$("$repo/bin/memthena" --version)"; v_old="$("$repo/bin/llm-brain" --version)"
[ "$v_new" = "$v_old" ] || fail "llm-brain alias reports $v_old, memthena $v_new"
grep -q '^SCRIPT_SOURCE=' "$repo/bin/memthena" || fail "bin/memthena is not the full CLI"
# One program, one file: bin/llm-brain is the alias wrapper. Release archives
# (scripts/package-ai-skill.sh) install the full CLI under both names, which is
# what 0.7-0.14 upgrade from; a checkout without dist/ fails their preflight
# either way (tests/upgrade-from-previous-self-check.sh).
[ "$(wc -l <"$repo/bin/llm-brain" | tr -d ' ')" -le 4 ] && grep -q '/memthena" "\$@"$' "$repo/bin/llm-brain" ||
  fail "bin/llm-brain must stay the 4-line wrapper that execs bin/memthena, not a copy (restore it with: git show 7768d7c:bin/llm-brain)"
# 1. the old env name alone still selects the vault
LLM_BRAIN_ROOT="$work/old" "$repo/bin/memthena" project ensure "$work/src" >/dev/null
[ -d "$work/old/projects" ] || fail "LLM_BRAIN_ROOT was not honoured"
# 2. the new name wins when both are set
LLM_BRAIN_ROOT="$work/loser" MEMTHENA_ROOT="$work/new" "$repo/bin/llm-brain" project ensure "$work/src" >/dev/null
[ -d "$work/new/projects" ] && [ ! -e "$work/loser" ] || fail "MEMTHENA_ROOT did not win over LLM_BRAIN_ROOT"
# 3. children see both names (older builds read only LLM_BRAIN_*)
probe="$work/probe.sh"; printf '#!/bin/sh\nprintf "%%s|%%s" "$MEMTHENA_PROBE" "$LLM_BRAIN_PROBE"\n' >"$probe"; chmod +x "$probe"
out="$(MEMTHENA_PROBE=x bash -c 'eval "$(awk "/^# >>> memthena-compat/{f=1;next} /^# <<< memthena-compat/{exit} f" "$1")"; "$2"' _ "$repo/bin/memthena" "$probe")"
[ "$out" = "x|x" ] || fail "MEMTHENA_* not mirrored to LLM_BRAIN_* for children (got $out)"
out="$(LLM_BRAIN_PROBE=y bash -c 'eval "$(awk "/^# >>> memthena-compat/{f=1;next} /^# <<< memthena-compat/{exit} f" "$1")"; "$2"' _ "$repo/bin/memthena" "$probe")"
[ "$out" = "y|y" ] || fail "LLM_BRAIN_* did not fill MEMTHENA_* (got $out)"
# 4. Python entry points apply the same fallback, and the lookup key has one spelling
LLM_BRAIN_PROBE=z python3 - "$repo" <<'PY' || fail "python env fallback / lookup key"
import os, sys, importlib.util
repo = sys.argv[1]
import json, subprocess
core = os.path.join(repo, "bin", "memthena-core")
def key_env(env):
    out = subprocess.check_output([core, "lookup-service", "key-env"], input=json.dumps(env), text=True)
    return [tuple(line.split("\t", 1)) for line in out.splitlines()]
a = key_env({"LLM_BRAIN_PROBE": "z", "HOME": "/h"}); b = key_env({"MEMTHENA_PROBE": "z", "HOME": "/h"})
c = key_env({"MEMTHENA_PROBE": "z", "LLM_BRAIN_PROBE": "z", "HOME": "/h"})
assert a == b == c, (a, b, c)
assert "llm-brain/service.sock" in open(os.path.join(repo, "bin", "memthena"), encoding="utf-8").read()  # on-disk names unchanged
src = open(os.path.join(repo, "core", "src", "mcp.rs")).read()
assert "Former LLM_BRAIN_* settings fill unset" in src, "mcp"
src = open(os.path.join(repo, "lib", "self_update.py")).read()
assert "Former LLM_BRAIN_* settings fill unset" in src, "self_update.py"
PY
# 5. the session hook finds the CLI under either name
grep -q 'command -v memthena' "$repo/hooks/session-start.sh" && grep -q 'command -v llm-brain' "$repo/hooks/session-start.sh" || fail "hook PATH fallback"
# 6. host ids are unchanged (separate per-user installs keep updating in place)
for f in .codex-plugin/plugin.json .claude-plugin/plugin.json gemini-extension.json; do
  python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["name"] == "llm-brain", sys.argv[1]' "$repo/$f" || fail "plugin id changed in $f"
done
grep -q '^PLUGIN_NAME = "llm-brain"' "$repo/integrations/hermes/llm-brain/__init__.py" || fail "Hermes provider id changed"
# 7. the alias works through a symlink (a launcher pointing at a checkout's bin/llm-brain)
mkdir -p "$work/links"; ln -s "$repo/bin/llm-brain" "$work/links/llm-brain"
[ "$("$work/links/llm-brain" --version)" = "$v_new" ] || fail "symlinked llm-brain alias did not reach bin/memthena"
# 8. on-disk names are unchanged: the default vault, cache and update state keep their llm-brain folders
grep -qF 'PLATFORM_DEFAULT_ROOT="${XDG_STATE_HOME:-$HOME/.local/state}/llm-brain/vault"' "$repo/bin/memthena" || fail "default vault path changed"
python3 - "$repo" <<'PY' || fail "update paths changed"
import importlib.util, os, sys
spec = importlib.util.spec_from_file_location("su", os.path.join(sys.argv[1], "lib", "self_update.py"))
su = importlib.util.module_from_spec(spec); spec.loader.exec_module(su)
assert su.state_dir().endswith("/llm-brain/update"), su.state_dir()
assert su.cache_dir().endswith("/llm-brain/update"), su.cache_dir()
assert su.install_root().endswith("/.local/lib/llm-brain"), su.install_root()
PY
# 9. MCP says memthena; Hermes looks for memthena then llm-brain on PATH
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' |
  MEMTHENA_SERVICE=0 "$repo/bin/llm-brain" mcp serve --brain "$work/new" 2>/dev/null | grep -q '"name": *"memthena"' || fail "MCP serverInfo.name is not memthena"
grep -qF 'for name in ("memthena", "llm-brain")' "$repo/integrations/hermes/llm-brain/__init__.py" || fail "Hermes PATH fallback"
# 10. a clone of the renamed repository keeps the project id of its older clones (read-only match)
for d in old-clone new-clone; do git init -q "$work/$d"; done
git -C "$work/old-clone" remote add origin https://github.com/w00ch3a/LLM-Brain.git
git -C "$work/new-clone" remote add origin git@github.com:w00ch3a/Memthena.git
id_old="$("$repo/bin/memthena" --root "$work/r7" project ensure "$work/old-clone" | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
id_new="$("$repo/bin/memthena" --root "$work/r7" project ensure "$work/new-clone" | sed -n 's/.*project_id=\([^ ]*\).*/\1/p')"
[ -n "$id_old" ] && [ "$id_old" = "$id_new" ] || fail "renamed-repo clone got a new project id ($id_old vs $id_new)"
# 11. first run of a per-user standalone install sets up both launchers and the daily job, once
fake="$work/fakebin"; mkdir -p "$fake"
printf '#!/bin/sh\nf=%q\nif [ "$1" = -l ]; then [ -f "$f" ] && cat "$f" && exit 0; exit 1; fi\nif [ "$1" = - ]; then cat >"$f"; exit 0; fi\nexit 2\n' "$work/crontab.txt" >"$fake/crontab"; chmod 0755 "$fake/crontab"
python3 "$repo/tests/fixtures/update_test_tool.py" keygen "$work/key" >/dev/null
ver="$(tr -d '[:space:]' <"$repo/VERSION")"
run() { env -u XDG_STATE_HOME -u XDG_CONFIG_HOME -u XDG_CACHE_HOME HOME="$h" PATH="$fake:$PATH" MEMTHENA_UPDATE_SCHEDULER=cron \
  MEMTHENA_UPDATE_PUBKEY="$work/key/key.pub" MEMTHENA_SERVICE=0 "$@"; }
for layout in archive flat; do
  h="$work/fr-$layout"; mkdir -p "$h"; d="$h/.local/lib/llm-brain/$ver"
  if [ "$layout" = archive ]; then
    mkdir -p "$d/bin" "$d/lib"; install -m 0755 "$repo/bin/memthena" "$d/bin/memthena"; install -m 0755 "$repo/bin/memthena" "$d/bin/llm-brain"; cli="$d/bin/memthena"
  else
    mkdir -p "$d/lib"; install -m 0755 "$repo/bin/memthena" "$d/llm-brain"; ln -s llm-brain "$d/memthena"; cli="$d/llm-brain"
  fi
  install -m 0644 "$repo"/lib/*.py "$d/lib/"; install -m 0644 "$repo/VERSION" "$repo/requirements-okf.lock" "$d/"
  rm -f "$work/crontab.txt"
  run "$cli" --root "$h/vault" project ensure "$work/src" >/dev/null || fail "$layout: first command failed"
  [ -L "$h/.local/bin/memthena" ] && [ -L "$h/.local/bin/llm-brain" ] || fail "$layout: first run did not create both launchers"
  [ "$(run "$h/.local/bin/llm-brain" --version)" = "$ver" ] || fail "$layout: llm-brain launcher broken"
  grep -q '# memthena-update$' "$work/crontab.txt" 2>/dev/null || fail "$layout: first run did not install the daily job"
  [ -e "$h/.local/state/llm-brain/update/first-run-$ver" ] || fail "$layout: no first-run marker"
  rm -f "$work/crontab.txt"
  run "$h/.local/bin/memthena" --root "$h/vault" project ensure "$work/src" >/dev/null
  [ ! -e "$work/crontab.txt" ] || fail "$layout: first run repeated after the marker"
done
# a launcher that is a real file is never replaced, and a git checkout never schedules anything
h="$work/fr-archive"; rm -f "$h/.local/state/llm-brain/update/first-run-$ver" "$h/.local/bin/llm-brain"; printf 'mine\n' >"$h/.local/bin/llm-brain"
run "$h/.local/lib/llm-brain/$ver/bin/memthena" --root "$h/vault" project ensure "$work/src" >/dev/null
[ "$(cat "$h/.local/bin/llm-brain")" = mine ] || fail "first run replaced a non-symlink launcher"
h="$work/fr-checkout"; mkdir -p "$h"; rm -f "$work/crontab.txt"
run "$repo/bin/memthena" --root "$h/vault" project ensure "$work/src" >/dev/null
[ ! -e "$h/.local/bin/memthena" ] && [ ! -e "$work/crontab.txt" ] && [ ! -e "$h/.local/state/llm-brain/update" ] || fail "a git checkout ran the first-run step"
printf 'rename-compat self-check passed\n'
