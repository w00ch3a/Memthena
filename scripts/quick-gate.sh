#!/usr/bin/env bash
# Fast per-change gate. Target: under two minutes.
# The full release gate remains tests/release-readiness-self-check.sh
# (and tests/release-readiness-self-check.sh --release).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"

jobs="${QUICK_GATE_JOBS:-}"
if [ -z "$jobs" ]; then
  jobs="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || printf 8)"
fi
case "$jobs" in ''|*[!0-9]*|0) jobs=8 ;; esac

log_dir="${QUICK_GATE_LOG:-}"
if [ -z "$log_dir" ]; then
  log_dir="$(mktemp -d "${TMPDIR:-/tmp}/memthena-quick-gate.XXXXXX")"
  cleanup_log=1
else
  mkdir -p "$log_dir"
  cleanup_log=0
fi
if [ "${cleanup_log}" = 1 ]; then
  trap 'rm -rf "$log_dir"' EXIT
fi

started_at="$(date -u '+%s')"
printf 'quick-gate: repo=%s jobs=%s logs=%s\n' "$repo_root" "$jobs" "$log_dir"

# ---- 0. Rust core -----------------------------------------------------------
if command -v cargo >/dev/null 2>&1; then
  # Keep the builder's home and checkout paths out of the shipped binary.
  export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=${repo_root}=memthena --remap-path-prefix=${HOME:-/nonexistent}=build"
  cargo build --manifest-path "$repo_root/core/Cargo.toml" --release --locked
  cargo test --manifest-path "$repo_root/core/Cargo.toml" --locked
  cp "$repo_root/core/target/release/memthena-core" "$repo_root/bin/memthena-core"
  printf 'quick-gate: memthena-core built\n'
else
  printf 'quick-gate: cargo missing; memthena-core cannot be built\n' >&2
  exit 1
fi

# ---- 1. bash -n (CLI, hooks, scripts, tests) --------------------------------
syntax_failed=0
while IFS= read -r file; do
  if ! bash -n "$file" 2>"$log_dir/syntax.err"; then
    printf 'quick-gate: bash -n failed: %s\n' "$file" >&2
    cat "$log_dir/syntax.err" >&2
    syntax_failed=1
  fi
done < <(
  printf '%s\n' bin/memthena bin/llm-brain
  find hooks scripts tests -type f \( -name '*.sh' -o -name 'llm-brain' -o -name 'memthena' \) | sort
)
[ "$syntax_failed" = 0 ] || exit 1
printf 'quick-gate: bash -n ok\n'

# Bare sed -i (including sed -i'', sed -E -i, --in-place) is GNU-only.
# BSD sed treats the next argument as a backup suffix, which is how macOS
# failed with "invalid command code".
if ! python3 - <<'PY'
import os, re, sys
roots = ["tests", "bin", "lib", "scripts"]
bare_sed = re.compile(r"(?:^|[;&|(`])\s*(?:(?:if|then|else|elif|do)\s+|!\s+)*sed\b(?:\s+-[A-Za-z]+)*\s+(?:--in-place\b|-[A-Za-z]*i(?:\s|$|''|\"\"))")
bad = 0
for root in roots:
    for dirpath, _, files in os.walk(root):
        for name in sorted(files):
            path = os.path.join(dirpath, name)
            if not (name.endswith(".sh") or path in ("bin/memthena", "bin/llm-brain")):
                continue
            try:
                lines = open(path, encoding="utf-8").read().splitlines()
            except (OSError, UnicodeDecodeError):
                continue
            in_heredoc = None
            for number, line in enumerate(lines, 1):
                if in_heredoc is not None:
                    if line.strip() == in_heredoc:
                        in_heredoc = None
                    continue
                m = re.search(r"<<-?\s*['\"]?([A-Za-z_][A-Za-z0-9_]*)['\"]?", line)
                if m and "python3" in line:
                    in_heredoc = m.group(1)
                code = line.split("#", 1)[0]
                if bare_sed.search(code):
                    sys.stderr.write("%s:%d: non-portable bare sed -i\n" % (path, number))
                    bad = 1
sys.exit(bad)
PY
then
  printf 'quick-gate: bare sed -i is not portable; use sed -i.bak and rm the backup\n' >&2
  exit 1
fi
printf 'quick-gate: no bare sed -i\n'

# GNU touch -d is rejected by BSD touch ("illegal time specification").
if grep -R -n -F 'touch -d' tests bin lib; then
  printf 'quick-gate: touch -d is not portable; use touch -t CCYYMMDDhhmm.SS\n' >&2
  exit 1
fi
printf 'quick-gate: no touch -d\n'

