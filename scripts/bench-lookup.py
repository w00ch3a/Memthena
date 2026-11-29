#!/usr/bin/env python3
"""Lookup benchmark for LLM-Brain / Memthena (synthetic or copied vaults only).

  bench-lookup.py gen OUT --records N [--projects P] [--seed S]
      Build a synthetic vault (OUT/vault) plus workspace (OUT/workspace) with
      N canonical records in proj_bench and a few records in P-1 side projects.
      Mix: claims, topics, procedures, references, computations; proposed,
      cold, restricted, superseded, expired and linked records; Zipf text.
  bench-lookup.py run --cli CLI --dir OUT --label L [--warm N] [--cold N]
      [--count] [--commands a,b] [--stale]
      Time every lookup command (search, hybrid search, explain search, pack,
      bridge recall, browse show, brief, MCP brain_search) cold and warm and
      print/write p50/p95. Cold = page cache for the vault and CLI evicted
      (posix_fadvise DONTNEED) and an empty XDG cache. --count adds one
      LD_PRELOAD-counted run per command: processes started, vault file
      opens, embedder model loads.
  bench-lookup.py equiv --cli-a A --cli-b B --dir OUT [--queries N]
      Run the same query set through two CLIs and require byte-identical
      output (tmp paths and timestamps normalised).
  bench-lookup.py table A.json B.json
      Before/after markdown table.

Never point this at a live vault: `run` and `equiv` refuse a vault without
the .bench-vault marker unless --i-copied-this is given (a copy, not the original).
"""
import argparse, hashlib, json, os, random, re, shutil, statistics, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOMAIN = ("harbour ferry tide timetable deploy kernel cache lock index search doctor capture vault nas share "
          "latency backup router model embed release rollback plugin hermes codex gateway pi smartypants "
          "lexical hybrid vector rerank pack recall brief audit custody secret scope review proposal supersede "
          "conflict evidence lineage reflection episode procedure topic claim reference computation registry "
          "migration schema okf frontmatter wikilink graph manifest generation signature watcher daemon").split()
SYL = "ka lo mi ru te sa no ve di pa zu ri on el an ta ko be gu fi".split()

def pseudo_vocab(n, rng):
    out, seen = [], set(DOMAIN)
    while len(out) < n:
        w = "".join(rng.choice(SYL) for _ in range(rng.randint(2, 4)))
        if w not in seen:
            seen.add(w); out.append(w)
    return DOMAIN + out

def zipf_words(rng, vocab, k, weights):
    return rng.choices(vocab, weights=weights, k=k)

KINDS = [("claims", "Claim", 70), ("topics", "Topic", 10), ("procedures", "Procedure", 8),
         ("references", "Reference", 7), ("computations", "Computation", 5)]

def cli_run(cli, root, *args, env=None, cwd=None, check=True):
    return subprocess.run([cli, "--root", str(root), *args], capture_output=True, text=True, env=env, cwd=cwd, check=check)

