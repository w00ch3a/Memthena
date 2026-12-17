#!/usr/bin/env bash
# 0.17 #6: one offline switch.  MEMTHENA_OFFLINE=1 turns updates off
# (network=none), keeps local model adapters on loopback, and `doctor offline`
# lists every configured network endpoint (exit 1 if one is not loopback).
# Where `unshare -rn` works, the local-model checks also run with no network.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-offline.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'offline self-check: %s\n' "$*" >&2; exit 1; }
unset MEMTHENA_UPDATE MEMTHENA_UPDATE_URL MEMTHENA_REFLECTOR MEMTHENA_EMBED MEMTHENA_EMBEDDER MEMTHENA_QUERY_EMBEDDER MEMTHENA_LOCAL_LLM_URL MEMTHENA_LOCAL_EMBED_URL MEMTHENA_LOCAL_LLM_ALLOW_HOSTS MEMTHENA_OFFLINE
real_home="$HOME" real_config="${XDG_CONFIG_HOME:-}" real_state="${XDG_STATE_HOME:-}"
export HOME="$fixture/home" XDG_CONFIG_HOME="$fixture/config" XDG_STATE_HOME="$fixture/state" MEMTHENA_CACHE_DIR="$fixture/cache"
mkdir -p "$HOME"
out="$(MEMTHENA_OFFLINE=1 "$cli" update check)"
[ "$out" = 'update=off reason=offline network=none' ] || fail "update check under offline: $out"
out="$(MEMTHENA_OFFLINE=1 "$cli" update apply --scheduled)"
printf '%s' "$out" | grep -q 'network=none' || fail "update apply under offline: $out"

# Default config: the update endpoint is remote -> exit 1.
set +e; out="$("$cli" doctor offline)"; rc=$?; set -e
[ "$rc" = 1 ] && printf '%s' "$out" | grep -q 'kind=update state=active' || fail "default config should report the update endpoint (rc=$rc): $out"
# Clean config: updates off in update.conf, local adapters on loopback -> 0.
mkdir -p "$XDG_CONFIG_HOME/llm-brain"; printf 'updates=off\n' >"$XDG_CONFIG_HOME/llm-brain/update.conf"
# Memthena's own models (the default local path) have no endpoint at all.
out="$(MEMTHENA_REFLECTOR=memthena MEMTHENA_EMBED=local "$cli" doctor offline)" || fail "Memthena models config failed: $out"
printf '%s' "$out" | grep -q '^offline=ok' && printf '%s' "$out" | grep -q 'kind=byo-reflector state=unset' || fail "Memthena models should need no endpoint: $out"
printf '%s' "$out" | grep -q '^model kind=memthena-extractor state=.* network=none' || fail "extractor not listed as a local model: $out"
out="$(MEMTHENA_REFLECTOR=openai-compatible MEMTHENA_EMBED=openai-compatible MEMTHENA_LOCAL_LLM_URL=http://127.0.0.1:11434/v1 "$cli" doctor offline)" || fail "clean config failed: $out"
printf '%s' "$out" | grep -q '^offline=ok' || fail "clean config not ok: $out"
printf '%s' "$out" | grep -q 'kind=byo-reflector state=active url=http://127.0.0.1:11434 address=loopback' || fail "reflector endpoint not listed: $out"
! printf '%s' "$out" | grep -q '^note:' || fail 'durable off switch still prints the shell-only note'
# A planted remote URL -> exit 1, even with an allow list or offline mode.
for planted in 'MEMTHENA_LOCAL_LLM_URL=http://192.0.2.7:11434/v1' 'MEMTHENA_LOCAL_EMBED_URL=http://192.0.2.8/v1' 'MEMTHENA_UPDATE_URL=https://example.invalid/m.json'; do
  set +e; out="$(env "$planted" MEMTHENA_UPDATE=1 MEMTHENA_LOCAL_LLM_ALLOW_HOSTS=192.0.2.7 "$cli" doctor offline)"; rc=$?; set -e
  case "$planted" in MEMTHENA_UPDATE_URL=*) rc_expect=0 ;; *) rc_expect=1 ;; esac  # updates are off in update.conf
  [ "$rc" = "$rc_expect" ] || fail "planted $planted: rc=$rc: $out"
done
rm "$XDG_CONFIG_HOME/llm-brain/update.conf"
set +e; out="$(MEMTHENA_UPDATE_URL=https://example.invalid/m.json "$cli" doctor offline)"; rc=$?; set -e
[ "$rc" = 1 ] && printf '%s' "$out" | grep -q 'url=https://example.invalid address=remote' || fail "planted update URL not flagged (rc=$rc): $out"
# Offline mode alone: updates off (with the shell-only note), exit 0.
out="$(MEMTHENA_OFFLINE=1 "$cli" doctor offline)" || fail "offline mode should be clean: $out"
printf '%s' "$out" | grep -q 'kind=update state=off-offline' && printf '%s' "$out" | grep -q '^note:' || fail "offline mode report: $out"
printf '%s' "$out" | grep -q 'mode=on' || fail 'mode not reported'

# No network namespace: the local-model checks still pass.
if command -v unshare >/dev/null 2>&1 && unshare -rn true 2>/dev/null; then
  for t in local-reflector-self-check quote-grounding-self-check extractor-self-check embed-chunking-self-check embed-default-self-check; do
    unshare -rn bash -c 'command -v ip >/dev/null && ip link set lo up 2>/dev/null; exec env HOME="$2" XDG_CONFIG_HOME="$3" XDG_STATE_HOME="$4" MEMTHENA_OFFLINE=1 bash "$1"' _ "$repo_root/tests/$t.sh" "$real_home" "${real_config:-$real_home/.config}" "${real_state:-$real_home/.local/state}" >"$fixture/$t.log" 2>&1 || { cat "$fixture/$t.log" >&2; fail "$t failed with no network"; }
  done
  printf 'offline: local-model checks passed under unshare -rn\n'
else
  printf 'offline: unshare -rn unavailable; skipped the no-network run\n'
fi
printf '%s\n' 'offline-self-check=ok'
