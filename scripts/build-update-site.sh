#!/usr/bin/env bash
# Build the memthena.com static site with a signed update manifest.
#
#   scripts/build-update-site.sh --sequence YYYYMMDDnn --minisign-key PATH \
#       [--pubkey PATH] [--base-url https://memthena.com] [--valid-days 60] \
#       [--notes-file FILE] [--out DIR] [--dist DIR]
#
# Reads dist/llm-brain-VERSION-{standalone,plugin,hermes}.tar.gz (build them
# first with scripts/package-ai-skill.sh and scripts/package-hermes-archive.sh),
# writes DIR (default dist/update-site): site/ + stable/update-manifest.json,
# its .minisig and stable/VERSION/<archives>.  Signing runs `minisign`, which
# asks for the key password itself; this script never reads the secret key.
# It uploads nothing: deploying to Cloudflare is a separate, manual step.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
sequence="" key="" pubkey="" base_url="https://memthena.com" valid_days=60 notes="" out="$repo_root/dist/update-site" dist="$repo_root/dist"
while [ $# -gt 0 ]; do
  case "$1" in
    --sequence) sequence="${2:-}"; shift 2 ;;
    --minisign-key) key="${2:-}"; shift 2 ;;
    --pubkey) pubkey="${2:-}"; shift 2 ;;
    --base-url) base_url="${2:-}"; shift 2 ;;
    --valid-days) valid_days="${2:-}"; shift 2 ;;
    --notes-file) notes="${2:-}"; shift 2 ;;
    --out) out="${2:-}"; shift 2 ;;
    --dist) dist="${2:-}"; shift 2 ;;
    *) printf 'build-update-site: unknown option %s\n' "$1" >&2; exit 64 ;;
  esac
done
case "$sequence" in ''|*[!0-9]*) printf 'build-update-site: --sequence N is required (strictly higher than the last published one)\n' >&2; exit 64 ;; esac
[ -n "$key" ] || { printf 'build-update-site: --minisign-key PATH is required\n' >&2; exit 64; }
command -v minisign >/dev/null 2>&1 || { printf 'build-update-site: minisign is not installed\n' >&2; exit 69; }
version="$(tr -d '[:space:]' <"$repo_root/VERSION")"
standalone="$dist/llm-brain-${version}-standalone.tar.gz"
[ -f "$standalone" ] || { printf 'build-update-site: missing %s (run scripts/package-ai-skill.sh)\n' "$standalone" >&2; exit 66; }
core="$repo_root/bin/memthena-core"
[ -x "$core" ] || core="$repo_root/core/target/release/memthena-core"
[ -x "$core" ] || { printf 'build-update-site: memthena-core is not built\n' >&2; exit 69; }

rm -rf "$out"; mkdir -p "$out/stable/$version"
cp -R "$repo_root/site/." "$out/"
artifacts=()
for kind in standalone plugin hermes; do
  archive="$dist/llm-brain-${version}-${kind}.tar.gz"
  [ -f "$archive" ] || continue
  if [ -f "${archive}.sha256" ]; then
    [ "$(awk '{print $1; exit}' "${archive}.sha256")" = "$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$archive")" ] ||
      { printf 'build-update-site: %s does not match its .sha256\n' "$archive" >&2; exit 65; }
  fi
  cp "$archive" "$out/stable/$version/"
  artifacts+=(--artifact "$kind=$out/stable/$version/$(basename "$archive")")
done
manifest="$out/stable/update-manifest.json"
notes_args=(); [ -z "$notes" ] || notes_args=(--notes-file "$notes")
"$core" update make-manifest --version "$version" --sequence "$sequence" --base-url "$base_url" \
  --valid-days "$valid_days" "${artifacts[@]}" "${notes_args[@]+"${notes_args[@]}"}" >"$manifest"
minisign -S -s "$key" -m "$manifest" -t "memthena-update sequence $sequence version $version"
# Check the signed result with the same code the CLI runs.
if [ -n "$pubkey" ]; then
  MEMTHENA_UPDATE_PUBKEY="$pubkey" "$core" update verify-files --manifest "$manifest" --artifacts-dir "$out/stable/$version"
else
  "$core" update verify-files --manifest "$manifest" --artifacts-dir "$out/stable/$version"
fi
printf 'update-site=ok version=%s sequence=%s out=%s\n' "$version" "$sequence" "$out"
printf 'deploy (manual, needs approval): npx wrangler pages deploy %s --project-name memthena\n' "$out"
