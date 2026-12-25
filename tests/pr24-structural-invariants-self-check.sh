#!/usr/bin/env bash
# Structural invariants from PR #24 review (0003-1, 0003-2, 0003-3, 0003-5,
# 0004-A, 0004-B, 0004-C). Each check fails on 418b2fe and passes on the fix.
set -euo pipefail

repo_root="${PR24_TEST_REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)}"
only=""
if [ "${1:-}" = "--only" ]; then
  only="${2:-}"
fi

cli="$repo_root/bin/memthena"
core="$repo_root/bin/memthena-core"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-pr24-inv.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
fail() { printf 'pr24-structural-invariants: %s\n' "$*" >&2; exit 1; }
want() { [ -z "$only" ] || [ "$only" = "$1" ]; }

# ---- 0003-1: escaping leaf symlink & fail-open fallback ----------------------
if want 0003-1; then
  (
    SCRIPT_DIR="$repo_root/bin"
    eval "$(sed -n '/^core_platform() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^core_parser_bin() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^canonical_path() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^vault_ondisk() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^vault_rel() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^bridge_sources_meta() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^bridge_cached_sources_meta() {/,/^}/p' "$cli")"
    eval "$(grep '^EVIDENCE_SOURCES_META_HEADER=' "$cli")"
    EVIDENCE_VIEW_VERSION="$(sed -n 's/^EVIDENCE_VIEW_VERSION="\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$cli" | head -1)"
    dir="$fixture/t0003_1/vault"
    outside="$fixture/t0003_1/outside"
    mkdir -p "$dir/sources" "$dir/indexes" "$outside"
    index_home() { IXD="$dir"; }
    printf 'secret\n' >"$outside/secret.md"
    printf -- '---\ntitle: OK\nbrain_principal: bob\n---\nhi\n' >"$dir/sources/ok.md"
    ln -s "$outside/secret.md" "$dir/sources/evil-leaf.md"
    ln -s "$dir/sources/does-not-exist.md" "$dir/sources/dangling.md"

    # Bash vault_rel must reject escaping leaf symlink, dangling, ., .., sources/..
    if vault_rel "$dir" "$dir/sources/evil-leaf.md" >"$fixture/t0003_1/out"; then
      fail "0003-1: Bash vault_rel accepted escaping leaf symlink: $(cat "$fixture/t0003_1/out")"
    fi
    for bad in "$dir/." "$dir/.." "$dir/sources/.." "$dir/sources/dangling.md"; do
      if vault_rel "$dir" "$bad" >"$fixture/t0003_1/out"; then
        fail "0003-1: Bash vault_rel accepted $bad"
      fi
    done

    # bridge_sources_meta with Python present must not fall back to Bash after Python rc=1
    printf '%s\n' "$dir/sources/evil-leaf.md" >"$fixture/t0003_1/evil.list"
    if bridge_sources_meta "$dir" "$fixture/t0003_1/evil.list" >"$fixture/t0003_1/meta"; then
      fail "0003-1: bridge_sources_meta returned rc=0 on escaping leaf symlink: $(cat "$fixture/t0003_1/meta")"
    fi
    if bridge_cached_sources_meta "$dir" "$fixture/t0003_1/evil.list" >"$fixture/t0003_1/cmeta"; then
      fail "0003-1: bridge_cached_sources_meta returned rc=0 on escaping leaf symlink: $(cat "$fixture/t0003_1/cmeta")"
    fi

    # bridge_cached_sources_meta must propagate non-zero exit on dangling symlink
    printf '%s\n' "$dir/sources/dangling.md" >"$fixture/t0003_1/dang.list"
    if bridge_cached_sources_meta "$dir" "$fixture/t0003_1/dang.list" >"$fixture/t0003_1/dmeta"; then
      fail "0003-1: bridge_cached_sources_meta discarded non-zero exit on dangling symlink"
    fi

    # Bash fallback when Python unavailable still works for valid in-vault file and rejects escaping symlink
    printf '%s\n' "$dir/sources/ok.md" >"$fixture/t0003_1/ok.list"
    out_fb="$(OKF_PYTHON=/nonexistent/python3 bridge_sources_meta "$dir" "$fixture/t0003_1/ok.list")" || fail "0003-1: Bash fallback failed on valid file"
    case "$out_fb" in "sources/ok.md"*) ;; *) fail "0003-1: unexpected Bash fallback output: $out_fb" ;; esac
    if OKF_PYTHON=/nonexistent/python3 bridge_sources_meta "$dir" "$fixture/t0003_1/evil.list" >"$fixture/t0003_1/fb_evil"; then
      fail "0003-1: Bash fallback accepted escaping leaf symlink"
    fi
  )
  printf '0003-1 ok\n'
