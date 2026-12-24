#!/usr/bin/env bash
# Self-update: signed manifest, verified install, auto-rollback, rollback,
# off switch and exactly what a check sends, against a 127.0.0.1 fake
# memthena.com.  Throwaway test keys only; nothing leaves this machine.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tool="$repo_root/tests/fixtures/update_test_tool.py"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/llm-brain-update.XXXXXX")"
server_pid=""
cleanup() { [ -z "$server_pid" ] || kill "$server_pid" 2>/dev/null || true; [ -n "${KEEP:-}" ] || rm -rf "$fixture"; }
trap cleanup EXIT
fail() { printf 'self-update self-check: %s\n' "$*" >&2; exit 1; }

# An isolated user: own HOME, no proxies, no XDG overrides, resident service off.
export HOME="$fixture/home"
unset XDG_STATE_HOME XDG_CACHE_HOME XDG_CONFIG_HOME XDG_DATA_HOME LLM_BRAIN_ROOT MEMTHENA_ROOT LLM_BRAIN_STANDALONE_ROOT \
  LLM_BRAIN_UPDATE MEMTHENA_UPDATE LLM_BRAIN_UPDATE_URL MEMTHENA_UPDATE_URL LLM_BRAIN_UPDATE_PUBKEY MEMTHENA_UPDATE_PUBKEY \
  http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy
export NO_PROXY='*' no_proxy='*' MEMTHENA_SERVICE=0
# Never touch the real launchd, systemd or crontab: stand-ins log their argv,
# and cron is the scheduler unless a step picks another one.
fakebin="$fixture/fakebin"; mkdir -p "$fakebin"
sched_log="$fixture/scheduler-calls.log"; : >"$sched_log"
for name in launchctl systemctl; do
  printf '#!/bin/sh\nprintf "%%s %%s\\n" %s "$*" >>%q\nexit 0\n' "$name" "$sched_log" >"$fakebin/$name"
