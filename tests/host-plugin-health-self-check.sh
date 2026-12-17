#!/usr/bin/env bash
# doctor (and doctor health --hosts auto) flags a missing or stale host plugin.
# Every check uses a fake HOME. The scan is read-only: no writes, no host CLIs,
# no network.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-host-plugin.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'host-plugin-health-self-check: %s\n' "$*" >&2; exit 1; }
export MEMTHENA_CACHE_DIR="$fixture/cache"
unset HERMES_HOME CODEX_HOME LLM_BRAIN_GEMINI_ROOT MEMTHENA_GEMINI_ROOT
# Keep the operator's Python user site and hash-locked OKF runtime visible
# after HOME is pointed at a fixture (PyYAML lives under the real user site;
# resolve_okf_runtime looks under ${XDG_DATA_HOME:-$HOME/.local/share}).
real_home="${HOME}"
export PYTHONUSERBASE="${PYTHONUSERBASE:-$real_home/.local}"
export XDG_DATA_HOME="${XDG_DATA_HOME:-$real_home/.local/share}"

version="$(tr -d '[:space:]' <"$repo_root/VERSION")"
[ -n "$version" ] || fail 'VERSION is empty'

# Stubs: if the scan shells out to a host CLI or the network, these fire.
bin="$fixture/bin"
mkdir -p "$bin"
for name in hermes codex claude gemini curl wget nc ssh; do
  printf '#!/bin/sh\nprintf "called %s\\n" "$0" >>"%s/network-or-cli"\nexit 1\n' "$name" "$fixture" >"$bin/$name"
  chmod +x "$bin/$name"
done
export PATH="$bin:$PATH"

# A clean disposable vault. doctor must stay green when HOME has no hosts.
vault="$fixture/vault"
mkdir -p "$fixture/ws"
export HOME="$fixture/empty-home"
mkdir -p "$HOME"
"$cli" --root "$vault" project ensure "$fixture/ws" --id proj_host >/dev/null
doctor() { HOME="$HOME" HERMES_HOME="${HERMES_HOME-}" "$cli" --root "$vault" doctor --no-audit-replay "$@" ; }

snapshot() { find "$1" -type f -exec sha256sum {} + | sort; }

before_vault="$(snapshot "$vault")"
before_home="$(snapshot "$HOME")"
out="$(doctor 2>"$fixture/err" || true)"
grep -Fq 'doctor=ok' <<<"$out" || fail "clean HOME should be doctor=ok: $out $(cat "$fixture/err")"
! grep -Eiq 'missing-host-plugin|stale-host-plugin|missing-memory-provider|no memthena|older than' "$fixture/err" || fail "empty HOME produced a host warning: $(cat "$fixture/err")"
[ ! -e "$fixture/network-or-cli" ] || fail "scan invoked a host CLI or network tool: $(cat "$fixture/network-or-cli")"
[ "$(snapshot "$vault")" = "$before_vault" ] || fail 'doctor wrote to the vault'
[ "$(snapshot "$HOME")" = "$before_home" ] || fail 'doctor wrote to HOME'

# ---- Hermes present, no plugin and no memory provider.
home="$fixture/home-hermes-missing"
export HOME="$home"
mkdir -p "$HOME/.hermes"
printf 'model: test\n' >"$HOME/.hermes/config.yaml"
before_home="$(snapshot "$HOME")"
set +e
out="$(doctor 2>"$fixture/err")"
rc=$?
set -e
[ "$rc" = 0 ] && grep -Fq 'doctor=ok' <<<"$out" || fail "missing plugin should warn, not fail doctor (rc=$rc): $out $(cat "$fixture/err")"
grep -Fq 'Hermes is installed but has no Memthena plugin' "$fixture/err" || fail "missing Hermes plugin not flagged: $(cat "$fixture/err")"
grep -Fq 'memory.provider is unset' "$fixture/err" || fail "missing Hermes provider not flagged: $(cat "$fixture/err")"
[ "$(snapshot "$HOME")" = "$before_home" ] || fail 'doctor wrote under a Hermes home'
[ ! -e "$fixture/network-or-cli" ] || fail "Hermes scan invoked a CLI: $(cat "$fixture/network-or-cli")"

