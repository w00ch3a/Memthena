#!/usr/bin/env bash
# Counts of `|| true`, `2>/dev/null`, chained 2>/dev/null probes and `except: pass`
# may only go down. One of them hid the stale-lock bug fixed in 0a06ea6.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
python3 scripts/silent-error-ratchet.py --check
printf 'silent-error-ratchet self-check passed\n'
