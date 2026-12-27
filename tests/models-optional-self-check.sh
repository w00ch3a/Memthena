#!/usr/bin/env bash
# Memthena model split: the base package ships the int4 embedder and the
# linear System One fallback only; the 32m model is installed per machine by
# `models install system-one-32m` (checksum-verified, safe layout, atomic) and
# everything falls back to the linear model when it is absent or broken.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cli="$repo_root/bin/memthena"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-models.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'models-optional-self-check: %s\n' "$*" >&2; exit 1; }
unset MEMTHENA_S1_MODELS_DIR LLM_BRAIN_S1_MODELS_DIR MEMTHENA_S1_BACKEND
export XDG_DATA_HOME="$fixture/data"
[ ! -e "$repo_root/models/memthena-s1-32m-int8" ] || fail 'the 32m model must not be in the base models/ folder'
[ -f "$repo_root/models/memthena-s1-lin/memthena-s1-lin.s1lin" ] && [ -f "$repo_root/models/lbembed-v2-int4.bin" ] || fail 'base models missing'
status="$("$cli" models status)"
grep -q 'system_one_32m=absent' <<<"$status" && grep -q 'active=memthena-s1-lin' <<<"$status" && grep -q 'embedder=lbembed-v2-int4' <<<"$status" || fail "status without 32m: $status"
# A fake (tiny) 32m asset in the release layout.
mk_asset() { # dir-name extra
  rm -rf "$fixture/src"; mkdir -p "$fixture/src/$1/tokenizer"
  printf 'not-a-real-onnx' >"$fixture/src/$1/memthena-s1-32m.int8.onnx"
  printf '{"temps": {}}' >"$fixture/src/$1/meta.json"; printf '{}' >"$fixture/src/$1/tokenizer/tokenizer.json"
  COPYFILE_DISABLE=1 tar -czf "$fixture/asset.tar.gz" -C "$fixture/src" "$1"
  (cd "$fixture" && sha256sum asset.tar.gz 2>/dev/null || shasum -a 256 asset.tar.gz) | awk '{print $1 "  asset.tar.gz"}' >"$fixture/asset.tar.gz.sha256"
}
mk_asset memthena-s1-32m-int8
! "$cli" models install system-one-32m --archive "$fixture/asset.tar.gz" --sha256 0000 >/dev/null 2>&1 || fail 'checksum mismatch accepted'
[ ! -e "$XDG_DATA_HOME/llm-brain/models/memthena-s1-32m-int8" ] || fail 'mismatch left files behind'
mk_asset evil; ! "$cli" models install system-one-32m --archive "$fixture/asset.tar.gz" >/dev/null 2>&1 || fail 'unexpected layout accepted'
mk_asset memthena-s1-32m-int8
"$cli" models install system-one-32m --archive "$fixture/asset.tar.gz" | grep -q '^models=installed' || fail 'install failed'
[ -f "$XDG_DATA_HOME/llm-brain/models/memthena-s1-32m-int8/meta.json" ] || fail 'not installed per machine'
grep -q 'system_one_32m=installed' <<<"$("$cli" models status)" || fail 'status does not see the install'
# Broken or runtime-less 32m: System One still loads the linear model (fail-open).
status="$("$repo_root/bin/memthena-core" s1 status)"
grep -q 'system_one_32m=installed' <<<"$status" || fail 'installed_32m'
if python3 -c 'import onnxruntime, tokenizers'; then
  grep -q 'active=memthena-s1-32m-int8' <<<"$status" || fail "status names the installed 32m model: $status"
else
  grep -q 'active=memthena-s1-lin' <<<"$status" || fail 'no linear fallback without the 32m runtime'
