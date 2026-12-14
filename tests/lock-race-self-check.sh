#!/usr/bin/env bash
# Lock race: many short-lived writers on one vault lock must never overlap.
# Each worker is its own bash process (so its pid dies when it exits, like a
# CLI run) that loads the real lock functions from bin/memthena, takes the
# project lock, does a slow read-modify-write of a counter while checking an
# "inside" marker, and releases.  Before the fix a waiter could judge a just-
# released owner dead and then rmdir the lock a third writer had re-created,
# so two workers ran at once (lost counter updates, overlap, or a writer dying
# on "owner: No such file or directory").
#   MEMTHENA_LOCK_RACE_ROUNDS (default 8) x MEMTHENA_LOCK_RACE_WORKERS (default 24)
set -euo pipefail
repo_root="${MEMTHENA_LOCK_RACE_REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)}"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-lock-race.XXXXXX")"
trap '[ "${MEMTHENA_KEEP_TEST_FIXTURE:-0}" = 1 ] || rm -rf "$fixture"' EXIT
fail() { printf 'lock race self-check: %s\n' "$*" >&2; exit 1; }
rounds="${MEMTHENA_LOCK_RACE_ROUNDS:-8}"; workers="${MEMTHENA_LOCK_RACE_WORKERS:-24}"