# Bash 3.2 leaves \uXXXX in $'...' and printf '%b' as ASCII, and treats
# "${arr[@]}" on an empty array as unbound under set -u. Both have hidden
# records or aborted macOS runs. Reject the spellings so they cannot come back.
if ! python3 - <<'PY'
import os, re, sys
roots = ["tests", "bin", "lib", "scripts"]
dollar_u = re.compile(r"\$'[^']*\\[uU]")
printf_u = re.compile(r"\bprintf\b[^#\n]*\\[uU]")
quoted_u = re.compile(r"'[^']*\\[uU][0-9a-fA-F]{4}")
bad = 0
for root in roots:
    for dirpath, _, files in os.walk(root):
        for name in sorted(files):
            path = os.path.join(dirpath, name)
            if not (name.endswith(".sh") or path in ("bin/memthena", "bin/llm-brain")):
                continue
            try:
                lines = open(path, encoding="utf-8").read().splitlines()
            except (OSError, UnicodeDecodeError):
                continue
            in_heredoc = None
            for number, line in enumerate(lines, 1):
                if in_heredoc is not None:
                    if line.strip() == in_heredoc:
                        in_heredoc = None
                    continue
                m = re.search(r"<<-?\s*['\"]?([A-Za-z_][A-Za-z0-9_]*)['\"]?", line)
                if m and "python3" in line:
                    in_heredoc = m.group(1)
                stripped = line.lstrip()
                if stripped.startswith("#"):
                    continue
                if dollar_u.search(line) or printf_u.search(line) or quoted_u.search(line):
                    sys.stderr.write("%s:%d: bash 3.2 does not expand unicode escapes; use UTF-8 hex bytes\n" % (path, number))
                    bad = 1
sys.exit(bad)
PY
then
  printf 'quick-gate: bash 3.2 does not expand unicode escapes; write UTF-8 hex bytes\n' >&2
  exit 1