h="$(HOME="$HOME" "$cli" --root "$vault" health proj_host --hosts auto 2>"$fixture/health.err")"
grep -Fq 'missing-host-plugin' <<<"$h" || fail "health --hosts auto missing plugin: $h"
grep -Fq 'missing-memory-provider' <<<"$h" || fail "health --hosts auto missing provider: $h"
score="$(sed -n 's/^health_score=//p' <<<"$h")"
[ -n "$score" ] && [ "$score" -lt 100 ] || fail "health score not lowered: $h"
none="$(HOME="$HOME" "$cli" --root "$vault" health proj_host --hosts none 2>/dev/null)"
! grep -Fq 'missing-host-plugin' <<<"$none" || fail "health --hosts none still scored a host plugin: $none"
grep -Fq 'health_score=100' <<<"$none" || fail "health --hosts none should stay 100 on a clean vault: $none"
# Advisory stderr still mentions the missing plugin when health runs.
grep -Fq 'Hermes is installed but has no Memthena' "$fixture/health.err" || fail "health did not warn on stderr: $(cat "$fixture/health.err")"

# ---- Hermes plugin present but older than VERSION; provider set.
home="$fixture/home-hermes-stale"
export HOME="$home"
mkdir -p "$HOME/.hermes/plugins/llm-brain" "$HOME/.hermes/profiles/work"
printf 'memory:\n  provider: llm-brain\nplugins:\n  enabled:\n    - llm-brain\n' >"$HOME/.hermes/config.yaml"
printf 'name: memthena\nversion: 0.1.0\n' >"$HOME/.hermes/plugins/llm-brain/plugin.yaml"
# Profile has no provider and does not enable the plugin.
printf 'model: work\nplugins:\n  enabled:\n    - something-else\n' >"$HOME/.hermes/profiles/work/config.yaml"
set +e
out="$(doctor 2>"$fixture/err")"
rc=$?
set -e
[ "$rc" = 0 ] || fail "stale plugin failed doctor: $out $(cat "$fixture/err")"
grep -Fq "Hermes plugin version 0.1.0 is older than $version" "$fixture/err" || fail "stale Hermes version not flagged: $(cat "$fixture/err")"
! grep -Fq 'Hermes is installed but has no Memthena' "$fixture/err" || fail 'installed stale plugin treated as missing'
grep -Fq "Hermes profile 'work': memory.provider is unset" "$fixture/err" || fail "profile provider not flagged: $(cat "$fixture/err")"
grep -Fq "Hermes profile 'work': plugins.enabled does not include" "$fixture/err" || fail "profile enabled list not flagged: $(cat "$fixture/err")"
# Root config is correctly set: no root provider warning.
! grep -Fq 'Hermes: memory.provider is unset' "$fixture/err" || fail "root provider falsely flagged: $(cat "$fixture/err")"

# HERMES_HOME wins over ~/.hermes and can be clean.
export HERMES_HOME="$fixture/alt-hermes"
mkdir -p "$HERMES_HOME/plugins/llm-brain"
printf 'memory:\n  provider: llm-brain\nplugins:\n  enabled:\n    - llm-brain\n' >"$HERMES_HOME/config.yaml"
printf 'name: memthena\nversion: %s\n' "$version" >"$HERMES_HOME/plugins/llm-brain/plugin.yaml"
out="$(doctor 2>"$fixture/err")"
! grep -Eiq 'older than|has no memthena|memory.provider is unset|plugins.enabled does not include' "$fixture/err" || fail "HERMES_HOME current plugin still warned: $(cat "$fixture/err")"
unset HERMES_HOME

# Current version + memthena names are accepted.
home="$fixture/home-hermes-ok"
export HOME="$home"
mkdir -p "$HOME/.hermes/plugins/memthena"
printf 'memory:\n  provider: memthena\nplugins:\n  enabled:\n    - memthena\n' >"$HOME/.hermes/config.yaml"
printf 'name: memthena\nversion: %s\n' "$version" >"$HOME/.hermes/plugins/memthena/plugin.yaml"
out="$(doctor 2>"$fixture/err")"
! grep -Eiq 'older than|has no memthena|memory.provider is' "$fixture/err" || fail "current memthena plugin warned: $(cat "$fixture/err")"

# A comment banner inside the plugins: block (even at column 0) does not end it.
home="$fixture/home-hermes-banner"
export HOME="$home"
mkdir -p "$HOME/.hermes/plugins/llm-brain"
printf 'memory:\n  provider: llm-brain\nplugins:\n  # keep this list short\n# ===== Model Configuration =====\n  enabled:\n    # ours\n    - llm-brain\nmodel: test\n' >"$HOME/.hermes/config.yaml"
printf 'name: memthena\nversion: %s\n' "$version" >"$HOME/.hermes/plugins/llm-brain/plugin.yaml"
out="$(doctor 2>"$fixture/err")"
! grep -Fq 'plugins.enabled does not include' "$fixture/err" || fail "comment banner inside plugins: hid llm-brain: $(cat "$fixture/err")"