def gen(a):
    out = Path(a.out).resolve(); rng = random.Random(a.seed)
    if out.exists(): shutil.rmtree(out)
    vault, ws = out / "vault", out / "workspace"
    cli = str(Path(a.cli).resolve()) if a.cli else str(HERE.parent / "bin" / "llm-brain")
    vocab = pseudo_vocab(4000, rng); weights = [1.0 / (i + 1) ** 1.05 for i in range(len(vocab))]
    projects = [("proj_bench", a.records)] + [(f"proj_side{i:02d}", rng.randint(5, 30)) for i in range(1, a.projects)]
    queries = []
    for pid, n in projects:
        w = ws / pid; w.mkdir(parents=True)
        subprocess.run(["git", "-C", str(w), "init", "-q"], check=True)
        cli_run(cli, vault, "project", "ensure", str(w), "--id", pid)
        pdir = vault / "projects" / pid
        ids = []
        for i in range(n):
            folder, typ, _ = rng.choices(KINDS, weights=[k[2] for k in KINDS])[0]
            rid = f"{folder[:3]}-{i:05d}"; ids.append((folder, rid))
            title_words = zipf_words(rng, vocab, rng.randint(3, 7), weights)
            title = " ".join(title_words).capitalize() + f" {i}"
            fm = [f"type: {typ}", f"title: {title}", "status: stable", f"brain_project_id: {pid}", f"brain_claim_id: {rid}"]
            r = rng.random()
            fm.append("brain_review_state: " + ("proposed" if r < 0.12 else "approved"))
            s = rng.random()
            fm.append("brain_sensitivity: " + ("restricted" if s < 0.04 else "public" if s < 0.10 else "internal"))
            if rng.random() < 0.05: fm.append("brain_loading_temperature: cold")
            fm += ["brain_source_authority: " + rng.choice(["repository", "user", "agent"]), "brain_schema_version: 3",
                   f"last_validated_at: 2026-{rng.randint(1, 11):02d}-{rng.randint(1, 28):02d}T00:00:00Z",
                   "description: " + " ".join(zipf_words(rng, vocab, 12, weights))]
            if rng.random() < a.provenance:
                # Real captures: claim -> review://claim_X -> episode://E -> sources/<sha>-name.md
                h = "%012x" % rng.getrandbits(48); day = f"2026{rng.randint(7, 11):02d}{rng.randint(1, 28):02d}"
                eid = f"episode_{day}_{h}"; cid = f"claim_{h}"
                src_body = " ".join(zipf_words(rng, vocab, 80, weights)) + "\n"
                sha = hashlib.sha256(src_body.encode()).hexdigest(); src = f"sources/{sha}-note-{i}-md.md"
                (pdir / "sources").mkdir(exist_ok=True); (pdir / src).write_text(src_body, encoding="utf-8")
                ed = pdir / "episodes" / f"{day[:4]}-{day[4:6]}-{day[6:]}"; ed.mkdir(parents=True, exist_ok=True)
                (ed / f"{eid}.md").write_text(f"---\ntype: Episode\ntitle: \"Ingested note {i}\"\nbrain_project_id: {pid}\nbrain_episode_id: {eid}\nbrain_scope: project\nbrain_source_ref: \"{src}\"\nbrain_source_hash_sha256: {sha}\nbrain_review_state: captured\n---\n{src_body}", encoding="utf-8")
                (pdir / "review").mkdir(exist_ok=True)
                (pdir / "review" / f"{cid}.md").write_text(f"---\ntype: Claim\ntitle: \"{title}\"\nbrain_candidate_id: {cid}\nbrain_sensitivity: internal\nbrain_provenance: \"episode://{eid}\"\nbrain_source_ref: \"{src}\"\nbrain_source_hash_sha256: {sha}\nbrain_project_id: {pid}\nbrain_review_state: approved\n---\n{title}\n", encoding="utf-8")
                fm += [f'brain_provenance: "review://{cid}"', f'brain_source_ref: "{src}"', f"brain_source_hash_sha256: {sha}"]
                for _ in range(a.extra_episodes):
                    h2 = "%012x" % rng.getrandbits(48); e2 = f"episode_{day}_{h2}"
                    (ed / f"{e2}.md").write_text(f"---\ntype: Episode\ntitle: \"Session {h2}\"\nbrain_project_id: {pid}\nbrain_episode_id: {e2}\nbrain_scope: project\nbrain_review_state: captured\n---\n" + " ".join(zipf_words(rng, vocab, 120, weights)) + "\n", encoding="utf-8")
            if i > 0 and rng.random() < 0.05:
                fm.append(f"brain_supersedes: {ids[rng.randrange(len(ids) - 1)][1]}")
            if rng.random() < 0.03: fm.append("brain_valid_to: 2025-01-01T00:00:00Z")
            body = " ".join(zipf_words(rng, vocab, rng.randint(60, 300), weights))
            links = " ".join(f"[[{ids[rng.randrange(len(ids))][1]}]]" for _ in range(rng.randint(0, 3)))
            d = pdir / "okf" / folder; d.mkdir(parents=True, exist_ok=True)
            (d / f"{rid}.md").write_text("---\n" + "\n".join(fm) + f"\n---\n# {title}\n\n{body}\n\n{links}\n", encoding="utf-8")
            if pid == "proj_bench" and len(queries) < 40 and rng.random() < 0.2:
                kind = len(queries) % 4
                if kind == 0: q = " ".join(title_words[:3])
                elif kind == 1: q = rid
                elif kind == 2: q = " ".join(zipf_words(rng, DOMAIN, 3, None))
                else: q = " ".join(body.split()[5:9])
                queries.append(q)
        env = dict(os.environ, MEMTHENA_EMBED="1")
        cli_run(cli, vault, "index", "build", pid, env=env)
    (vault / ".bench-vault").write_text("synthetic\n")
    (out / "queries.json").write_text(json.dumps(queries, indent=0))
    total = sum(n for _, n in projects)
    print(f"vault={vault} projects={len(projects)} records={total} bench_records={a.records} queries={len(queries)}")