done
printf '#!/bin/sh\nprintf "crontab %%s\\n" "$*" >>%q\nf=%q\nif [ "$1" = -l ]; then [ -f "$f" ] && cat "$f" && exit 0; exit 1; fi\nif [ "$1" = - ]; then cat >"$f"; exit 0; fi\nexit 2\n' "$sched_log" "$fixture/crontab.txt" >"$fakebin/crontab"
chmod 0755 "$fakebin"/*
export PATH="$fakebin:$PATH" MEMTHENA_UPDATE_SCHEDULER=cron MEMTHENA_UPDATE_JITTER_SECONDS=0
mkdir -p "$HOME/.local/lib/llm-brain" "$HOME/.local/bin"
www="$fixture/www"; mkdir -p "$www/stable"
requests="$fixture/requests.jsonl"; : >"$requests"

python3 "$tool" keygen "$fixture/key"
python3 "$tool" keygen "$fixture/other-key"
python3 "$tool" serve "$www" "$fixture/port" "$requests" & server_pid=$!
# Up to 30 s: a cold Python on a loaded CI runner can take more than 5 s.
for _ in $(seq 300); do [ -s "$fixture/port" ] && break; ps -p "$server_pid" >/dev/null || break; sleep 0.1; done
[ -s "$fixture/port" ] || fail "fake update server did not start"
port="$(cat "$fixture/port")"; base="http://127.0.0.1:$port"
export MEMTHENA_UPDATE_URL="$base/stable/update-manifest.json" MEMTHENA_UPDATE_PUBKEY="$fixture/key/key.pub"

# Production key is pinned and parses.  This file still signs and verifies with
# the throwaway key in MEMTHENA_UPDATE_PUBKEY, never the production secret.
python3 - "$repo_root" <<'PINCHECK' || fail "pinned production key did not parse"
import os, sys
sys.path.insert(0, os.path.join(sys.argv[1], "lib"))
import self_update as su
PRODUCTION = "RWTAJ7oB8gyIF8hm0NLT1YUp6l8KqxTiZwj1VTjkTPxSmJpFrdDiA5oe"
assert PRODUCTION in su.PINNED_PUBLIC_KEYS, su.PINNED_PUBLIC_KEYS
key_id, public = su.parse_public_key(PRODUCTION)
assert len(key_id) == 8 and len(public) == 32, (key_id, public)
assert key_id == bytes.fromhex("c027ba01f20c8817")
# Empty list still refuses (the path a keyless build uses).
su.PINNED_PUBLIC_KEYS = []
os.environ.pop("MEMTHENA_UPDATE_PUBKEY", None)
try:
    su.require_keys()
except su.UpdateError as exc:
    assert exc.code == su.EXIT_UNAVAILABLE and "no pinned release key" in str(exc), exc
else:
    raise SystemExit("empty PINNED_PUBLIC_KEYS did not refuse")
PINCHECK

# A standalone release tree for VERSION (top folder llm-brain/, like the real archive).
release_tree() {
  local version="$1" dest="$2"
  mkdir -p "$dest/bin" "$dest/lib"
  install -m 0755 "$repo_root/bin/memthena" "$dest/bin/memthena"   # full CLI under both names, like the archive
  install -m 0755 "$repo_root/bin/memthena" "$dest/bin/llm-brain"
  install -m 0755 "$repo_root/bin/memthena-core" "$dest/bin/memthena-core"
  install -m 0644 "$repo_root"/lib/*.py "$dest/lib/"
  install -m 0644 "$repo_root/requirements-okf.lock" "$dest/"
  printf '%s\n' "$version" >"$dest/VERSION"
}
make_release() {  # VERSION [broken]
  local version="$1" stage="$fixture/stage-$1"
  rm -rf "$stage"; release_tree "$version" "$stage/llm-brain"
  if [ "${2:-}" = broken ]; then  # passes --version, fails doctor: the post-install check must catch it
    mv "$stage/llm-brain/bin/llm-brain" "$stage/llm-brain/bin/llm-brain-real"
    printf '#!/usr/bin/env bash\ncase " $* " in *" doctor "*) echo broken >&2; exit 1 ;; esac\nexec "$(dirname "$0")/llm-brain-real" "$@"\n' >"$stage/llm-brain/bin/llm-brain"
# >>> memthena-compat
    chmod 0755 "$stage/llm-brain/bin/llm-brain"
    rm -f "$stage/llm-brain/bin/memthena"; cp "$stage/llm-brain/bin/llm-brain" "$stage/llm-brain/bin/memthena"
# <<< memthena-compat
  fi
  mkdir -p "$www/stable/$version"
  COPYFILE_DISABLE=1 tar -czf "$www/stable/$version/llm-brain-$version-standalone.tar.gz" -C "$stage" llm-brain
}
publish() {  # SEQUENCE VERSION [KEYDIR] [EDIT-PYTHON]
  local seq="$1" version="$2" key="${3:-$fixture/key}" edit="${4:-}" manifest="$www/stable/update-manifest.json"
  python3 "$repo_root/lib/self_update.py" make-manifest --version "$version" --sequence "$seq" --base-url "$base" --valid-days 30 \
    --artifact "standalone=$www/stable/$version/llm-brain-$version-standalone.tar.gz" >"$manifest"
  [ -z "$edit" ] || python3 -c "import json,sys; p=sys.argv[1]; m=json.load(open(p)); $edit; open(p,'w').write(json.dumps(m, indent=2, sort_keys=True)+'\n')" "$manifest"
  python3 "$tool" sign "$key" "$manifest" "memthena-update sequence $seq"
}
cli() { "$HOME/.local/bin/llm-brain" "$@"; }
installed_version() { cli --version; }
request_count() { wc -l <"$requests" | tr -d ' '; }
expect_rc() {  # RC OUTFILE CMD...
  local want="$1" out="$2" rc=0; shift 2
  "$@" >"$out" 2>&1 || rc=$?
  [ "$rc" = "$want" ] || { cat "$out" >&2; fail "expected rc=$want, got rc=$rc: $*"; }
}

# Start: 0.14.0 installed per user, the same layout `upgrade` and the updater use.
make_release 0.14.0
tar -xzf "$www/stable/0.14.0/llm-brain-0.14.0-standalone.tar.gz" -C "$fixture"
mv "$fixture/llm-brain" "$HOME/.local/lib/llm-brain/0.14.0"
ln -s "$HOME/.local/lib/llm-brain/0.14.0/bin/llm-brain" "$HOME/.local/bin/llm-brain"
ln -s "$HOME/.local/lib/llm-brain/0.14.0/bin/memthena" "$HOME/.local/bin/memthena"
[ "$(installed_version)" = 0.14.0 ] || fail "fixture install broken"
make_release 0.14.1
publish 10 0.14.1
out="$fixture/out.txt"

# 1. A checkout or host-plugin copy is never managed (no network either).
expect_rc 65 "$out" "$repo_root/bin/llm-brain" update apply
grep -q 'only manages the per-user standalone install' "$out" || fail "unmanaged refusal wording"
[ "$(request_count)" = 0 ] || fail "unmanaged apply made a request"

# 2. Without the throwaway override, this build trusts only the pinned
#    production key, so a test-key signature is refused.  (The empty-list
#    refusal is checked above.)
expect_rc 65 "$out" env -u MEMTHENA_UPDATE_PUBKEY "$HOME/.local/bin/llm-brain" update check
grep -q 'key this build does not trust' "$out" || fail "pinned-key wording"
: >"$requests"

# 3. Off switch: config file (update off) and env; both mean zero requests.
cli update off >"$out"; grep -q '^update=off' "$out" || fail "update off output"
grep -qx 'updates=off' "$HOME/.config/llm-brain/update.conf" || fail "update.conf not written"
cli update check >"$out"; grep -q '^update=off reason=config network=none$' "$out" || fail "config off not honoured by check"
cli update apply >"$out"; grep -q '^update=off reason=config' "$out" || fail "config off not honoured by apply"
cli update on >/dev/null
MEMTHENA_UPDATE=0 cli update check >"$out"; grep -q '^update=off reason=env' "$out" || fail "env off not honoured"
MEMTHENA_UPDATE=0 cli update apply >"$out"; grep -q '^update=off reason=env' "$out" || fail "MEMTHENA_UPDATE=0 not honoured"
[ "$(request_count)" = 0 ] || fail "off switch still made a request"

# 4. Bad signatures: wrong key, then a byte changed after signing.
publish 10 0.14.1 "$fixture/other-key"
expect_rc 65 "$out" cli update apply; grep -q 'key this build does not trust' "$out" || fail "wrong-key wording"
publish 10 0.14.1
printf ' ' >>"$www/stable/update-manifest.json"
expect_rc 65 "$out" cli update apply; grep -q 'signature: invalid' "$out" || fail "tamper wording"
[ "$(installed_version)" = 0.14.0 ] || fail "bad signature changed the install"
[ ! -e "$HOME/.local/state/llm-brain/update/state.json" ] || ! grep -q last_sequence "$HOME/.local/state/llm-brain/update/state.json" || fail "unverified manifest updated state"

# 5. Good check, and exactly what it sends.
publish 10 0.14.1
: >"$requests"
cli update check >"$out"
grep -q '^update=available current=0.14.0 latest=0.14.1 sequence=10 ' "$out" || { cat "$out" >&2; fail "check did not offer 0.14.1"; }
grep -q ' install=managed$' "$out" || fail "check did not see the managed install"
python3 - "$requests" "$port" <<'PY' || fail "check sent more than a plain GET"
import json, sys
rows = [json.loads(line) for line in open(sys.argv[1])]
paths = [r["path"] for r in rows]
assert paths == ["/stable/update-manifest.json", "/stable/update-manifest.json.minisig"], paths
for r in rows:
    assert r["method"] == "GET"
    headers = {k.lower(): v for k, v in r["headers"]}
    assert set(headers) == {"host", "user-agent", "accept"}, headers
    assert headers["user-agent"] == "memthena-update/1" and headers["accept"] == "*/*", headers
    assert headers["host"] == "127.0.0.1:" + sys.argv[2], headers