# The real lock code, function by function (one-liners and blocks).
lib="$fixture/locklib.sh"
awk '
  /^[A-Za-z_][A-Za-z0-9_]*\(\) \{/ { name = $1; sub(/\(\).*/, "", name) }
  !inside && /^[A-Za-z_][A-Za-z0-9_]*\(\) \{/ && keep[name] {
    print; if ($0 !~ /\}[[:space:]]*$/ || $0 ~ /\{[[:space:]]*$/) inside = 1; next
  }
  inside { print; if ($0 == "}") inside = 0 }
  BEGIN {
    n = split("say_error die best_effort now_utc sha256_file sha256_text ensure_dir validate_scalar lock_owner_field lock_process_start file_mtime lock_host_id lock_age lock_is_stale record_lock_recovery recover_stale_lock write_lock_owner lock_owned_by_me lock_probe lock_heartbeat_start lock_heartbeat_stop require_no_root_transition lookup_generation_bump acquire_lock release_lock iso_to_epoch", f, " ")
    for (i = 1; i <= n; i++) keep[f[i]] = 1
  }
' "$cli" >"$lib"
grep -q '^LOCK_RECOVERY_GUARD_SECONDS=' "$cli" && grep '^LOCK_RECOVERY_GUARD_SECONDS=' "$cli" >>"$lib"
for f in acquire_lock release_lock recover_stale_lock lock_is_stale write_lock_owner; do
  grep -q "^$f() {" "$lib" || fail "could not load $f from bin/memthena"
done

vault="$fixture/vault"; mkdir -p "$vault/.locks"
printf '0\n' >"$fixture/counter"
cat >"$fixture/worker.sh" <<'WORKER'
set -euo pipefail
ROOT="$1"; fx="$2"; ACTOR="agent/lock-race"; VERSION=test; WRITER_FORMAT_LEVEL=0
LOCK_WAIT_SECONDS=120 LOCK_POLL_SECONDS=1 LOCK_STALE_SECONDS=300 LOOKUP_GENERATION_SKIP=1
CURRENT_LOCK=""; CURRENT_LOCK_TOKEN=""; CURRENT_LOCK_HEARTBEAT=""; LOCK_HEARTBEAT_LAST=""; LOCK_HEARTBEAT_ALL=""; LOCK_OWNER_TOKEN=""; LOCK_HOST_ID=""
. "$fx/locklib.sh"
writer_guard_locked() { :; }
# Poll fast (the CLI only takes whole seconds) so waiters hammer the lock.
sleep() { command sleep "0.0$((RANDOM % 9 + 1))"; }
acquire_lock project-race
mkdir "$fx/inside" 2>>"$fx/marker.err" || echo overlap >>"$fx/violations"
n="$(cat "$fx/counter")"; command sleep 0.0$((RANDOM % 5)); printf '%s\n' "$((n + 1))" >"$fx/counter"
rmdir "$fx/inside" 2>>"$fx/marker.err" || echo overlap >>"$fx/violations"
release_lock
WORKER

# Deterministic checks for the two gaps the stress loop only hits by luck.
cat >"$fixture/unit.sh" <<'UNIT'
set -euo pipefail
ROOT="$1"; fx="$2"; ACTOR="agent/lock-race"; VERSION=test; WRITER_FORMAT_LEVEL=0
LOCK_WAIT_SECONDS=5 LOCK_POLL_SECONDS=1 LOCK_STALE_SECONDS=300 LOOKUP_GENERATION_SKIP=1
CURRENT_LOCK=""; CURRENT_LOCK_TOKEN=""; CURRENT_LOCK_HEARTBEAT=""; LOCK_HEARTBEAT_LAST=""; LOCK_HEARTBEAT_ALL=""; LOCK_OWNER_TOKEN=""; LOCK_HOST_ID=""
. "$fx/locklib.sh"
# 1. A lock directory that vanishes between the -d test and the mtime read
#    (file_mtime answers 0) is never judged stale, even though 0 is 1970.
lock="$ROOT/.locks/project-unit.lock"; mkdir "$lock"
file_mtime() { printf '0\n'; }
if lock_is_stale "$lock"; then echo "an unreadable lock mtime was judged stale"; exit 1; fi
unset -f file_mtime
. "$fx/locklib.sh"
# 2. Installing an owner never overwrites another writer's owner file.
printf 'pid=1\ntoken=someone-else\n' >"$lock/owner"
if write_lock_owner "$lock" project-unit; then echo "write_lock_owner replaced a live owner"; exit 1; fi
[ "$(lock_owner_field "$lock/owner" token)" = someone-else ] || { echo "owner file was overwritten"; exit 1; }
[ -z "$(find "$ROOT/.locks" -name '*.owner.*' -print)" ] || { echo "temp owner file left behind"; exit 1; }
# 3. Nor does it create one inside a lock that is gone.
rm -f "$lock/owner"; rmdir "$lock"
if write_lock_owner "$lock" project-unit; then echo "write_lock_owner claimed a vanished lock"; exit 1; fi
[ ! -e "$lock" ] || { echo "write_lock_owner re-created a vanished lock"; exit 1; }
UNIT
mkdir -p "$fixture/unit-vault/.locks"
bash "$fixture/unit.sh" "$fixture/unit-vault" "$fixture" >"$fixture/unit.out" 2>&1 || fail "deterministic lock check: $(cat "$fixture/unit.out")"

expected=0
for round in $(seq 1 "$rounds"); do
  for w in $(seq 1 "$workers"); do
    ( rc=0; bash "$fixture/worker.sh" "$vault" "$fixture" >"$fixture/out.$round.$w" 2>&1 || rc=$?; echo "$rc" >"$fixture/rc.$round.$w" ) &
  done
  wait
  expected=$((expected + workers))
  for w in $(seq 1 "$workers"); do
    rc=missing; [ ! -f "$fixture/rc.$round.$w" ] || rc="$(cat "$fixture/rc.$round.$w")"
    [ "$rc" = 0 ] || fail "round $round worker $w rc=$rc: $(cat "$fixture/out.$round.$w")"
  done
  [ ! -s "$fixture/violations" ] || fail "round $round: $(wc -l <"$fixture/violations" | tr -d ' ') overlapping critical sections"
  got="$(cat "$fixture/counter")"
  [ "$got" = "$expected" ] || fail "round $round: counter $got, expected $expected (lost updates)"
  [ ! -e "$vault/.locks/project-race.lock" ] || fail "round $round: lock left behind"
done
leftover="$(find "$vault/.locks" -mindepth 1 -name '*.recovering' -o -mindepth 1 -name '*.owner.*' | head -n 3)"
[ -z "$leftover" ] || fail "temporary lock files left behind: $leftover"
printf 'lock-race-self-check=ok rounds=%s workers=%s writes=%s\n' "$rounds" "$workers" "$expected"
