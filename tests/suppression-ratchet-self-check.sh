#!/usr/bin/env bash
# noqa, type: ignore and shellcheck disable counts may only go down.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"
python3 scripts/suppression-ratchet.py --check
printf 'suppression-ratchet self-check passed\n'