fi

# ---- 0003-2: bridge_cached_sources_meta unanchored substr collision ----------
if want 0003-2; then
  (
    SCRIPT_DIR="$repo_root/bin"
    eval "$(sed -n '/^core_platform() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^core_parser_bin() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^canonical_path() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^vault_ondisk() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^vault_rel() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^bridge_sources_meta() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^bridge_cached_sources_meta() {/,/^}/p' "$cli")"
    eval "$(grep '^EVIDENCE_SOURCES_META_HEADER=' "$cli")"
    EVIDENCE_VIEW_VERSION="$(sed -n 's/^EVIDENCE_VIEW_VERSION="\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$cli" | head -1)"
    cola="$fixture/t0003_2/cola"
    colb="$fixture/t0003_2/colb"
    mkdir -p "$cola/sources" "$cola/indexes" "$colb/sources"
    index_home() { IXD="$cola"; }
    printf -- '---\ntitle: Cola\nbrain_principal: bob\n---\ncola\n' >"$cola/sources/x.md"
    printf -- '---\ntitle: Colb\nbrain_principal: alice\n---\ncolb\n' >"$colb/sources/x.md"

    printf '%s\n' "$cola/sources/x.md" >"$fixture/t0003_2/cola.list"
    bridge_cached_sources_meta "$cola" "$fixture/t0003_2/cola.list" >"$fixture/t0003_2/seed" || fail "0003-2: seed failed"
    grep -Fq 'sources/x.md' "$fixture/t0003_2/seed" || fail "0003-2: seed missing row"

    # Same-length foreign sibling must fail closed and NOT hit cola cache
    printf '%s\n' "$colb/sources/x.md" >"$fixture/t0003_2/colb.list"
    if bridge_cached_sources_meta "$cola" "$fixture/t0003_2/colb.list" >"$fixture/t0003_2/hit"; then
      fail "0003-2: foreign sibling colb hit cola cache: $(cat "$fixture/t0003_2/hit")"
    fi

    # Doubled-slash in-vault path must canonicalise and hit cola cache
    printf '%s\n' "$cola//sources/x.md" >"$fixture/t0003_2/slash.list"
    bridge_cached_sources_meta "$cola" "$fixture/t0003_2/slash.list" >"$fixture/t0003_2/slash_out" || fail "0003-2: doubled-slash valid path failed"
    grep -Fq 'sources/x.md' "$fixture/t0003_2/slash_out" || fail "0003-2: doubled-slash valid path missed cache"
  )
  printf '0003-2 ok\n'
fi

# ---- 0003-3: vault_rel, core prep outside-file check, evidence rebuild ----
if want 0003-3; then
  python3 - "$repo_root" "$fixture/t0003_3" <<'PY' || exit 1
import os, subprocess, sys
from pathlib import Path

repo_root, base_str = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(repo_root, "lib"))
import core_yaml as vault_path

base = Path(base_str)
root = base / "vault"
outside = base / "outside"
(root / "sources").mkdir(parents=True)
(root / "okf" / "claims").mkdir(parents=True)
outside.mkdir(parents=True)
secret = outside / "secret.md"
secret.write_text("---\ntitle: Secret\n---\nOUTSIDE-SECRET-MARKER\n", encoding="utf-8")
dangling = root / "sources" / "dangling.md"
dangling.symlink_to(root / "sources" / "nope.md")
(root / "okf" / "claims" / "leak.md").symlink_to(secret)
(root / "okf" / "claims" / "inside.md").write_text(
    "---\ntype: Claim\ntitle: Inside\nstatus: stable\n---\n# Inside\n\nharbour ferry\n",
    encoding="utf-8",
)

