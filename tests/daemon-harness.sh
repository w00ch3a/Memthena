# Shared isolation for tests that start the lookup service or another daemon.
# Source this file, then call daemon_harness_init. The test's cleanup function
# still runs, and HOME, XDG directories, cache and socket stay inside one
# private folder that is removed on EXIT, HUP, INT and TERM.

daemon_harness_init() {
  local base
  base="$(mktemp -d "${TMPDIR:-/tmp}/memthena-daemon.XXXXXX")"
  chmod 700 "$base"
  export MEMTHENA_DAEMON_HOME="$base"
  export HOME="$base/home"
  export XDG_CACHE_HOME="$base/xdg-cache"
  export XDG_STATE_HOME="$base/xdg-state"
  export XDG_CONFIG_HOME="$base/xdg-config"
  export XDG_DATA_HOME="$base/xdg-data"
  export MEMTHENA_CACHE_DIR="$base/cache"
  export MEMTHENA_SERVICE_CACHE="$base/service-cache"
  export MEMTHENA_SERVICE_SOCKET="$base/run/service.sock"
  mkdir -p "$HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$MEMTHENA_CACHE_DIR" "$MEMTHENA_SERVICE_CACHE" "$(dirname "$MEMTHENA_SERVICE_SOCKET")"
  chmod 700 "$HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$MEMTHENA_CACHE_DIR" "$MEMTHENA_SERVICE_CACHE" "$(dirname "$MEMTHENA_SERVICE_SOCKET")"
  trap 'daemon_harness_cleanup' EXIT HUP INT TERM
}

daemon_harness_cleanup() {
  local status=$?
  if declare -F cleanup >/dev/null; then
    cleanup
  fi
  if [ -n "${cli:-}" ]; then
    if ! "$cli" service stop >/dev/null 2>&1; then
      :
    fi
  fi
  if [ -n "${MEMTHENA_DAEMON_HOME:-}" ] && [ -z "${KEEP:-}" ] && [ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" != 1 ]; then
    rm -rf "$MEMTHENA_DAEMON_HOME"
  fi
  return "$status"
}