PY

# 6. Bad hash: the signed manifest names a different sha256 -> nothing installed.
publish 11 0.14.1 "$fixture/key" "m['artifacts'][0]['sha256']='0'*64"
expect_rc 65 "$out" cli update apply; grep -q 'does not match the signed manifest' "$out" || fail "hash wording"
[ "$(installed_version)" = 0.14.0 ] || fail "bad hash changed the install"
[ ! -e "$HOME/.local/lib/llm-brain/0.14.1" ] || fail "bad hash left an install folder"
[ -z "$(find "$HOME/.local/lib/llm-brain" -maxdepth 1 -name '.staging-*' -print -quit)" ] || fail "staging left behind"

# 7. Good update: verified, installed, previous kept, post-install check passed.
#    The OKF runtime of the old version is copied (same lock), with no network.
runtimes="$HOME/.local/share/llm-brain/runtimes"
mkdir -p "$runtimes/0.14.0/bin"; ln -s "$(command -v python3)" "$runtimes/0.14.0/bin/python"
publish 12 0.14.1
: >"$requests"
cli update apply >"$out" || { cat "$out" >&2; fail "apply failed"; }
grep -q '^update=installed previous=0.14.0 current=0.14.1 sequence=12 ' "$out" || { cat "$out" >&2; fail "apply output"; }
[ "$(installed_version)" = 0.14.1 ] || fail "launcher not switched"
[ "$("$HOME/.local/bin/memthena" --version)" = 0.14.1 ] || fail "memthena launcher not switched"
[ -x "$HOME/.local/lib/llm-brain/0.14.0/bin/llm-brain" ] || fail "previous version not kept"
python3 - "$requests" <<'PY' || fail "apply sent more than plain GETs"
import json, sys
rows = [json.loads(line) for line in open(sys.argv[1])]
assert [r["path"] for r in rows][-1] == "/stable/0.14.1/llm-brain-0.14.1-standalone.tar.gz", rows
assert all({k.lower() for k, _ in r["headers"]} == {"host", "user-agent", "accept"} for r in rows)
assert all("?" not in r["path"] for r in rows)
PY
[ "$(stat -c %a "$HOME/.local/state/llm-brain/update/state.json" 2>/dev/null || stat -f %Lp "$HOME/.local/state/llm-brain/update/state.json")" = 600 ] || fail "state file not owner-only"
grep -q 'action=apply .*result=installed.* runtime=copied' "$HOME/.local/state/llm-brain/update/update.log" || fail "update.log entry"
[ -x "$runtimes/0.14.1/bin/python" ] || fail "runtime not carried over to 0.14.1"
cli update apply >"$out"; grep -q '^update=none current=0.14.1 latest=0.14.1$' "$out" || fail "up-to-date run"