# 3a: vault_rel must reject root, root/., root/sources/.., missing, dangling
for bad in (root, root / ".", root / "sources" / "..", root / "sources" / "nope.md", dangling):
    try:
        got = vault_path.vault_rel(root, bad)
    except ValueError:
        continue
    raise SystemExit(f"0003-3: vault_rel accepted {bad!r} -> {got!r}")

# 3b: core prep must not read a symlink that leaves the vault
core = os.environ.get("MEMTHENA_CORE_BIN") or str(Path(repo_root) / "bin" / "memthena-core")
out_dir = base / "out"
out_dir.mkdir()
proc = subprocess.run(
    [core, "prep", "--project-dir", str(root), "--out-dir", str(out_dir), "--query", "harbour", "--now", "2026-12-25T00:00:00Z"],
    capture_output=True,
    text=True,
)
assert proc.returncode == 0, f"0003-3: core prep failed: {proc.stderr}"
blob = ""
for path in out_dir.rglob("*"):
    if path.is_file():
        blob += path.read_text(encoding="utf-8", errors="replace")
if "OUTSIDE-SECRET-MARKER" in blob or "leak.md" in blob:
    raise SystemExit("0003-3: core prep included an outside-vault symlink")
if "inside.md" not in blob:
    raise SystemExit("0003-3: core prep missed the in-vault record")

# 3c: the core evidence rebuild must key batch embeddings via vault_real
ev_src = (Path(repo_root) / "core" / "src" / "evidence.rs").read_text(encoding="utf-8")
assert "vault_real(Path::new(path))" in ev_src, "0003-3: evidence rebuild does not key batch stdout via vault_real"
assert "blocks.get(&vault_real(view))" in ev_src, "0003-3: evidence rebuild does not look up view via vault_real"
print("0003-3 ok")
PY
fi

# ---- 0003-5: quick-gate bare sed -i lint -------------------------------------
if want 0003-5; then
  python3 - "$repo_root/scripts/quick-gate.sh" "$fixture/t0003_5" <<'PY' || exit 1
import os, re, subprocess, sys
from pathlib import Path

qg = Path(sys.argv[1]).read_text(encoding="utf-8")
work = Path(sys.argv[2])
for d in ("tests", "bin", "lib", "scripts"):
    (work / d).mkdir(parents=True)

# Extract the bare sed -i check snippet between its marker and "no bare sed -i"
start = qg.find("# Bare")
end = qg.find("printf 'quick-gate: no bare sed -i")
assert start != -1 and end != -1, "0003-5: could not locate bare sed -i block in quick-gate.sh"
snippet = "#!/usr/bin/env bash\nset -euo pipefail\n" + qg[start:end]
runner = work / "run-sed-lint.sh"
runner.write_text(snippet, encoding="utf-8")

# Portable sed -i.bak and comments must pass
(work / "tests/ok.sh").write_text("#!/usr/bin/env bash\n# sed -i comment\nsed -i.bak 's/a/b/' f\n", encoding="utf-8")
r_ok = subprocess.run(["bash", str(runner)], cwd=work, capture_output=True, text=True)
assert r_ok.returncode == 0, f"0003-5: portable sed -i.bak failed: {r_ok.stderr}"

# Non-portable forms in scripts/ must fail
for name, line in (
    ("scripts/bad1.sh", "sed -i'' 's/a/b/' f\n"),
    ("scripts/bad2.sh", "sed -E -i 's/a/b/' f\n"),
    ("scripts/bad3.sh", "sed -i 's/a/b/' f\n"),
):
    target = work / name
    target.write_text("#!/usr/bin/env bash\n" + line, encoding="utf-8")
    r = subprocess.run(["bash", str(runner)], cwd=work, capture_output=True, text=True)
    target.unlink()
    assert r.returncode != 0, f"0003-5: bare sed lint missed {name}: {line!r}"
print("0003-5 ok")
PY
fi

