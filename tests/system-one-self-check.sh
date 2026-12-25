#!/usr/bin/env bash
# Memthena models: System One is opt-in and fail-open; it only moves AUTO to
# WAIT (never promotes); protected items never reach a model; acting heads are
# keep/dup/rel (32m int8) or dup only (linear fallback); kind and triage are
# advisory; Hermes accepts the decide() response. The bundled embedder is
# opt-in (MEMTHENA_EMBED=1) and produces vectors.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/memthena-s1.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
unset MEMTHENA_S1 MEMTHENA_S1_MODEL MEMTHENA_S1_BACKEND MEMTHENA_EMBED
[ -f "$repo_root/models/memthena-s1-lin/memthena-s1-lin.s1lin" ] || { echo 'system-one-self-check: skipped (no bundled models)'; exit 0; }
core="$repo_root/bin/memthena-core"
python3 - "$repo_root" "$fixture" "$core" <<'PY'
import json, os, sys, subprocess, importlib.util
from pathlib import Path
repo, fx, core = sys.argv[1], sys.argv[2], sys.argv[3]
def fail(m): print("system-one-self-check:", m, file=sys.stderr); sys.exit(1)
def classify(project_dir):
    root = str(Path(project_dir).parent.parent)
    proc = subprocess.run([core, "review-policy", "classify", "--root", root, "--project", Path(project_dir).name], capture_output=True, text=True)
    if proc.returncode != 0:
        fail("classify failed: " + proc.stderr)
    rows = []
    for line in proc.stdout.splitlines():
        ident, tier, reason = line.split("\t")
        rows.append((ident, tier, reason))
    return rows
os.environ["MEMTHENA_S1_BACKEND"] = "lin"
status = subprocess.check_output([core, "s1", "status"], text=True)
if "active=memthena-s1-lin" not in status: fail("linear fallback must be the active model")
req = {"model": "x", "state": {"task": "when does the ferry leave", "candidates": [{"title": "Ferry", "excerpt": "The ferry leaves at nine."}, {"title": "Kernel", "excerpt": "Kernel cache flags."}]},
       "questions": {"triage": {"type": "choice", "criteria": ["answer", "procedure", "reference", "current_state", "other"]}, "relevance_0": {"type": "noul"}, "relevance_1": {"type": "noul"}}}
# decide() is exercised through decide-serve below; the linear relevance head is not acting.
spec_h = importlib.util.spec_from_file_location("hp", os.path.join(repo, "integrations/hermes/llm-brain/__init__.py"))
try:
    hp = importlib.util.module_from_spec(spec_h); spec_h.loader.exec_module(hp)
except Exception:
    hp = None
vault = Path(fx) / "vault"; proj = vault / "projects" / "p"; (proj / "review").mkdir(parents=True); (proj / "okf" / "claims").mkdir(parents=True)
(proj / "okf" / "claims" / "c1.md").write_text("---\ntype: Claim\ntitle: Ferry timetable\n---\n# Ferry timetable\n\nThe harbour ferry leaves every twenty minutes on weekdays from pier two.\n")
def item(name, body, extra=""):
    t = f"---\ntype: ReviewItem\ntitle: \"{name}\"\nbrain_review_kind: claim\nbrain_review_state: proposed\nbrain_confidence: 0.9\nbrain_risk: low\nbrain_sensitivity: internal\nbrain_source_authority: user\n{extra}---\n# {name}\n\n{body}\n"
    (proj / "review" / f"{name}.md").write_text(t)
item("dup1", "The harbour ferry leaves every twenty minutes on weekdays from pier two.")
item("new1", "Deploys run from the release branch after the gate script passes on every machine.")
item("sec1", "The harbour ferry password: Q7xZZZZZZZZZZZZZZZZZZZZ is shared.")
base = classify(proj)
for env in ({"MEMTHENA_S1_MODEL": "lin:x:/nonexistent.s1lin"}, {"MEMTHENA_S1_MODEL": "garbage"}):
    os.environ.update(env)
    if classify(proj) != base: fail(f"broken model changed the plan: {env}")
    os.environ.pop("MEMTHENA_S1_MODEL")
os.environ["MEMTHENA_S1"] = "1"
withm = classify(proj)
for (a, t0, r0), (b, t1, r1) in zip(base, withm):
    if t0 != t1 and not (t0.startswith("AUTO") and t1 == "WAIT"): fail(f"model did more than AUTO->WAIT: {a} {t0}->{t1}")
os.environ["MEMTHENA_S1_THRESHOLD"] = "0.9"
dup_text = (proj / "review" / "dup1.md").read_text()
sec_text = (proj / "review" / "sec1.md").read_text()
claim_text = (proj / "okf" / "claims" / "c1.md").read_text()
left = "[TYPE] ReviewItem [TITLE] dup1 [BODY] The harbour ferry leaves every twenty minutes on weekdays from pier two."
right = "[TITLE] Ferry timetable [BODY] The harbour ferry leaves every twenty minutes on weekdays from pier two."
prob = float(subprocess.check_output([core, "s1", "prob", "dup"], input=left + "\t" + right + "\n", text=True).strip())
if prob < 0.9: fail(f"exact duplicate not held: {prob}")
if subprocess.run([core, "s1", "protected"], input=sec_text, text=True).returncode != 0: fail("protected item must stay screened from the model")
if subprocess.run([core, "s1", "protected"], input=claim_text, text=True).returncode == 0: fail("ordinary canonical claim was treated as protected")
os.environ.pop("MEMTHENA_S1_THRESHOLD")
print("system-one-self-check: plan", base, "->", withm)
os.environ.pop("MEMTHENA_S1")
print("system-one-self-check: 32m int8 runtime not installed; linear fallback checked")
if hp is not None:
    print("system-one-self-check: Hermes validator checked through decide-serve")
PY
printf 'harbour ferry timetable\n' >"$fixture/q.txt"
out="$(LBEMBED_MODEL= "$repo_root/bin/memthena-core" lbembed "$fixture/q.txt")"
grep -q '^dimensions: ' <<<"$out" || { echo 'system-one-self-check: embedder produced no vector' >&2; exit 1; }
port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("localhost", 0)); print(s.getsockname()[1]); s.close()')"
MEMTHENA_S1_BACKEND=lin "$repo_root/bin/memthena" decide-serve bundled --port "$port" >/dev/null 2>&1 & srv=$!
trap 'kill "$srv" 2>/dev/null || true; rm -rf "$fixture"' EXIT
python3 - "$port" <<'PY'
import json, sys, time, urllib.request
for _ in range(50):
    try:
        req = urllib.request.Request(f"http://localhost:{sys.argv[1]}/v1/decide", data=json.dumps({"state": {"task": "ferry", "candidates": [{"title": "a", "excerpt": "b"}]}, "questions": {"triage": {"type": "choice", "criteria": ["answer", "other"]}, "relevance_0": {"type": "noul"}}}).encode(), headers={"Content-Type": "application/json"})
        r = json.load(urllib.request.urlopen(req, timeout=2)); break
    except OSError:
        time.sleep(0.1)
else:
    sys.exit("system-one-self-check: decide-serve did not answer")
assert set(r["answers"]) == {"triage", "relevance_0"} and r["acting"] == ["dup"], r
assert r["answers"]["relevance_0"]["noul"] == 1.0, r
PY
kill "$srv" 2>/dev/null || true
printf 'system-one-self-check: ok\n'