fi
printf 'quick-gate: no bash unicode escapes\n'
if ! python3 - <<'PY'
import os, re, sys
roots = ["tests", "bin", "lib"]
# ${name[@]} or ${name[*]} is safe only as ${name[@]+"${name[@]}"}.
# ${#name[@]} is a length and is allowed.
expansion = re.compile(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\[(@|\*)\]")
bad = 0
for root in roots:
    for dirpath, _, files in os.walk(root):
        for name in files:
            path = os.path.join(dirpath, name)
            if not (name.endswith(".sh") or path in ("bin/memthena", "bin/llm-brain")):
                continue
            try:
                lines = open(path, encoding="utf-8").read().splitlines()
            except (OSError, UnicodeDecodeError):
                continue
            for number, line in enumerate(lines, 1):
                stripped = line.lstrip()
                if stripped.startswith("#"):
                    continue
                for match in expansion.finditer(line):
                    start = match.start()
                    if start >= 2 and line[start - 2:start] == "${#":
                        continue
                    ident, star = match.group(1), match.group(2)
                    guarded = '${%s[%s]+"${%s[%s]}"}' % (ident, star, ident, star)
                    if line.startswith(guarded, start):
                        continue
                    inner = '${%s[%s]+"' % (ident, star)
                    if start >= len(inner) and line[start - len(inner):start] == inner:
                        continue
                    sys.stderr.write("%s:%d: unguarded array expansion under bash 3.2 set -u\n" % (path, number))
                    bad = 1
sys.exit(bad)
PY
then
  printf 'quick-gate: use ${name[@]+"${name[@]}"} for array expansion\n' >&2
  exit 1
fi
printf 'quick-gate: bash 3.2 array expansions guarded\n'

# ---- 2. whitespace / conflict-marker check on the change --------------------
if [ -d .git ] || git rev-parse --git-dir >/dev/null 2>&1; then
  if ! git diff --check || ! git diff --cached --check || ! git diff HEAD --check; then
    printf 'quick-gate: git diff --check failed\n' >&2
    exit 1
  fi
  printf 'quick-gate: git diff --check ok\n'
else
  printf 'quick-gate: no git directory; skipping git diff --check\n'
fi

# ---- 3. tests/self-check.sh -------------------------------------------------
bash tests/self-check.sh
printf 'quick-gate: tests/self-check.sh ok\n'

# ---- 4. Curated fast subset, in parallel ------------------------------------
# upgrade-from-previous-self-check upgrades v0.7.6 from dist/ (that release
# hashes scripts/llm-brain when no archive exists, so a clean checkout fails),
# so dist/ is built once here, before the parallel run, and never mid-run:
# real-eval-self-check rebuilds dist and caused a flake; it stays excluded.
exclude='
automatic-use-self-check
conflict-reserve-self-check
hermes-integration-self-check
lifecycle-eval-self-check
lineage-ideas-self-check
maintenance-self-check
namesake-self-check
pack-layout-self-check
presentation-self-check
real-eval-self-check
release-readiness-self-check
research-upgrades-self-check
safety-slice-self-check
search-perf-self-check
upgrade-self-check
v010-ideas-self-check
v3-self-check
'

is_excluded() {
  printf '%s\n' "$exclude" | grep -Fxq "$1"
}

tests=()
for path in tests/*-self-check.sh; do
  [ -f "$path" ] || continue
  name="$(basename "$path" .sh)"
  is_excluded "$name" && continue
  tests+=("$path")
done
[ "${#tests[@]}" -gt 0 ] || { printf 'quick-gate: no tests selected\n' >&2; exit 1; }

# Isolated cache so this run does not touch a developer cache, and tests
# that do not set their own cache still cannot collide with a live vault.
export XDG_CACHE_HOME="$log_dir/cache"
mkdir -p "$XDG_CACHE_HOME"
unset MEMTHENA_CACHE_DIR MEMTHENA_NEURAL_EXPANSION_EXPORT MEMTHENA_REVIEW_POLICY 2>/dev/null || true
# One shared bytecode cache outside the repo.  Every CLI call starts several
# Python helpers; without cached bytecode each start recompiles ~10k lines
# (about 0.1 s a call), which made the slowest tests load-sensitive.
export PYTHONPYCACHEPREFIX="$log_dir/pycache"
unset PYTHONDONTWRITEBYTECODE

bash scripts/package-ai-skill.sh >"$log_dir/package.log" 2>&1 || { cat "$log_dir/package.log" >&2; printf 'quick-gate: scripts/package-ai-skill.sh failed\n' >&2; exit 1; }
printf 'quick-gate: dist/ built\n'

timeout_bin="$(command -v timeout || command -v gtimeout || true)"
export timeout_bin

: >"$log_dir/summary"
printf 'quick-gate: running %s tests with -P %s\n' "${#tests[@]}" "$jobs"

# One test per process. A 180s cap is well above the 20s cutoff used to pick
# the subset, and still stops a hung test from blowing the two-minute target.
run_one() {
  local path="$1" name log rc start now
  name="$(basename "$path" .sh)"
  log="$log_dir/$name.log"
  start="$(date -u '+%s')"
  set +e
  if [ -n "$timeout_bin" ]; then
    "$timeout_bin" 180 bash "$path" >"$log" 2>&1
  else
    bash "$path" >"$log" 2>&1
  fi
  rc=$?
  set -e
  now="$(date -u '+%s')"
  printf '%s rc=%s %ss\n' "$name" "$rc" "$((now - start))" >>"$log_dir/summary"
  return "$rc"
}
export -f run_one
export log_dir

set +e
printf '%s\n' "${tests[@]}" | xargs -P "$jobs" -I{} bash -c 'run_one "$@"' _ {}
subset_rc=$?
set -e

# The linters (shellcheck on bin/memthena needs several GB) run after the test
# pool, never beside it (an OOM kill was seen when they overlapped).
if bash scripts/lint-gate.sh >"$log_dir/lint.log" 2>&1; then
  grep -E 'skipping' "$log_dir/lint.log" >&2 || true
  printf 'quick-gate: lint-gate ok\n'
else
  printf 'quick-gate: lint-gate failed:\n' >&2
  cat "$log_dir/lint.log" >&2
  lint_failed=1
fi

sort -k3,3n "$log_dir/summary" -o "$log_dir/summary.sorted" 2>/dev/null || sort "$log_dir/summary" -o "$log_dir/summary.sorted"
failed="$(awk '$2 != "rc=0" { print }' "$log_dir/summary.sorted" || true)"
if [ -n "$failed" ] || [ "$subset_rc" != 0 ] || [ "${lint_failed:-0}" = 1 ]; then
  printf 'quick-gate: subset failures:\n%s\n' "$failed" >&2
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    name="${line%% *}"
    printf -- '----- %s -----\n' "$name" >&2
    tail -n 40 "$log_dir/$name.log" >&2 || true
  done <<<"$failed"
  exit 1
fi

elapsed="$(( $(date -u '+%s') - started_at ))"
passed="$(wc -l <"$log_dir/summary" | tr -d ' ')"
printf 'quick-gate: %s/%s tests passed in %ss (jobs=%s)\n' "$passed" "${#tests[@]}" "$elapsed" "$jobs"
if [ "$elapsed" -ge 120 ]; then
  printf 'quick-gate: warning: ran in %ss, at or over the two-minute target\n' "$elapsed" >&2
fi
exit 0