# ----------------------------------------------------------------- running
def evict(paths):
    for root in paths:
        for dp, dn, fn in os.walk(root):
            for f in fn:
                try:
                    fd = os.open(os.path.join(dp, f), os.O_RDONLY)
                    os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED); os.close(fd)
                except OSError:
                    pass

def commands(cli, out, project, query, qfile):
    ws = str(Path(out) / "workspace" / project)
    hyb = {"MEMTHENA_EMBED": "1"}
    return {
        "search": ([cli, "--root", "VAULT", "search", project, query, "--limit", "8"], {}),
        "search-hybrid": ([cli, "--root", "VAULT", "search", project, query, "--limit", "8", "--strategy", "hybrid", "--vector-gate", "always"], hyb),
        "search-explain": ([cli, "--root", "VAULT", "search", project, query, "--limit", "8", "--explain"], {}),
        "pack": ([cli, "--root", "VAULT", "pack", "build", project, "--task", query, "--agent", "bench", "--budget-tokens", "1200"], {}),
        "recall": ([cli, "--root", "VAULT", "bridge", "recall", "--source-root", ws, "--project-id", project, "--query-file", qfile, "--budget-tokens", "4000"], hyb),
        "browse-show": ([cli, "--root", "VAULT", "browse", "show", project, "okf"], {}),
        "brief": ([cli, "--root", "VAULT", "brief", project, "--max-bytes", "4000"], {}),
    }

def check_vault(vault, ok):
    if not (Path(vault) / ".bench-vault").exists() and not ok:
        sys.exit(f"refusing: {vault} has no .bench-vault marker (pass --i-copied-this for a copy)")

def one(argv, env, vault):
    argv = [str(vault) if x == "VAULT" else x for x in argv]
    t = time.perf_counter(); p = subprocess.run(argv, capture_output=True, text=True, env=env); dt = time.perf_counter() - t
    return dt, p

def mcp_session(cli, vault, project, queries, env, n):
    """Persistent MCP server (how hosts use it); time each brain_search call."""
    p = subprocess.Popen([cli, "--root", str(vault), "mcp", "serve", "--read-only", "--project-id", project], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env)
    def rpc(i, method, params):
        p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params}) + "\n"); p.stdin.flush()
        return json.loads(p.stdout.readline())
    rpc(0, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}})
    times = []
    for i in range(n):
        t = time.perf_counter(); r = rpc(i + 1, "tools/call", {"name": "brain_search", "arguments": {"query": queries[i % len(queries)], "project_id": project}}); times.append(time.perf_counter() - t)
        if "error" in r or r.get("result", {}).get("isError"):
            times[-1] = float("nan")
    p.stdin.close(); p.wait(timeout=30)
    return times