# ---- Codex, Claude Code, Gemini CLI: present without a plugin, then current.
export HOME="$fixture/home-others-missing"
mkdir -p "$HOME/.codex/plugins" "$HOME/.claude" "$HOME/.gemini/extensions"
printf 'model = "test"\n' >"$HOME/.codex/config.toml"
printf '{}\n' >"$HOME/.claude/settings.json"
printf '{}\n' >"$HOME/.gemini/settings.json"
out="$(doctor 2>"$fixture/err")"
grep -Fq 'Codex is installed but has no Memthena plugin' "$fixture/err" || fail "missing Codex plugin: $(cat "$fixture/err")"
grep -Fq 'Claude Code is installed but has no Memthena plugin' "$fixture/err" || fail "missing Claude plugin: $(cat "$fixture/err")"
grep -Fq 'Gemini CLI is installed but has no Memthena plugin' "$fixture/err" || fail "missing Gemini plugin: $(cat "$fixture/err")"

export HOME="$fixture/home-others-ok"
mkdir -p \
  "$HOME/.codex/plugins/cache/personal/llm-brain/$version/.codex-plugin" \
  "$HOME/.claude/plugins/llm-brain/.claude-plugin" \
  "$HOME/.gemini/extensions/llm-brain"
printf 'model = "test"\n' >"$HOME/.codex/config.toml"
printf '{}\n' >"$HOME/.claude/settings.json"
printf '{}\n' >"$HOME/.gemini/settings.json"
printf '{"name":"llm-brain","version":"%s"}\n' "$version" >"$HOME/.codex/plugins/cache/personal/llm-brain/$version/.codex-plugin/plugin.json"
printf '{"name":"llm-brain","version":"%s"}\n' "$version" >"$HOME/.claude/plugins/llm-brain/.claude-plugin/plugin.json"
printf '{"name":"llm-brain","version":"%s"}\n' "$version" >"$HOME/.gemini/extensions/llm-brain/gemini-extension.json"
before_home="$(snapshot "$HOME")"
out="$(doctor 2>"$fixture/err")"
! grep -Eiq 'older than|has no Memthena plugin' "$fixture/err" || fail "current host plugins still warned: $(cat "$fixture/err")"
[ "$(snapshot "$HOME")" = "$before_home" ] || fail 'doctor wrote under a populated host home'
[ ! -e "$fixture/network-or-cli" ] || fail "plugin scan invoked a CLI or network tool: $(cat "$fixture/network-or-cli")"

# Stale Codex plugin (CODEX_HOME) and stale Gemini extension.
export HOME="$fixture/home-empty2"
mkdir -p "$HOME"
export CODEX_HOME="$fixture/codex-stale"
mkdir -p "$CODEX_HOME/plugins/llm-brain/.codex-plugin"
printf 'model = "test"\n' >"$CODEX_HOME/config.toml"
printf '{"name":"llm-brain","version":"0.9.0"}\n' >"$CODEX_HOME/plugins/llm-brain/.codex-plugin/plugin.json"
export MEMTHENA_GEMINI_ROOT="$fixture/gemini-stale"
mkdir -p "$MEMTHENA_GEMINI_ROOT"
printf '{"name":"llm-brain","version":"0.8.0"}\n' >"$MEMTHENA_GEMINI_ROOT/gemini-extension.json"
out="$(doctor 2>"$fixture/err")"
grep -Fq "Codex plugin version 0.9.0 is older than $version" "$fixture/err" || fail "stale Codex via CODEX_HOME: $(cat "$fixture/err")"
grep -Fq "Gemini CLI extension version 0.8.0 is older than $version" "$fixture/err" || fail "stale Gemini via MEMTHENA_GEMINI_ROOT: $(cat "$fixture/err")"
unset CODEX_HOME MEMTHENA_GEMINI_ROOT

# A cache-only ~/.hermes (no config, plugins, profiles or memories) is not a host.
export HOME="$fixture/home-thin-hermes"
mkdir -p "$HOME/.hermes/cache" "$HOME/.hermes/logs"
printf 'soul\n' >"$HOME/.hermes/SOUL.md"
out="$(doctor 2>"$fixture/err")"
! grep -Eiq 'Hermes is installed|memory.provider' "$fixture/err" || fail "cache-only .hermes treated as an install: $(cat "$fixture/err")"

[ ! -e "$fixture/network-or-cli" ] || fail "scan invoked a host CLI or network tool: $(cat "$fixture/network-or-cli")"

printf 'host-plugin-health-self-check=ok\n'
