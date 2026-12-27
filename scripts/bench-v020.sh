#!/usr/bin/env bash
# Synthetic-vault benchmark for Memthena v0.20.
# Never points at a live vault: the generator writes a .bench-vault marker
# and this script refuses any other tree.
#
#   bash scripts/bench-v020.sh gen DIR [--records N]
#   bash scripts/bench-v020.sh run DIR [--cli PATH] [--label NAME] [--runs N]
#   bash scripts/bench-v020.sh loc
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli_default="$repo_root/bin/memthena"
query='nas backup drive schedule'
project_id='proj_bench'

die() { printf 'bench-v020: %s\n' "$*" >&2; exit 1; }

need_marker() {
  local vault="$1"
  [ -f "$vault/.bench-vault" ] || die "refusing $vault: missing .bench-vault marker"
}

median() {
  python3 - "$@" <<'PY'
import sys
vals = sorted(float(x) for x in sys.argv[1:])
n = len(vals)
if n == 0:
    print("nan")
elif n % 2:
    print(f"{vals[n//2]:.6f}")
else:
    print(f"{(vals[n//2 - 1] + vals[n//2]) / 2:.6f}")
PY
}

count_procs() {
  local log="$1"
  python3 - "$log" <<'PY'
import collections, sys
counts = collections.Counter()
try:
    lines = open(sys.argv[1], encoding="utf-8", errors="replace")
except FileNotFoundError:
    print("external=0 python3=0 awk=0")
    raise SystemExit
for line in lines:
    name = line.strip()
    if name:
        counts[name] += 1
print(
    "external=%d python3=%d awk=%d"
    % (sum(counts.values()), counts.get("python3", 0) + counts.get("python", 0), counts.get("awk", 0) + counts.get("gawk", 0) + counts.get("mawk", 0))
)
PY
}

cmd_gen() {
  local out="" records=3000
  while [ $# -gt 0 ]; do
    case "$1" in
      --records) records="${2:-}"; shift 2 ;;
      *) out="$1"; shift ;;
    esac
  done
  [ -n "$out" ] || die "gen needs DIR"
  python3 "$repo_root/scripts/bench-lookup.py" gen "$out" --records "$records" --projects 1 --seed 19 --cli "$cli_default"
}

time_one() {
  local label="$1"; shift
  local start end
  start="$(python3 -c 'import time; print(time.perf_counter())')"
  "$@" >/dev/null
  end="$(python3 -c 'import time; print(time.perf_counter())')"
  python3 -c "print(f'{$end - $start:.6f}')"
}

cmd_run() {
  local dir="" cli="$cli_default" label="run" runs=3
  while [ $# -gt 0 ]; do
    case "$1" in
      --cli) cli="${2:-}"; shift 2 ;;
      --label) label="${2:-}"; shift 2 ;;
      --runs) runs="${2:-}"; shift 2 ;;
      *) dir="$1"; shift ;;
    esac
  done
  [ -n "$dir" ] || die "run needs DIR"
  local vault="$dir/vault" ws="$dir/workspace/$project_id"
  need_marker "$vault"
  [ "$runs" -ge 3 ] || die "need at least 3 runs"
  local cache work shim log
  work="$(mktemp -d "${TMPDIR:-/tmp}/memthena-bench.XXXXXX")"
  cache="$work/cache"
  mkdir -p "$cache"
  shim="$work/shim"
  mkdir -p "$shim"
  log="$work/procs.log"
  # PATH shim: count external process starts without changing argv.
  local tool real
  for tool in python3 python awk gawk mawk grep sed find sort cut tr cat wc head tail mktemp date sha256sum shasum; do
    real="$(command -v "$tool")" || continue
    cat >"$shim/$tool" <<EOF