# 8. Replay: an older (validly signed) manifest is refused.
publish 11 0.14.1
expect_rc 65 "$out" cli update check; grep -q 'replay refused' "$out" || fail "replay wording"
publish 12 0.14.1 "$fixture/key" "m['notes']='changed'"
expect_rc 65 "$out" cli update check; grep -q 'changed without a new sequence' "$out" || fail "same-sequence change wording"

# 9. Failed post-install check -> automatic rollback, and that version is skipped later.
make_release 0.14.2 broken
publish 13 0.14.2
expect_rc 70 "$out" cli update apply
grep -q '^update=rolled-back current=0.14.1 failed=0.14.2 reason=post-install-check$' "$out" || { cat "$out" >&2; fail "auto-rollback output"; }
[ "$(installed_version)" = 0.14.1 ] || fail "auto-rollback did not restore 0.14.1"
[ ! -e "$HOME/.local/lib/llm-brain/0.14.2" ] || fail "failed version folder left behind"
[ ! -e "$runtimes/0.14.2" ] || fail "failed version runtime left behind"
cli update apply >"$out"; grep -q '^update=skipped current=0.14.1 latest=0.14.2' "$out" || fail "failed version offered again"

# 10. Rollback command: back to 0.14.0; the version left is not re-applied automatically.
cli update rollback >"$out"; grep -q '^update=rolled-back current=0.14.0 previous=0.14.1' "$out" || { cat "$out" >&2; fail "rollback output"; }
[ "$(installed_version)" = 0.14.0 ] || fail "rollback did not switch the launcher"
publish 14 0.14.1
cli update apply >"$out"; grep -q '^update=skipped current=0.14.0 latest=0.14.1' "$out" || fail "rolled-back version re-applied"
cli update rollback >"$out"; [ "$(installed_version)" = 0.14.1 ] || fail "rollback could not go forward again"