def pct(xs, q):
    xs = sorted(x for x in xs if x == x)
    if not xs: return float("nan")
    k = (len(xs) - 1) * q; f = int(k); c = min(f + 1, len(xs) - 1)
    return xs[f] + (xs[c] - xs[f]) * (k - f)

def run(a):
    out = Path(a.dir).resolve(); vault = Path(a.vault).resolve() if a.vault else out / "vault"
    check_vault(vault, a.i_copied_this)
    cli = str(Path(a.cli).resolve()); project = a.project
    queries = json.loads((out / "queries.json").read_text()) if (out / "queries.json").exists() else ["search index cache"]
    queries = queries[: a.queries]
    scratch = Path(tempfile.mkdtemp(prefix="lb-bench-"))
    base_env = dict(os.environ); base_env.pop("MEMTHENA_EMBED", None); base_env["XDG_CACHE_HOME"] = str(scratch / "xdg"); base_env["TMPDIR"] = str(scratch)
    # HOME stays real: the OKF runtime (PyYAML) may live in the user site.
    results = {"label": a.label, "cli": cli, "vault": str(vault), "project": project, "commands": {}}
    wanted = a.commands.split(",") if a.commands else None
    cli_dir = Path(cli).resolve().parent.parent
    names = list(commands(cli, out, project, "x", "x").keys()) + ["mcp-search"]
    for name in names:
        if wanted and name not in wanted: continue
        rec = {"cold": [], "warm": [], "rc": []}
        if name == "mcp-search":
            for c in range(a.cold):
                shutil.rmtree(scratch / "xdg", ignore_errors=True); evict([vault, cli_dir])
                rec["cold"] += mcp_session(cli, vault, project, queries[c:], base_env, 1)
            rec["warm"] = mcp_session(cli, vault, project, queries, base_env, a.warm)
        else:
            for i in range(a.cold + a.warm):
                q = queries[i % len(queries)]; qf = scratch / "q.txt"; qf.write_text(q + "\n")
                argv, extra = commands(cli, out, project, q, str(qf))[name]
                env = dict(base_env, **extra)
                if i < a.cold:
                    shutil.rmtree(scratch / "xdg", ignore_errors=True); evict([vault, cli_dir])
                dt, p = one(argv, env, vault)
                rec["cold" if i < a.cold else "warm"].append(dt); rec["rc"].append(p.returncode)
                if p.returncode not in (0, 1) and i == 0:
                    print(f"  {name}: rc={p.returncode} {p.stderr.strip()[-300:]}", file=sys.stderr)
        if a.count and name != "mcp-search":
            q = queries[0]; qf = scratch / "q.txt"; qf.write_text(q + "\n")
            argv, extra = commands(cli, out, project, q, str(qf))[name]
            log = scratch / "count.log"; log.unlink(missing_ok=True)
            env = dict(base_env, **extra, LD_PRELOAD=str(Path(a.shim).resolve()), LBCOUNT_LOG=str(log))
            one(argv, env, vault)
            lines = log.read_text(errors="replace").splitlines() if log.exists() else []
            vs = str(vault)
            rec["procs"] = sum(1 for l in lines if l.startswith("E "))
            rec["python_starts"] = sum(1 for l in lines if l.startswith("E ") and "python" in l)
            rec["vault_opens"] = sum(1 for l in lines if l.startswith("O ") and vs in l)
            rec["model_loads"] = sum(1 for l in lines if l.startswith("O ") and l.endswith(".bin") and "lbembed" in l)
        rec["cold_p50"], rec["cold_p95"] = pct(rec["cold"], .5), pct(rec["cold"], .95)
        rec["warm_p50"], rec["warm_p95"] = pct(rec["warm"], .5), pct(rec["warm"], .95)
        results["commands"][name] = rec
        extra = "" if "procs" not in rec else f"  procs={rec['procs']} py={rec['python_starts']} vault_opens={rec['vault_opens']} model_loads={rec['model_loads']}"
        print(f"{a.label:12s} {name:15s} cold p50={rec['cold_p50']*1000:8.0f}ms p95={rec['cold_p95']*1000:8.0f}ms  warm p50={rec['warm_p50']*1000:8.0f}ms p95={rec['warm_p95']*1000:8.0f}ms{extra}", flush=True)
    if a.json:
        Path(a.json).write_text(json.dumps(results, indent=1))
    shutil.rmtree(scratch, ignore_errors=True)