#!/bin/bash
printf '%s\n' '$tool' >>'$log'
exec '$real' "\$@"
EOF
    chmod +x "$shim/$tool"
  done

  export MEMTHENA_CACHE_DIR="$cache"
  export XDG_CACHE_HOME="$work/xdg"
  mkdir -p "$XDG_CACHE_HOME"
  # A resident lookup service would time a cache hit, not a search.
  export MEMTHENA_SERVICE_SOCKET="$work/no-service.sock"
  unset MEMTHENA_EMBED

  printf 'label=%s cli=%s records_query=%s runs=%s\n' "$label" "$cli" "$query" "$runs"
  printf 'uptime: '; uptime
  printf 'nproc: '; nproc

  # Warm the index once so search timings are not the first build.
  "$cli" --root "$vault" index build "$project_id" >/dev/null

  local i t
  local -a lex=() hyb=() lint=() rec=()
  for i in $(seq 1 "$runs"); do
    t="$(time_one lexical "$cli" --root "$vault" search "$project_id" "$query" --strategy lexical --limit 8)"
    lex+=("$t")
    printf 'lexical run %s: %s s\n' "$i" "$t"
  done
  for i in $(seq 1 "$runs"); do
    t="$(time_one hybrid "$cli" --root "$vault" search "$project_id" "$query" --strategy hybrid --limit 8)"
    hyb+=("$t")
    printf 'hybrid run %s: %s s\n' "$i" "$t"
  done
  for i in $(seq 1 "$runs"); do
    t="$(time_one lint "$cli" --root "$vault" lint --project "$project_id")"
    lint+=("$t")
    printf 'lint run %s: %s s\n' "$i" "$t"
  done
  local qfile="$work/query.txt"
  printf '%s\n' "$query" >"$qfile"
  for i in $(seq 1 "$runs"); do
    t="$(time_one recall "$cli" --root "$vault" bridge recall --source-root "$ws" --project-id "$project_id" --query-file "$qfile" --strategy lexical --require-evidence --budget-tokens 600)"
    rec+=("$t")
    printf 'recall run %s: %s s\n' "$i" "$t"
  done

  printf 'lexical_median_s=%s\n' "$(median "${lex[@]}")"
  printf 'hybrid_median_s=%s\n' "$(median "${hyb[@]}")"
  printf 'lint_median_s=%s\n' "$(median "${lint[@]}")"
  printf 'recall_median_s=%s\n' "$(median "${rec[@]}")"

  # Process counts on one extra run of each command.
  : >"$log"
  PATH="$shim:$PATH" "$cli" --root "$vault" search "$project_id" "$query" --strategy lexical --limit 8 >/dev/null
  printf 'lexical_procs %s\n' "$(count_procs "$log")"
  : >"$log"
  PATH="$shim:$PATH" "$cli" --root "$vault" search "$project_id" "$query" --strategy hybrid --limit 8 >/dev/null
  printf 'hybrid_procs %s\n' "$(count_procs "$log")"
  : >"$log"
  PATH="$shim:$PATH" "$cli" --root "$vault" lint --project "$project_id" >/dev/null
  printf 'lint_procs %s\n' "$(count_procs "$log")"
  : >"$log"
  PATH="$shim:$PATH" "$cli" --root "$vault" bridge recall --source-root "$ws" --project-id "$project_id" --query-file "$qfile" --strategy lexical --require-evidence --budget-tokens 600 >/dev/null
  printf 'recall_procs %s\n' "$(count_procs "$log")"

  # Index rebuild with embeddings already cached.
  local -a builds=()
  for i in $(seq 1 "$runs"); do
    : >"$log"
    start="$(python3 -c 'import time; print(time.perf_counter())')"
    PATH="$shim:$PATH" "$cli" --root "$vault" index build "$project_id" >/dev/null
    end="$(python3 -c 'import time; print(time.perf_counter())')"
    t="$(python3 -c "print(f'{$end - $start:.6f}')")"
    builds+=("$t")
    printf 'index_build run %s: %s s %s\n' "$i" "$t" "$(count_procs "$log")"
  done
  printf 'index_build_median_s=%s\n' "$(median "${builds[@]}")"
  rm -rf "$work"
}

cmd_loc() {
  python3 - "$repo_root" <<'PY'
import os, subprocess, sys
root = sys.argv[1]
files = subprocess.check_output(["git", "-C", root, "ls-files"], text=True).splitlines()
by = {}
total = 0
for rel in files:
    path = os.path.join(root, rel)
    if not os.path.isfile(path):
        continue
    ext = os.path.splitext(rel)[1].lower() or "(none)"
    if rel.startswith("bin/"):
        lang = "shell-cli"
    elif ext in {".sh"} or rel.endswith("llm-brain") or rel.endswith("memthena"):
        lang = "shell"
    elif ext == ".py":
        lang = "python"
    elif ext == ".rs":
        lang = "rust"
    elif ext == ".md":
        lang = "markdown"
    elif ext in {".js", ".cjs"}:
        lang = "javascript"
    elif ext in {".html", ".css"}:
        lang = "web"
    else:
        lang = ext
    try:
        with open(path, "rb") as fh:
            n = fh.read().count(b"\n")
    except OSError:
        continue
    by[lang] = by.get(lang, 0) + n
    total += n
print(f"total_lines={total}")
for lang, n in sorted(by.items(), key=lambda kv: (-kv[1], kv[0])):
    print(f"{lang}\t{n}")
PY
}

case "${1:-}" in
  gen) shift; cmd_gen "$@" ;;
  run) shift; cmd_run "$@" ;;
  loc) cmd_loc ;;
  *) die "usage: bench-v020.sh gen DIR | run DIR | loc" ;;
esac