# ---- 0004-A: Bash 3.2 unicode escape fix & lint ------------------------------
if want 0004-A; then
  python3 - "$repo_root" "$fixture/t0004_A" <<'PY' || exit 1
import subprocess, sys
from pathlib import Path

repo = Path(sys.argv[1])
work = Path(sys.argv[2])
for d in ("tests", "bin", "lib", "scripts"):
    (work / d).mkdir(parents=True)

# Case 29 in redteam self-check must not pass literal \u escapes
rt = (repo / "tests/source-aware-revocation-redteam-self-check.sh").read_text(encoding="utf-8")
for line in rt.splitlines():
    if "rt29_capture " in line and "\\u" in line:
        raise SystemExit(f"0004-A: literal \\u still in Case 29: {line}")

# Extract the unicode-escape lint block from quick-gate.sh
qg = (repo / "scripts/quick-gate.sh").read_text(encoding="utf-8")
start = qg.find("# Bash 3.2 leaves")
end = qg.find("printf 'quick-gate: no bash ")
assert start != -1 and end != -1, "0004-A: could not locate bash unicode lint block"
snippet = "#!/usr/bin/env bash\nset -euo pipefail\n" + qg[start:end]
runner = work / "run-u-lint.sh"
runner.write_text(snippet, encoding="utf-8")

for name, line in (
    ("scripts/bad_dollar.sh", "x=$'\\u200e'\n"),
    ("scripts/bad_printf.sh", "printf '%b' '\\u200e'\n"),
    ("tests/bad_quoted.sh", "rt29_capture lrm '\\u200e\\n' 'brain_principal: bob\\n' W\n"),
):
    target = work / name
    target.write_text("#!/usr/bin/env bash\n" + line, encoding="utf-8")
    r = subprocess.run(["bash", str(runner)], cwd=work, capture_output=True, text=True)
    target.unlink()
    assert r.returncode != 0, f"0004-A: unicode lint missed {name}: {line!r}"
print("0004-A ok")
PY
fi

# ---- 0004-B: Default_Ignorable & blank-rendering chars in disclosure keys ----
if want 0004-B; then
  [ -x "$core" ] || fail "0004-B: memthena-core binary missing at $core"
  python3 - "$core" "$fixture/t0004_B" <<'PY' || exit 1
import subprocess, sys
from pathlib import Path

core, base_str = sys.argv[1], sys.argv[2]
base = Path(base_str)
base.mkdir(parents=True)

chars = [
    ("U+2800", "\u2800"),
    ("U+2065", "\u2065"),
    ("U+FFF0", "\ufff0"),
    ("U+FFF8", "\ufff8"),
    ("U+E0000", "\U000e0000"),
    ("U+FFFC", "\ufffc"),
    ("U+1D159", "\U0001d159"),
    ("U+3164", "\u3164"),
    ("U+FFA0", "\uffa0"),
    ("U+200B", "\u200b"),
]
keys = [
    ("brain_principal", "bob"),
    ("brain_owner_only", "true"),
    ("brain_share_scope", "this-owner"),
    ("brain_sensitivity", "private"),
    ("brain_audience", "bob"),
]

files = []
idx = 0
for label, ch in chars:
    for key, val in keys:
        for pos, line in (
            ("before", f"{ch}{key}: {val}"),
            ("inside", f"{key[:6]}{ch}{key[6:]}: {val}"),
            ("after", f"{key}{ch}: {val}"),
        ):
            for kind, body in (
                ("fenced", f"---\n{line}\n---\nsecret\n"),
                ("unfenced", f"{line}\n\nsecret\n"),
            ):
                p = base / f"case_{idx}.md"
                p.write_text(body, encoding="utf-8")
                files.append((f"{label}:{key}:{pos}:{kind}", str(p)))
                idx += 1

# Check via visible-serve for both alice and strict caller
serve_in = "".join(f"alice\t0\t-\t-\t{p}\n" for _, p in files)
serve_in += "".join(f"\t1\t-\t-\t{p}\n" for _, p in files)
proc = subprocess.run([core, "visible-serve"], input=serve_in, capture_output=True, text=True, check=True)
answers = proc.stdout.splitlines()
assert len(answers) == 2 * len(files), f"0004-B: unexpected answer count {len(answers)}"
for i, (desc, _) in enumerate(files):
    if answers[i] != "0":
        raise SystemExit(f"0004-B: leaked to alice ({desc})")
    if answers[len(files) + i] != "0":
        raise SystemExit(f"0004-B: leaked to strict ({desc})")
