#!/usr/bin/env python3
"""Memthena resident lookup service.

A small per-user process that keeps lookup answers warm in memory and serves
them over a local unix socket (directory 0700, socket 0600).  It never
computes an answer itself: every answer is produced by the normal CLI code
path (the same visibility, scope, owner-only secret, share-scope, retraction,
supersession, provenance and explain rules) and handed to the service by the
CLI that computed it.  A cached answer is only returned to a request with the
same CLI build, arguments, working directory and environment (so principal,
host, task type and every switch are part of the key), and only while:

  * the vault generation token (<root>/.locks/generation, rewritten by every
    locked write command) is unchanged,
  * the periodic mtime/size sweep of the vault has seen no change, and
  * the answer is younger than MEMTHENA_SERVICE_TTL_SECONDS (default 60;
    bounds clock-dependent fields such as validity windows).

Answers live only in this process's memory; nothing from a record is written
to disk or logged.  The only file kept in the user cache folder is a catalogue
of vault file stamps (relative path, mtime, size) used by the sweep.  The
Markdown files stay the single source of truth; stop the service (or delete
the cache folder) and the CLI simply falls back to reading the files.

Subcommands: serve, get, put, status, stop, ping, key.  `get` exits 211 on a
miss (or when the service is absent/unsafe) so callers fall back silently.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import socket
import stat
import sys
import threading
import time

# >>> memthena-compat
# Former LLM_BRAIN_* settings fill unset MEMTHENA_* ones (MEMTHENA_* wins), the
# same rule as the CLI, for when this module is entered without the CLI.
for _name, _value in list(os.environ.items()):
    if _name.startswith("LLM_BRAIN_") and len(_name) > 10:
        if _value and not os.environ.get("MEMTHENA_" + _name[10:]):
            os.environ["MEMTHENA_" + _name[10:]] = _value
# <<< memthena-compat

MISS = 211
PROTOCOL = 1
VOLATILE_ENV = {
    "PWD", "OLDPWD", "SHLVL", "_", "TMPDIR", "XDG_CACHE_HOME", "TERM", "COLUMNS", "LINES",
    "PS1", "PS2", "PS4", "BASH_XTRACEFD", "LD_PRELOAD", "PYTHONDONTWRITEBYTECODE", "PYTHONPYCACHEPREFIX",
}
VOLATILE_PREFIXES = ("MEMTHENA_SERVICE", "BASH_FUNC_", "LBCOUNT", "SSH_", "TERM_")
SWEEP_SKIP_DIRS = {".locks", "context-packs", "audit"}
SWEEP_SKIP_FILES = {"audit.v2.tsv", "roots.tsv"}


def _cache_home(env) -> str:
    return env.get("XDG_CACHE_HOME") or os.path.join(env.get("HOME", "/"), ".cache")


def socket_path(env=None) -> str:
    env = os.environ if env is None else env
    explicit = env.get("MEMTHENA_SERVICE_SOCKET")
    return explicit or os.path.join(_cache_home(env), "llm-brain", "service.sock")


def cache_dir(env=None) -> str:
    env = os.environ if env is None else env
    explicit = env.get("MEMTHENA_SERVICE_CACHE")
    return explicit or os.path.join(_cache_home(env), "llm-brain", "service")


def key_env(env) -> list:
# >>> memthena-compat
    """Environment as the CLI sees it after its LLM_BRAIN_* -> MEMTHENA_* aliasing, minus volatile names.

    Canonical names only: LLM_BRAIN_X fills MEMTHENA_X when unset, then every
    LLM_BRAIN_* name is dropped (the CLI mirrors them, so keeping both would
    only duplicate the key)."""
    merged = {k: v for k, v in env.items() if not k.startswith("LLM_BRAIN_")}
    for name, value in env.items():
        if name.startswith("LLM_BRAIN_") and len(name) > 10:
            if value and not merged.get("MEMTHENA_" + name[10:]):
                merged["MEMTHENA_" + name[10:]] = value
# <<< memthena-compat
    return sorted((k, v) for k, v in merged.items()
                  if k not in VOLATILE_ENV and not k.startswith(VOLATILE_PREFIXES))


def cli_identity(cli: str) -> list:
    """The CLI build: resolved path plus stamps of the script, VERSION and helpers (an upgrade changes the key)."""
    real = os.path.realpath(cli)
    base = os.path.dirname(os.path.dirname(real))
    stamps = [real]
    candidates = [real, os.path.join(base, "VERSION")]
    for folder in (os.path.dirname(real), os.path.join(base, "lib")):  # plugin layout keeps helpers beside the CLI
        try:
            candidates += sorted(os.path.join(folder, n) for n in os.listdir(folder) if n.endswith(".py"))
        except OSError:
            pass
    for path in candidates:
        try:
            st = os.stat(path)
            stamps.append(f"{path}:{st.st_mtime_ns}:{st.st_size}")
        except OSError:
            stamps.append(f"{path}:-")
    return stamps


def request_key(ns: str, cli: str, argv, cwd: str, env, extra=()) -> str:
    blob = json.dumps([PROTOCOL, ns, cli_identity(cli), os.path.realpath(cwd), list(argv), key_env(env), sorted(extra)],
                      separators=(",", ":"), ensure_ascii=True)
    return hashlib.sha256(blob.encode()).hexdigest()


def generation(root: str) -> str:
    try:
        with open(os.path.join(root, ".locks", "generation"), "rb") as handle:
            return handle.read(256).decode("ascii", "replace").strip() or "empty"
    except OSError:
        return "none"


# ------------------------------------------------------------------ protocol
def _send(conn, obj) -> None:
    data = json.dumps(obj, separators=(",", ":")).encode()
    conn.sendall(len(data).to_bytes(4, "big") + data)


def _recv(conn):
    head = b""
    while len(head) < 4:
        chunk = conn.recv(4 - len(head))
        if not chunk:
            return None
        head += chunk
    size = int.from_bytes(head, "big")
    if size > 256 * 1024 * 1024:
        return None
    buf = bytearray()
    while len(buf) < size:
        chunk = conn.recv(min(1 << 20, size - len(buf)))
        if not chunk:
            return None
        buf += chunk
    return json.loads(buf)


def socket_safe(path: str) -> bool:
    """Only talk to a socket owned by this user and closed to group/others."""
    try:
        st = os.lstat(path)
        parent = os.stat(os.path.dirname(path) or ".")
    except OSError:
        return False
    if not stat.S_ISSOCK(st.st_mode):
        return False
    if hasattr(os, "getuid") and (st.st_uid != os.getuid() or parent.st_uid != os.getuid()):
        return False
    return not (st.st_mode & 0o077) and not (parent.st_mode & 0o077)


def call(obj, path=None, timeout=5.0):
    path = path or socket_path()
    if not socket_safe(path):
        return None
    try:
        conn = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        conn.settimeout(timeout)
        conn.connect(path)
        with conn:
            _send(conn, obj)
            return _recv(conn)
    except (OSError, ValueError):
        return None


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def unb64(text) -> bytes:
    return base64.b64decode(text or "")


# ------------------------------------------------------------------ server
class RootState:
    def __init__(self, root: str):
        self.root = root
        self.gen = generation(root)
        self.epoch = 0
        self.changed_at = time.time()
        self.ready = False
        self.digest = ""
        self.files = 0
        self.sweep_seconds = 0.0
        self.lock = threading.Lock()


class Service:
    def __init__(self, sock: str, cache: str):
        self.sock = sock
        self.cache = cache
        self.ttl = float(os.environ.get("MEMTHENA_SERVICE_TTL_SECONDS", "60"))
        self.sweep_interval = float(os.environ.get("MEMTHENA_SERVICE_SWEEP_SECONDS", "30"))
        self.max_entries = int(os.environ.get("MEMTHENA_SERVICE_MAX_ENTRIES", "2000"))
        self.prewarm_limit = int(os.environ.get("MEMTHENA_SERVICE_PREWARM", "8"))
        self.entries: dict[str, dict] = {}
        self.roots: dict[str, RootState] = {}
        self.lock = threading.Lock()
        self.stats = {"hits": 0, "misses": 0, "stores": 0, "rejected": 0, "invalidations": 0, "prewarmed": 0}
        self.started = time.time()
        self.stopping = threading.Event()
        self.prewarm_queue: list[str] = []
        self.prewarm_event = threading.Event()

    # roots, sweep, generation
    def root_state(self, root: str) -> RootState:
        with self.lock:
            state = self.roots.get(root)
            if state is None:
                state = self.roots[root] = RootState(root)
                threading.Thread(target=self._sweeper, args=(state,), daemon=True).start()
            return state

    def _walk(self, root: str):
        stamps = []
        stack = [root]
        while stack:
            current = stack.pop()
            try:
                with os.scandir(current) as it:
                    for item in it:
                        try:
                            if item.is_dir(follow_symlinks=False):
                                if item.name not in SWEEP_SKIP_DIRS:
                                    stack.append(item.path)
                            elif item.name not in SWEEP_SKIP_FILES:
                                st = item.stat(follow_symlinks=False)
                                stamps.append((os.path.relpath(item.path, root), st.st_mtime_ns, st.st_size))
                        except OSError:
                            continue
            except OSError:
                continue
        stamps.sort()
        return stamps

    def _catalogue(self, state: RootState, stamps) -> None:
        """Persist the file-stamp catalogue (no record content) in the user cache folder."""
        try:
            import sqlite3
            folder = os.path.join(self.cache, hashlib.sha256(state.root.encode()).hexdigest()[:16])
            os.makedirs(folder, mode=0o700, exist_ok=True)
            os.chmod(folder, 0o700)
            path = os.path.join(folder, "catalogue.sqlite")
            db = sqlite3.connect(path)
            os.chmod(path, 0o600)
            with db:
                db.execute("create table if not exists stamp(rel text primary key, mtime_ns integer, size integer)")
                db.execute("create table if not exists meta(k text primary key, v text)")
                db.execute("delete from stamp")
                db.executemany("insert into stamp values(?,?,?)", stamps)
                db.execute("insert or replace into meta values('digest', ?)", (state.digest,))
            db.close()
        except Exception:  # the catalogue is an optimisation aid only
            pass

    def sweep(self, state: RootState) -> bool:
        started = time.time()
        stamps = self._walk(state.root)
        digest = hashlib.sha256(json.dumps(stamps, separators=(",", ":")).encode()).hexdigest()
        changed = False
        with state.lock:
            state.sweep_seconds = time.time() - started
            state.files = len(stamps)
            if state.digest and digest != state.digest:
                changed = True
                state.epoch += 1
                state.changed_at = started
            if not state.ready:
                state.changed_at = started  # answers computed before the first sweep are not trusted
            state.digest = digest
            state.ready = True
        if changed or not os.path.exists(os.path.join(self.cache, hashlib.sha256(state.root.encode()).hexdigest()[:16], "catalogue.sqlite")):
            self._catalogue(state, stamps)
        return changed

    def check_generation(self, state: RootState) -> bool:
        current = generation(state.root)
        with state.lock:
            if current == state.gen:
                return False
            state.gen = current
            state.epoch += 1
            # No changed_at here: a put is accepted only if the token it read
            # before computing still matches, which already proves no locked
            # write ran in between.  changed_at guards sweep-detected edits.
        return True

    def _sweeper(self, state: RootState) -> None:
        while not self.stopping.is_set():
            changed = self.sweep(state)
            changed = self.check_generation(state) or changed
            if changed:
                self.invalidated(state)
            wait = max(self.sweep_interval, 2 * state.sweep_seconds)
            end = time.time() + wait
            while time.time() < end and not self.stopping.is_set():
                time.sleep(min(1.0, wait))
                if self.check_generation(state):
                    self.invalidated(state)

    def invalidated(self, state: RootState) -> None:
        with self.lock:
            self.stats["invalidations"] += 1
            hot = sorted((e for k, e in self.entries.items() if e["root"] == state.root and e.get("replay")),
                         key=lambda e: e["hits"], reverse=True)[: self.prewarm_limit]
            for entry in hot:
                if entry["key"] not in self.prewarm_queue:
                    self.prewarm_queue.append(entry["key"])
        if hot:
            self.prewarm_event.set()

    # prewarm ("rebuild"): replay the hottest answers through the CLI after a change
    def _prewarmer(self) -> None:
        import subprocess
        while not self.stopping.is_set():
            self.prewarm_event.wait(1.0)
            self.prewarm_event.clear()
            while True:
                with self.lock:
                    if not self.prewarm_queue:
                        break
                    key = self.prewarm_queue.pop(0)
                    entry = self.entries.get(key)
                if not entry or not entry.get("replay"):
                    continue
                spec = entry["replay"]
                state = self.root_state(entry["root"])
                with state.lock:
                    gen, epoch, ready = state.gen, state.epoch, state.ready
                started = time.time()
                # The CLI only consults a socket that exists; pointing it at a
                # path that cannot be one makes this run compute the answer.
                env = dict(spec["env"], MEMTHENA_SERVICE_SOCKET=os.path.join(os.devnull, "recompute"))
                try:
                    done = subprocess.run(spec["argv"], cwd=spec["cwd"], env=env, stdin=subprocess.DEVNULL,
                                          capture_output=True, timeout=600)
                except Exception:
                    continue
                if done.returncode != 0 or not ready:
                    continue
                self.store(key, entry["root"], gen, started, done.stdout, done.stderr, done.returncode, None, spec, epoch)
                with self.lock:
                    self.stats["prewarmed"] += 1

    # cache
    def fresh(self, entry, state: RootState) -> bool:
        if time.time() - entry["created"] > self.ttl:
            return False
        self.check_generation(state)
        with state.lock:
            return entry["gen"] == state.gen and entry["epoch"] == state.epoch

    def store(self, key, root, gen, started, out, err, rc, meta, replay, epoch=None) -> bool:
        state = self.root_state(root)
        if self.check_generation(state):
            self.invalidated(state)
        with state.lock:
            ok = state.ready and gen == state.gen and started >= state.changed_at and (epoch is None or epoch == state.epoch)
            if ok and epoch is None:
                epoch = state.epoch
            epoch_now = state.epoch
        with self.lock:
            if not ok or rc != 0:
                self.stats["rejected"] += 1
                return False
            old = self.entries.get(key)
            self.entries[key] = {"key": key, "root": root, "gen": gen, "epoch": epoch_now, "created": started,
                                 "out": out, "err": err, "rc": rc, "meta": meta,
                                 "hits": old["hits"] if old else 0, "replay": replay or (old or {}).get("replay")}
            self.stats["stores"] += 1
            if len(self.entries) > self.max_entries:
                for victim in sorted(self.entries.values(), key=lambda e: (e["hits"], e["created"]))[: len(self.entries) - self.max_entries]:
                    self.entries.pop(victim["key"], None)
        return True

    def handle(self, req):
        op = req.get("op")
        if op == "ping":
            return {"ok": True, "protocol": PROTOCOL}
        if op == "get":
            with self.lock:
                entry = self.entries.get(req.get("key", ""))
            if entry is not None and self.fresh(entry, self.root_state(entry["root"])):
                with self.lock:
                    entry["hits"] += 1
                    self.stats["hits"] += 1
                return {"hit": True, "out": b64(entry["out"]), "err": b64(entry["err"]), "rc": entry["rc"],
                        "meta": b64(entry["meta"]) if entry["meta"] is not None else None}
            with self.lock:
                self.stats["misses"] += 1
            if req.get("root"):
                self.root_state(os.path.realpath(req["root"]))  # start watching so the next put can be accepted
            return {"hit": False}
        if op == "put":
            meta = unb64(req["meta"]) if req.get("meta") is not None else None
            stored = self.store(req["key"], os.path.realpath(req["root"]), req.get("gen", ""), float(req.get("start", 0)),
                                unb64(req.get("out")), unb64(req.get("err")), int(req.get("rc", 1)), meta, req.get("replay"))
            return {"stored": stored}
        if op == "status":
            with self.lock:
                roots = [{"generation_seen": bool(s.gen), "ready": s.ready, "files": s.files,
                          "sweep_seconds": round(s.sweep_seconds, 3), "epoch": s.epoch} for s in self.roots.values()]
                return {"ok": True, "pid": os.getpid(), "uptime_seconds": round(time.time() - self.started, 1),
                        "entries": len(self.entries), "roots": roots, "stats": dict(self.stats),
                        "ttl_seconds": self.ttl, "sweep_seconds": self.sweep_interval}
        if op == "stop":
            self.stopping.set()
            return {"ok": True}
        return {"error": "unknown op"}

    def serve(self) -> int:
        folder = os.path.dirname(self.sock)
        os.makedirs(folder, mode=0o700, exist_ok=True)
        os.chmod(folder, 0o700)
        if os.path.exists(self.sock):
            if call({"op": "ping"}, self.sock, timeout=1.0):
                print("memthena service: already running", file=sys.stderr)
                return 0
            os.unlink(self.sock)
        old = os.umask(0o177)
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(self.sock)
        os.umask(old)
        os.chmod(self.sock, 0o600)
        own = os.stat(self.sock)
        srv.listen(64)
        srv.settimeout(0.5)
        threading.Thread(target=self._prewarmer, daemon=True).start()
        print(f"memthena service: listening pid={os.getpid()}", file=sys.stderr, flush=True)
        try:
            while not self.stopping.is_set():
                try:
                    conn, _ = srv.accept()
                except socket.timeout:
                    # Hosts start the service on their own, so it must not
                    # outlive its socket: when the socket file is removed or
                    # replaced (its cache folder deleted, a newer service
                    # bound the path), this process exits.
                    try:
                        now = os.stat(self.sock)
                        if (now.st_ino, now.st_dev) != (own.st_ino, own.st_dev):
                            own = None
                            break
                    except OSError:
                        own = None
                        break
                    continue
                threading.Thread(target=self._client, args=(conn,), daemon=True).start()
        finally:
            srv.close()
            if own is not None:
                try:
                    os.unlink(self.sock)
                except OSError:
                    pass
        print("memthena service: stopped", file=sys.stderr, flush=True)
        return 0

    def _client(self, conn) -> None:
        with conn:
            try:
                conn.settimeout(30)
                req = _recv(conn)
                if isinstance(req, dict):
                    _send(conn, self.handle(req))
            except Exception:
                try:
                    _send(conn, {"error": "internal"})
                except Exception:
                    pass


# ------------------------------------------------------------------ client CLI
def _opts(args):
    opts, rest = {}, []
    i = 0
    while i < len(args):
        a = args[i]
        if a == "--":
            rest = args[i + 1:]
            break
        if a in ("--extra",):
            opts.setdefault("extra", []).append(args[i + 1]); i += 2; continue
        if a.startswith("--") and i + 1 < len(args):
            opts[a[2:]] = args[i + 1]; i += 2; continue
        i += 1
    return opts, rest


def client_get(args) -> int:
    opts, argv = _opts(args)
    key = request_key(opts.get("ns", "top"), opts["cli"], argv, os.getcwd(), os.environ, opts.get("extra", []))
    fd = opts.get("key-fd")
    if fd:
        try:
            os.write(int(fd), key.encode())
        except OSError:
            pass
    reply = call({"op": "get", "key": key, "root": opts.get("root", "")})
    if not reply or not reply.get("hit"):
        return MISS
    if opts.get("meta-out") and reply.get("meta") is not None:
        with open(opts["meta-out"], "wb") as handle:
            handle.write(unb64(reply["meta"]))
    sys.stdout.buffer.write(unb64(reply["out"])); sys.stdout.buffer.flush()
    sys.stderr.buffer.write(unb64(reply["err"])); sys.stderr.buffer.flush()
    return int(reply["rc"])


def _read(path):
    if not path:
        return b""
    try:
        with open(path, "rb") as handle:
            return handle.read()
    except OSError:
        return b""


def client_put(args) -> int:
    opts, argv = _opts(args)
    # The CLI hands over its answer in temporary files. If one is already gone
    # (its caller's scratch folder was removed first), store nothing: an empty
    # read must never become a cached empty answer.
    for name in ("stdout", "stderr"):
        if opts.get(name) and not os.path.isfile(opts[name]):
            return 1
    replay = None
    if opts.get("replay") == "1":
        # Kept in the service's memory only, to re-run this exact request after a vault change.
        replay = {"argv": [os.path.realpath(opts["cli"])] + argv, "cwd": os.getcwd(), "env": dict(os.environ)}
    req = {"op": "put", "key": opts["key"], "root": opts["root"], "gen": opts.get("gen", ""), "start": opts.get("start", "0"),
           "out": b64(_read(opts.get("stdout"))), "err": b64(_read(opts.get("stderr"))), "rc": int(opts.get("rc", "1")),
           "meta": b64(_read(opts["meta"])) if opts.get("meta") and os.path.exists(opts["meta"]) else None, "replay": replay}
    reply = call(req)
    return 0 if reply and reply.get("stored") else 1


def main(argv) -> int:
    if not argv:
        print(__doc__.strip().splitlines()[0]); return 64
    cmd, rest = argv[0], argv[1:]
    if cmd == "serve":
        opts, _ = _opts(rest)
        return Service(os.path.realpath(opts.get("socket", socket_path())) if opts.get("socket") else socket_path(),
                       opts.get("cache", cache_dir())).serve()
    if cmd == "get":
        return client_get(rest)
    if cmd == "put":
        return client_put(rest)
    if cmd == "gen":
        print(generation(rest[0])); return 0
    if cmd in ("status", "stop", "ping"):
        reply = call({"op": cmd})
        if not reply:
            print("service=stopped" if cmd == "status" else "service=unavailable")
            return 3 if cmd != "status" else 3
        if cmd == "status":
            s = reply["stats"]
            print(f"service=running pid={reply['pid']} uptime_seconds={reply['uptime_seconds']} entries={reply['entries']} "
                  f"roots={len(reply['roots'])} hits={s['hits']} misses={s['misses']} stores={s['stores']} "
                  f"rejected={s['rejected']} invalidations={s['invalidations']} prewarmed={s['prewarmed']} "
                  f"ttl_seconds={reply['ttl_seconds']:g} sweep_seconds={reply['sweep_seconds']:g}")
            for r in reply["roots"]:
                print(f"root ready={str(r['ready']).lower()} files={r['files']} sweep_seconds={r['sweep_seconds']} epoch={r['epoch']}")
            return 0
        print(f"service={'stopping' if cmd == 'stop' else 'running'}")
        return 0
    print(f"unknown subcommand: {cmd}", file=sys.stderr)
    return 64


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