fi
printf 'left\tright\n' | "$repo_root/bin/memthena-core" s1 prob dup >/dev/null || fail 'broken 32m install did not fall back to the linear model'
# Download path (release base URL), then remove.
mkdir -p "$fixture/rel/v$(tr -d '[:space:]' <"$repo_root/VERSION")"
v="$(tr -d '[:space:]' <"$repo_root/VERSION")"
cp "$fixture/asset.tar.gz" "$fixture/rel/v$v/llm-brain-$v-system-one-32m.tar.gz"
awk '{print $1}' "$fixture/asset.tar.gz.sha256" >"$fixture/rel/v$v/llm-brain-$v-system-one-32m.tar.gz.sha256"
"$cli" models remove system-one-32m | grep -q 'models=removed' || fail 'remove failed'
grep -q 'active=memthena-s1-lin' <<<"$("$cli" models status)" || fail 'not back on linear after remove'
MEMTHENA_RELEASE_BASE_URL="file://$fixture/rel" "$cli" models install system-one-32m | grep -q '^models=installed' || fail 'download install failed'
! MEMTHENA_RELEASE_BASE_URL="file://$fixture/none" "$cli" models install system-one-32m >/dev/null 2>&1 || fail 'missing asset must fail'
[ -f "$XDG_DATA_HOME/llm-brain/models/memthena-s1-32m-int8/meta.json" ] || fail 'failed download removed the existing install'
# 0.17: the Memthena extractor installs the same way (its own folder and files).
[ ! -e "$repo_root/models/memthena-extractor-int8" ] || fail 'the extractor must not be in the base models/ folder'
grep -q 'extractor=absent' <<<"$("$cli" models status)" || fail "status without extractor: $("$cli" models status)"
mk_ex() { # dir-name
  rm -rf "$fixture/exsrc"; mkdir -p "$fixture/exsrc/$1/tokenizer"
  printf 'not-a-real-onnx' >"$fixture/exsrc/$1/memthena-extractor.int8.onnx"
  printf '{"kinds": []}' >"$fixture/exsrc/$1/meta.json"; printf '{}' >"$fixture/exsrc/$1/tokenizer/tokenizer.json"
  COPYFILE_DISABLE=1 tar -czf "$fixture/ex.tar.gz" -C "$fixture/exsrc" "$1"
  (cd "$fixture" && sha256sum ex.tar.gz 2>/dev/null || shasum -a 256 ex.tar.gz) | awk '{print $1 "  ex.tar.gz"}' >"$fixture/ex.tar.gz.sha256"
}
mk_ex memthena-s1-32m-int8; ! "$cli" models install extractor --archive "$fixture/ex.tar.gz" >/dev/null 2>&1 || fail 'extractor install accepted the wrong folder'
mk_ex memthena-extractor-int8
! "$cli" models install extractor --archive "$fixture/ex.tar.gz" --sha256 0000 >/dev/null 2>&1 || fail 'extractor checksum mismatch accepted'
"$cli" models install extractor --archive "$fixture/ex.tar.gz" | grep -q '^models=installed name=extractor' || fail 'extractor install failed'
grep -q 'extractor=installed' <<<"$("$cli" models status)" || fail 'status does not see the extractor'
cp "$fixture/ex.tar.gz" "$fixture/rel/v$v/llm-brain-$v-extractor.tar.gz"; awk '{print $1}' "$fixture/ex.tar.gz.sha256" >"$fixture/rel/v$v/llm-brain-$v-extractor.tar.gz.sha256"
! MEMTHENA_OFFLINE=1 MEMTHENA_RELEASE_BASE_URL="file://$fixture/rel" "$cli" models install extractor >/dev/null 2>&1 || fail 'offline mode must refuse the download'
"$cli" models remove extractor | grep -q 'models=removed name=extractor' || fail 'extractor remove failed'
grep -q 'extractor=absent' <<<"$("$cli" models status)" || fail 'extractor still listed after remove'
MEMTHENA_RELEASE_BASE_URL="file://$fixture/rel" "$cli" models install extractor | grep -q '^models=installed name=extractor' || fail 'extractor download install failed'
printf 'models-optional-self-check: ok\n'