print(f"0004-B core ok ({len(files)} variants)")
PY

  # End-to-end CLI search check
  vault_b="$fixture/t0004_B/vault"
  ws_b="$fixture/t0004_B/ws"
  mkdir -p "$ws_b"
  MEMTHENA_EMBED=0 "$cli" --root "$vault_b" project ensure "$ws_b" --id proj_leak >/dev/null
  claims_b="$vault_b/projects/proj_leak/okf/claims"
  mkdir -p "$claims_b"
  printf -- '---\ntype: Claim\ntitle: "Public"\nstatus: stable\ngenerated: {by: "human:test", at: "2026-09-01T00:00:00Z"}\nsources: [{resource: "fixture"}]\nbrain_project_id: proj_leak\nbrain_claim_id: public\nbrain_review_state: approved\nbrain_source_authority: human-directive\nbrain_sensitivity: internal\nbrain_schema_version: 3\n---\n# Public\n\nledger QUOKKA public\n' >"$claims_b/public.md"
  printf -- '---\ntype: Claim\ntitle: "Braille"\nstatus: stable\ngenerated: {by: "human:test", at: "2026-09-01T00:00:00Z"}\nsources: [{resource: "fixture"}]\nbrain_project_id: proj_leak\nbrain_claim_id: braille\nbrain_review_state: approved\nbrain_source_authority: human-directive\nbrain_sensitivity: internal\nbrain_\xe2\xa0\x80principal: bob\nbrain_schema_version: 3\n---\n# Braille\n\nledger QUOKKA secret\n' >"$claims_b/braille.md"
  out_b="$(MEMTHENA_EMBED=0 "$cli" --root "$vault_b" search proj_leak 'ledger QUOKKA' --principal alice --strategy lexical)"
  grep -Fq 'public.md' <<<"$out_b" || fail "0004-B: public.md missing from CLI search"
  if grep -Fq 'braille.md' <<<"$out_b"; then
    fail "0004-B: braille.md leaked in CLI search: $out_b"
  fi
  printf '0004-B ok\n'
fi

# ---- 0004-C: Retraction-ID case folding across Rust, Python, Bash ------------
if want 0004-C; then
  vault_c="$fixture/t0004_C/vault"
  ws_c="$fixture/t0004_C/ws"
  mkdir -p "$ws_c"
  MEMTHENA_EMBED=0 "$cli" --root "$vault_c" project ensure "$ws_c" --id proj_rcase >/dev/null
  pdir_c="$vault_c/projects/proj_rcase"
  mkdir -p "$pdir_c/okf/claims" "$pdir_c/okf/retractions"
  printf -- '---\ntype: Claim\ntitle: "Case Claim"\nstatus: stable\ngenerated: {by: "human:test", at: "2026-09-01T00:00:00Z"}\nsources: [{resource: "fixture"}]\nbrain_project_id: proj_rcase\nbrain_claim_id: CaseClaim\nbrain_review_state: approved\nbrain_source_authority: human-directive\nbrain_sensitivity: internal\nbrain_schema_version: 3\n---\n# Case Claim\n\nThe marigold token is MARIGOLD-773.\n' >"$pdir_c/okf/claims/CaseClaim.md"
  printf -- '---\ntype: Retraction\nstatus: stable\nbrain_project_id: proj_rcase\nbrain_retracts: caseclaim\n---\nretracted\n' >"$pdir_c/okf/retractions/caseclaim.md"

  # 1. Rust + CLI search must hide CaseClaim.md
  out_c="$(MEMTHENA_EMBED=0 "$cli" --root "$vault_c" search proj_rcase 'MARIGOLD-773' --principal alice --strategy lexical)"
  if grep -Fq 'MARIGOLD-773' <<<"$out_c" || grep -Fq 'CaseClaim.md' <<<"$out_c"; then
    fail "0004-C: Rust/CLI search returned CaseClaim.md despite caseclaim.md tombstone: $out_c"
  fi

  # 2. Python _plain_effective and _retracted must agree
  python3 - "$repo_root/lib" "$pdir_c" "$pdir_c/okf/claims/CaseClaim.md" <<'PY' || exit 1