# 11. Publisher script: site + signed manifest with a stand-in minisign; same verifier as the CLI.
mkdir -p "$fixture/dist"
printf '#!/usr/bin/env bash\nexec python3 %q minisign "$@"\n' "$tool" >"$fixture/fakebin/minisign"; chmod 0755 "$fixture/fakebin/minisign"
version="$(tr -d '[:space:]' <"$repo_root/VERSION")"
cp "$www/stable/0.14.0/llm-brain-0.14.0-standalone.tar.gz" "$fixture/dist/llm-brain-$version-standalone.tar.gz"
PATH="$fixture/fakebin:$PATH" bash "$repo_root/scripts/build-update-site.sh" --sequence 2026120101 --minisign-key "$fixture/key" \
  --pubkey "$fixture/key/key.pub" --dist "$fixture/dist" --out "$fixture/site" >"$out" || { cat "$out" >&2; fail "build-update-site failed"; }
grep -q '^verify=ok ' "$out" && grep -q '^update-site=ok ' "$out" || fail "site build not verified"
for file in index.html _headers robots.txt stable/update-manifest.json stable/update-manifest.json.minisig "stable/$version/llm-brain-$version-standalone.tar.gz"; do
  [ -f "$fixture/site/$file" ] || fail "site is missing $file"
done
grep -q '"url": "https://memthena.com/stable/' "$fixture/site/stable/update-manifest.json" || fail "site manifest URL"

# 12. Daily job: installed by apply (cron here), one line, other entries kept.
grep -q '# memthena-update$' "$fixture/crontab.txt" || fail "apply did not install the daily job"
printf '5 4 * * * /usr/bin/true # someone else\n' >>"$fixture/crontab.txt"
cli update schedule >"$out"; grep -q '^schedule=installed kind=cron ' "$out" || { cat "$out" >&2; fail "schedule output"; }
cli update schedule >/dev/null
[ "$(grep -c '# memthena-update$' "$fixture/crontab.txt")" = 1 ] || fail "daily job duplicated"
grep -q 'someone else' "$fixture/crontab.txt" || fail "other crontab entries lost"
python3 - "$fixture/crontab.txt" "$HOME" <<'PY' || fail "crontab line is wrong"
import re, sys
line = [l for l in open(sys.argv[1]) if l.rstrip().endswith("# memthena-update")][0].split()
assert re.fullmatch(r"[0-9]|[1-5][0-9]", line[0]) and re.fullmatch(r"[0-9]|1[0-9]|2[0-3]", line[1]) and line[2:5] == ["*", "*", "*"], line
assert line[5:9] == [sys.argv[2] + "/.local/bin/memthena", "update", "apply", "--scheduled"], line
assert line[9] == ">>" + sys.argv[2] + "/.local/state/llm-brain/update/scheduled.log", line
PY
cli update unschedule >"$out"; grep -q '^schedule=removed kind=cron$' "$out" || fail "unschedule output"
! grep -q 'memthena-update' "$fixture/crontab.txt" || fail "unschedule left the cron line"
grep -q 'someone else' "$fixture/crontab.txt" || fail "unschedule removed another entry"
cli update schedule-auto >"$out"; grep -q 'reason=removed-by-user' "$out" || fail "install path re-added a removed job"
cli update status >"$out"; grep -q '^schedule=none reason=removed-by-user$' "$out" || fail "status after unschedule"