# ------------------------------------------------------------ equivalence
NORM = [(re.compile(r"/[^\s\t]*?/(llm-brain|lb-bench|tmp)[^\s\t]*?\.[A-Za-z0-9]{6,}"), "<TMP>"),
        (re.compile(r"\b20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z\b"), "<TS>"),
        (re.compile(r"\b20\d\d\d\d\d\dT\d\d\d\d\d\dZ\b"), "<TS>"),
        (re.compile(r"\b(pack|ctx|req|recall|run)_[0-9A-Za-z_]{6,}\b"), "<ID>"),
        (re.compile(r"(elapsed|took|duration)[_a-z]*=[0-9.]+m?s?"), r"\1=<T>")]

def normalise(s, cli):
    s = s.replace(str(Path(cli).resolve().parent.parent), "<REPO>")
    for r, t in NORM: s = r.sub(t, s)
    return s

def equiv(a):
    out = Path(a.dir).resolve(); vault = Path(a.vault).resolve() if a.vault else out / "vault"
    check_vault(vault, a.i_copied_this)
    queries = json.loads((out / "queries.json").read_text())[: a.queries]
    if a.extra_queries: queries += json.loads(Path(a.extra_queries).read_text())
    scratch = Path(tempfile.mkdtemp(prefix="lb-equiv-"))
    fails = checks = 0
    for qi, q in enumerate(queries):
        qf = scratch / "q.txt"; qf.write_text(q + "\n")
        outs = []
        # --repeat-b N runs CLI B N times (e.g. resident service: miss then hits); each run is compared with A.
        for cli in [a.cli_a] + [a.cli_b] * max(1, a.repeat_b):
            cli = str(Path(cli).resolve()); res = {}
            env = dict(os.environ, XDG_CACHE_HOME=str(scratch / ("xdg-" + str(hash(cli)))), TMPDIR=str(scratch))
            env.pop("MEMTHENA_EMBED", None)
            cmds = commands(cli, out, a.project, q, str(qf))
            variants = dict(cmds)
            variants["search-proposed-cold"] = ([cli, "--root", "VAULT", "search", a.project, q, "--limit", "20", "--include-proposed", "--include-cold"], {})
            variants["search-principal"] = ([cli, "--root", "VAULT", "search", a.project, q, "--limit", "20", "--principal", "agent:bench"], {})
            variants["search-current"] = ([cli, "--root", "VAULT", "search", a.project, q, "--limit", "10", "--intent", "current_state", "--explain"], {})
            variants["search-graph"] = ([cli, "--root", "VAULT", "search", a.project, q, "--limit", "10", "--expand-graph", "--explain"], {})
            for name, (argv, extra) in variants.items():
                if name in ("browse-show", "brief") and qi > 0: continue
                if a.only and name not in a.only.split(","): continue
                packs = vault / "projects" / a.project / "context-packs"
                before = set(packs.glob("*")) if name == "pack" and packs.is_dir() else set()
                _, p = one(argv, dict(env, **extra), vault)
                body = p.stdout
                if name == "pack":
                    m = re.search(r"file=(\S+)", body)
                    if m and Path(m.group(1)).is_file(): body += "\n" + Path(m.group(1)).read_text()
                    # Pack build writes into the (bench) vault; drop what this side created so
                    # the other CLI starts from the same state (else ok vs idempotent).
                    for created in (set(packs.glob("*")) if packs.is_dir() else set()) - before:
                        if created.is_file(): created.unlink()
                res[name] = (p.returncode, normalise(body, cli), normalise(p.stderr, cli))
            outs.append(res)
        for run, other in enumerate(outs[1:], 1):
          for name in outs[0]:
            checks += 1
            if outs[0][name] != other.get(name):
                fails += 1
                print(f"DIFF q{qi} run{run} {name!r}: query={q!r}")
                if a.verbose and name in other:
                    import difflib
                    for i, part in enumerate(("rc", "stdout", "stderr")):
                        if outs[0][name][i] != other[name][i]:
                            print("\n".join(list(difflib.unified_diff(str(outs[0][name][i]).splitlines(), str(other[name][i]).splitlines(), part + "-a", part + "-b", lineterm=""))[:40]))
    shutil.rmtree(scratch, ignore_errors=True)
    print(f"equivalence: {checks - fails}/{checks} identical across {len(queries)} queries")
    return 1 if fails else 0