import os, sys
sys.path.insert(0, sys.argv[1])
import memory_signals
proj = os.fsencode(sys.argv[2])
claim = os.fsencode(sys.argv[3])
raw = open(claim, "rb").read()
retracted = memory_signals._retraction_names(proj)
assert not memory_signals._plain_effective(raw, claim, retracted), "0004-C: Python _plain_effective missed case-variant tombstone"
assert memory_signals._retracted(proj, claim), "0004-C: Python _retracted missed case-variant tombstone"
PY

  # 3. Bash canonical_file_effective must agree
  (
    eval "$(sed -n '/^retraction_exists() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^canonical_file_effective() {/,/^}/p' "$cli")"
    if canonical_file_effective "$pdir_c" "$pdir_c/okf/claims/CaseClaim.md"; then
      fail "0004-C: Bash canonical_file_effective missed case-variant tombstone"
    fi
  )
  printf '0004-C ok\n'
fi

# ---- 0042-A: symlinked root index_home & pipefail vault_ondisk -------------
if want 0042-A; then
  (
    SCRIPT_DIR="$repo_root/bin"
    eval "$(sed -n '/^core_platform() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^core_parser_bin() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^canonical_path() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^vault_ondisk() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^vault_rel() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^ix_hash() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^index_home() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^index_home_ready() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^bridge_sources_meta() {/,/^}/p' "$cli")"
    eval "$(sed -n '/^bridge_cached_sources_meta() {/,/^}/p' "$cli")"
    eval "$(grep '^EVIDENCE_SOURCES_META_HEADER=' "$cli")"
    EVIDENCE_VIEW_VERSION="$(sed -n 's/^EVIDENCE_VIEW_VERSION="\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$cli" | head -1)"
    real_base="$fixture/t0042_real"
    link_base="$fixture/t0042_link"
    mkdir -p "$real_base/vault/projects/p1/sources" "$fixture/t0042_cache"
    ln -s "$real_base" "$link_base"
    ROOT="$link_base/vault"
    MEMTHENA_CACHE_DIR="$fixture/t0042_cache"
    pdir_link="$ROOT/projects/p1"
    pdir_real="$real_base/vault/projects/p1"
    index_home_ready "$pdir_link"
    ix_link="$IXD"
    index_home "$pdir_real"
    ix_real="$IXD"
    [ "$ix_link" = "$ix_real" ] || fail "0042-A: index_home disagreed across symlinked root: $ix_link vs $ix_real"
    printf -- '---\ntitle: S\nbrain_principal: bob\n---\nhello\n' >"$pdir_link/sources/s1.md"
    printf '%s\n' "$pdir_link/sources/s1.md" >"$fixture/t0042_list"
    bridge_cached_sources_meta "$pdir_link" "$fixture/t0042_list" >/dev/null || fail "0042-A: bridge_cached_sources_meta failed under symlinked root"
    [ -f "$ix_link/indexes/evidence-sources-meta.tsv" ] || fail "0042-A: sources-meta cache was not written under symlinked root"
    # vault_ondisk under pipefail on a directory with many entries (no SIGPIPE fallback break)
    bigdir="$fixture/t0042_big"
    mkdir -p "$bigdir"
    python3 -c 'import os, sys; d=sys.argv[1]; [open(os.path.join(d, f"000_{i:04d}"), "w").close() for i in range(400)]' "$bigdir"
    got="$(vault_ondisk "$bigdir/000_0001")" || fail "0042-A: vault_ondisk failed on numeric filename in large dir"
    [ "$got" = "$(cd "$bigdir" && pwd -P)/000_0001" ] || fail "0042-A: vault_ondisk mismatch: $got"
  )
  printf '0042-A ok\n'
fi

printf 'pr24-structural-invariants self-check passed\n'