# launchd (macOS) and systemd --user (Linux) files, generated into the fake HOME.
MEMTHENA_UPDATE_SCHEDULER=launchd cli update schedule >"$out" || fail "launchd schedule"
plist="$HOME/Library/LaunchAgents/com.memthena.update.plist"
python3 - "$plist" "$HOME" <<'PY' || fail "LaunchAgent plist is wrong"
import plistlib, sys
p = plistlib.load(open(sys.argv[1], "rb"))
assert p["Label"] == "com.memthena.update", p
assert p["ProgramArguments"] == [sys.argv[2] + "/.local/bin/memthena", "update", "apply", "--scheduled"], p
assert set(p["StartCalendarInterval"]) == {"Hour", "Minute"} and 0 <= p["StartCalendarInterval"]["Hour"] < 24 and 0 <= p["StartCalendarInterval"]["Minute"] < 60
assert p["StandardOutPath"].startswith(sys.argv[2] + "/.local/state/llm-brain/update/") and p["RunAtLoad"] is False
PY
grep -q "^launchctl bootstrap gui/$(id -u) $plist$" "$sched_log" || fail "LaunchAgent not loaded per user"
! grep -qE 'sudo|LaunchDaemons|system/' "$sched_log" || fail "scheduler went system-wide"
MEMTHENA_UPDATE_SCHEDULER=launchd cli update status >"$out"
grep -q '^schedule=launchd time=[0-9][0-9]:[0-9][0-9]-local jitter=30m installed=yes where=~/Library/LaunchAgents/com.memthena.update.plist$' "$out" || { cat "$out" >&2; fail "status for launchd"; }
MEMTHENA_UPDATE_SCHEDULER=systemd cli update schedule >"$out" || fail "systemd schedule"
[ ! -e "$plist" ] || fail "switching scheduler left the LaunchAgent"
unit="$HOME/.config/systemd/user/memthena-update"
grep -qx "ExecStart=$HOME/.local/bin/memthena update apply --scheduled" "$unit.service" || fail "systemd service ExecStart"
grep -qE '^OnCalendar=\*-\*-\* [0-9]{2}:[0-9]{2}:00$' "$unit.timer" && grep -qx 'RandomizedDelaySec=1800' "$unit.timer" && grep -qx 'Persistent=true' "$unit.timer" || fail "systemd timer"
grep -q '^systemctl --user enable --now memthena-update.timer$' "$sched_log" || fail "timer not enabled with --user"
MEMTHENA_UPDATE_SCHEDULER=systemd cli update unschedule >/dev/null
[ ! -e "$unit.timer" ] && [ ! -e "$unit.service" ] || fail "systemd unschedule left files"
grep -q '^systemctl --user disable --now memthena-update.timer$' "$sched_log" || fail "timer not disabled"
expect_rc 65 "$out" "$repo_root/bin/llm-brain" update schedule
"$repo_root/bin/llm-brain" update schedule-auto | grep -q 'reason=not-a-per-user-install' || fail "checkout got a daily job"
# The pinned production key is enough to install the daily job; no override needed.
env -u MEMTHENA_UPDATE_PUBKEY "$HOME/.local/bin/llm-brain" update schedule >"$out"
grep -q '^schedule=installed ' "$out" && ! grep -q 'reason=no-release-key' "$out" || { cat "$out" >&2; fail "pinned key should be enough to schedule"; }

# Off switch and the scheduled run: no request while off, result recorded; on re-enables.
cli update schedule >/dev/null
cli update off >"$out"; grep -q 'scheduled_run=makes-no-request' "$out" || fail "off wording"
: >"$requests"
cli update apply --scheduled >"$out"; grep -q '^update=off reason=config network=none$' "$out" || fail "scheduled run ignored off"
[ "$(request_count)" = 0 ] || fail "scheduled run made a request while off"
cli update status >"$out"
grep -q '^update=off reason=config$' "$out" && grep -q '^scheduled_run=runs-daily-but-makes-no-request ' "$out" || { cat "$out" >&2; fail "status while off"; }
grep -q '^last_result=off action=apply-scheduled ' "$out" || { cat "$out" >&2; fail "scheduled off result not recorded"; }
[ "$(request_count)" = 0 ] || fail "status made a request"
cli update on >"$out"; grep -q '^update=on ' "$out" || fail "on output"
cli update apply --scheduled >"$out"; grep -q '^update=' "$out" && ! grep -q '^update=off' "$out" || { cat "$out" >&2; fail "scheduled run after on"; }
[ "$(request_count)" -ge 2 ] || fail "scheduled run after on made no request"
cli update status >"$out"
grep -q '^update=on$' "$out" && grep -q '^schedule=cron time=' "$out" && grep -q '^last_check=20' "$out" && grep -q '^last_result=.* action=apply-scheduled ' "$out" || { cat "$out" >&2; fail "status after on"; }
expect_rc 64 "$out" cli update check --scheduled

printf 'self-update self-check: ok\n'