def table(a):
    A = json.loads(Path(a.before).read_text()); B = json.loads(Path(a.after).read_text())
    ms = lambda x: "–" if x != x else (f"{x*1000:.0f} ms" if x < 10 else f"{x:.1f} s")
    print(f"| Command | Before cold p50/p95 | After cold p50/p95 | Before warm p50/p95 | After warm p50/p95 | Warm p50 speed-up |")
    print("|---|---|---|---|---|---|")
    for k, b in A["commands"].items():
        n = B["commands"].get(k)
        if not n: continue
        sp = b["warm_p50"] / n["warm_p50"] if n["warm_p50"] else float("nan")
        print(f"| {k} | {ms(b['cold_p50'])} / {ms(b['cold_p95'])} | {ms(n['cold_p50'])} / {ms(n['cold_p95'])} | {ms(b['warm_p50'])} / {ms(b['warm_p95'])} | {ms(n['warm_p50'])} / {ms(n['warm_p95'])} | {sp:.1f}× |")

def main():
    ap = argparse.ArgumentParser(); sub = ap.add_subparsers(dest="cmd", required=True)
    g = sub.add_parser("gen"); g.add_argument("out"); g.add_argument("--records", type=int, default=600); g.add_argument("--projects", type=int, default=29); g.add_argument("--seed", type=int, default=1130); g.add_argument("--cli"); g.add_argument("--provenance", type=float, default=0.8); g.add_argument("--extra-episodes", type=int, default=3)
    r = sub.add_parser("run")
    for p in (r,):
        p.add_argument("--cli", required=True); p.add_argument("--dir", required=True); p.add_argument("--vault"); p.add_argument("--project", default="proj_bench")
        p.add_argument("--label", default="run"); p.add_argument("--warm", type=int, default=10); p.add_argument("--cold", type=int, default=3); p.add_argument("--queries", type=int, default=40)
        p.add_argument("--count", action="store_true"); p.add_argument("--shim", default=str(Path(tempfile.gettempdir()) / "lbcount.so")); p.add_argument("--commands"); p.add_argument("--json"); p.add_argument("--i-copied-this", action="store_true")
    e = sub.add_parser("equiv")
    e.add_argument("--cli-a", required=True); e.add_argument("--cli-b", required=True); e.add_argument("--dir", required=True); e.add_argument("--vault"); e.add_argument("--project", default="proj_bench")
    e.add_argument("--queries", type=int, default=40); e.add_argument("--extra-queries"); e.add_argument("--verbose", action="store_true"); e.add_argument("--only", help="comma-separated command names"); e.add_argument("--repeat-b", type=int, default=1); e.add_argument("--i-copied-this", action="store_true")
    t = sub.add_parser("table"); t.add_argument("before"); t.add_argument("after")
    a = ap.parse_args()
    return {"gen": gen, "run": run, "equiv": equiv, "table": table}[a.cmd](a) or 0

if __name__ == "__main__":
    sys.exit(main())
