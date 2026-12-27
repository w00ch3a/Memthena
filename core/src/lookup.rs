//! Resident lookup service. Answers stay in memory; the socket is owner-only.

use crate::vault;
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MISS: i32 = 211;
const PROTOCOL: i32 = 1;

struct Entry {
    key: String,
    root: String,
    gen: String,
    epoch: u64,
    created: f64,
    out: Vec<u8>,
    err: Vec<u8>,
    rc: i32,
    meta: Option<Vec<u8>>,
    hits: u64,
    replay: Option<Replay>,
}

struct Replay {
    argv: Vec<String>,
    cwd: String,
    env: Vec<(String, String)>,
}

struct RootState {
    root: String,
    gen: String,
    epoch: u64,
    changed_at: f64,
    ready: bool,
    digest: String,
    files: usize,
    sweep_seconds: f64,
}

struct Service {
    sock: String,
    cache: String,
    ttl: f64,
    sweep_interval: f64,
    max_entries: usize,
    prewarm_limit: usize,
    entries: Mutex<HashMap<String, Entry>>,
    roots: Mutex<HashMap<String, Arc<Mutex<RootState>>>>,
    stats: Mutex<HashMap<&'static str, u64>>,
    started: f64,
    stopping: Mutex<bool>,
    prewarm: Mutex<Vec<String>>,
    prewarm_cv: Condvar,
}

pub fn run(args: &[String]) -> i32 {
    if args.is_empty() {
        eprintln!("usage: memthena-core lookup-service serve|get|put|gen|status|stop|ping|key");
        return 64;
    }
    match args[0].as_str() {
        "serve" => serve_cmd(&args[1..]),
        "get" => client_get(&args[1..]),
        "put" => client_put(&args[1..]),
        "gen" => {
            if let Some(root) = args.get(1) {
                println!("{}", generation(root));
                0
            } else {
                64
            }
        }
        "status" | "stop" | "ping" => client_simple(&args[0]),
        "key" => client_key(&args[1..]),
        "key-env" => {
            let mut text = String::new();
            let _ = std::io::stdin().read_to_string(&mut text);
            for (key, value) in key_env_json(&text) {
                println!("{key}\t{value}");
            }
            0
        }
        other => {
            eprintln!("unknown subcommand: {other}");
            64
        }
    }
}

fn serve_cmd(args: &[String]) -> i32 {
    let opts = parse_opts(args).0;
    let sock = opts
        .get("socket")
        .cloned()
        .filter(|value| !value.is_empty())
        .map(|value| realpath(&value))
        .unwrap_or_else(socket_path);
    let cache = opts.get("cache").cloned().unwrap_or_else(cache_dir);
    Service::new(sock, cache).serve()
}

impl Service {
    fn new(sock: String, cache: String) -> Arc<Self> {
        let mut stats = HashMap::new();
        for key in ["hits", "misses", "stores", "rejected", "invalidations", "prewarmed"] {
            stats.insert(key, 0);
        }
        Arc::new(Self {
            sock,
            cache,
            ttl: env_f64("MEMTHENA_SERVICE_TTL_SECONDS", 60.0),
            sweep_interval: env_f64("MEMTHENA_SERVICE_SWEEP_SECONDS", 30.0),
            max_entries: env_usize("MEMTHENA_SERVICE_MAX_ENTRIES", 2000),
            prewarm_limit: env_usize("MEMTHENA_SERVICE_PREWARM", 8),
            entries: Mutex::new(HashMap::new()),
            roots: Mutex::new(HashMap::new()),
            stats: Mutex::new(stats),
            started: now(),
            stopping: Mutex::new(false),
            prewarm: Mutex::new(Vec::new()),
            prewarm_cv: Condvar::new(),
        })
    }

    fn serve(self: Arc<Self>) -> i32 {
        let folder = Path::new(&self.sock).parent().unwrap_or(Path::new("."));
        let _ = fs::create_dir_all(folder);
        let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
        if Path::new(&self.sock).exists() {
            if call_sock(&self.sock, "{\"op\":\"ping\"}", 1.0).is_some() {
                eprintln!("memthena service: already running");
                return 0;
            }
            let _ = fs::remove_file(&self.sock);
        }
        let listener = match bind_private(&self.sock) {
            Ok(listener) => listener,
            Err(_) => return 1,
        };
        let own = fs::metadata(&self.sock).ok().map(|meta| (meta.ino(), meta.dev()));
        let _ = listener.set_nonblocking(true);
        let prewarm_self = Arc::clone(&self);
        thread::spawn(move || prewarm_self.prewarmer());
        eprintln!("memthena service: listening pid={}", std::process::id());
        let mut own = own;
        loop {
            if *self.stopping.lock().unwrap() {
                break;
            }
            match listener.accept() {
                Ok((conn, _)) => {
                    // macOS inherits O_NONBLOCK from the listener. A blocking
                    // read with a timeout then fails if the request is not
                    // already waiting, and the client sees a dropped reply.
                    if conn.set_nonblocking(false).is_err() {
                        continue;
                    }
                    let client = Arc::clone(&self);
                    thread::spawn(move || client.handle_conn(conn));
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(500));
                    match fs::metadata(&self.sock) {
                        Ok(meta) => {
                            if own != Some((meta.ino(), meta.dev())) {
                                own = None;
                                break;
                            }
                        }
                        Err(_) => {
                            own = None;
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        drop(listener);
        if own.is_some() {
            let _ = fs::remove_file(&self.sock);
        }
        eprintln!("memthena service: stopped");
        0
    }

    fn handle_conn(self: Arc<Self>, mut conn: UnixStream) {
        if !peer_is_self(&conn) {
            return;
        }
        let _ = conn.set_read_timeout(Some(Duration::from_secs(30)));
        let Some(req) = recv_json(&mut conn) else {
            return;
        };
        let reply = self.handle(&req);
        let _ = send_json(&mut conn, &reply);
    }

    fn handle(self: &Arc<Self>, req: &Json) -> String {
        match req.get("op").and_then(Json::as_str).unwrap_or("") {
            "ping" => "{\"ok\":true,\"protocol\":1}".into(),
            "get" => self.op_get(req),
            "put" => self.op_put(req),
            "status" => self.op_status(),
            "stop" => {
                *self.stopping.lock().unwrap() = true;
                "{\"ok\":true}".into()
            }
            _ => "{\"error\":\"unknown op\"}".into(),
        }
    }

    fn op_get(self: &Arc<Self>, req: &Json) -> String {
        let key = req.get("key").and_then(Json::as_str).unwrap_or("");
        let entry = self.entries.lock().unwrap().get(key).map(clone_entry);
        if let Some(entry) = entry {
            let state = self.root_state(&entry.root);
            if self.fresh(&entry, &state) {
                let mut entries = self.entries.lock().unwrap();
                if let Some(live) = entries.get_mut(key) {
                    live.hits += 1;
                }
                self.bump("hits");
                let meta = match &entry.meta {
                    Some(bytes) => format!("\"{}\"", b64(bytes)),
                    None => "null".into(),
                };
                return format!(
                    "{{\"hit\":true,\"out\":\"{}\",\"err\":\"{}\",\"rc\":{},\"meta\":{meta}}}",
                    b64(&entry.out),
                    b64(&entry.err),
                    entry.rc
                );
            }
        }
        self.bump("misses");
        if let Some(root) = req.get("root").and_then(Json::as_str) {
            if !root.is_empty() {
                self.root_state(&realpath(root));
            }
        }
        "{\"hit\":false}".into()
    }

    fn op_put(self: &Arc<Self>, req: &Json) -> String {
        let meta = req.get("meta").and_then(Json::as_str).map(unb64);
        let replay = req.get("replay").and_then(parse_replay);
        let stored = self.store(
            req.get("key").and_then(Json::as_str).unwrap_or(""),
            &realpath(req.get("root").and_then(Json::as_str).unwrap_or("")),
            req.get("gen").and_then(Json::as_str).unwrap_or(""),
            req.get("start").and_then(Json::as_f64).unwrap_or(0.0),
            &unb64(req.get("out").and_then(Json::as_str).unwrap_or("")),
            &unb64(req.get("err").and_then(Json::as_str).unwrap_or("")),
            req.get("rc").and_then(Json::as_i64).unwrap_or(1) as i32,
            meta,
            replay,
            None,
        );
        format!("{{\"stored\":{}}}", if stored { "true" } else { "false" })
    }

    fn op_status(&self) -> String {
        let stats = self.stats.lock().unwrap().clone();
        let entries = self.entries.lock().unwrap().len();
        let roots = self.roots.lock().unwrap();
        let mut root_json = Vec::new();
        for state in roots.values() {
            let state = state.lock().unwrap();
            root_json.push(format!(
                "{{\"generation_seen\":{},\"ready\":{},\"files\":{},\"sweep_seconds\":{},\"epoch\":{}}}",
                if state.gen.is_empty() { "false" } else { "true" },
                if state.ready { "true" } else { "false" },
                state.files,
                round3(state.sweep_seconds),
                state.epoch
            ));
        }
        format!(
            "{{\"ok\":true,\"pid\":{},\"uptime_seconds\":{},\"entries\":{},\"roots\":[{}],\"stats\":{{\"hits\":{},\"misses\":{},\"stores\":{},\"rejected\":{},\"invalidations\":{},\"prewarmed\":{}}},\"ttl_seconds\":{},\"sweep_seconds\":{}}}",
            std::process::id(),
            round1(now() - self.started),
            entries,
            root_json.join(","),
            stats.get("hits").copied().unwrap_or(0),
            stats.get("misses").copied().unwrap_or(0),
            stats.get("stores").copied().unwrap_or(0),
            stats.get("rejected").copied().unwrap_or(0),
            stats.get("invalidations").copied().unwrap_or(0),
            stats.get("prewarmed").copied().unwrap_or(0),
            self.ttl,
            self.sweep_interval
        )
    }

    fn root_state(self: &Arc<Self>, root: &str) -> Arc<Mutex<RootState>> {
        let mut roots = self.roots.lock().unwrap();
        if let Some(state) = roots.get(root) {
            return Arc::clone(state);
        }
        let state = Arc::new(Mutex::new(RootState {
            root: root.to_string(),
            gen: generation(root),
            epoch: 0,
            changed_at: now(),
            ready: false,
            digest: String::new(),
            files: 0,
            sweep_seconds: 0.0,
        }));
        roots.insert(root.to_string(), Arc::clone(&state));
        drop(roots);
        let watched = Arc::clone(&state);
        let service = Arc::clone(self);
        // Sweeper is owned by the process; it stops when the socket disappears with the process.
        thread::spawn(move || sweep_loop(service, watched));
        state
    }

    fn fresh(&self, entry: &Entry, state: &Arc<Mutex<RootState>>) -> bool {
        if now() - entry.created > self.ttl {
            return false;
        }
        check_generation(state);
        let state = state.lock().unwrap();
        entry.gen == state.gen && entry.epoch == state.epoch
    }

    fn store(
        self: &Arc<Self>,
        key: &str,
        root: &str,
        gen: &str,
        started: f64,
        out: &[u8],
        err: &[u8],
        rc: i32,
        meta: Option<Vec<u8>>,
        replay: Option<Replay>,
        epoch: Option<u64>,
    ) -> bool {
        let state = self.root_state(root);
        if check_generation(&state) {
            self.invalidated(root);
        }
        let (ok, epoch_now) = {
            let state = state.lock().unwrap();
            let mut ok = state.ready && gen == state.gen && started >= state.changed_at;
            if let Some(epoch) = epoch {
                ok = ok && epoch == state.epoch;
            }
            (ok, state.epoch)
        };
        let mut entries = self.entries.lock().unwrap();
        if !ok || rc != 0 {
            drop(entries);
            self.bump("rejected");
            return false;
        }
        let hits = entries.get(key).map(|old| old.hits).unwrap_or(0);
        let replay = replay.or_else(|| entries.get(key).and_then(|old| old.replay.as_ref().map(clone_replay)));
        entries.insert(
            key.to_string(),
            Entry {
                key: key.to_string(),
                root: root.to_string(),
                gen: gen.to_string(),
                epoch: epoch_now,
                created: started,
                out: out.to_vec(),
                err: err.to_vec(),
                rc,
                meta,
                hits,
                replay,
            },
        );
        self.bump("stores");
        if entries.len() > self.max_entries {
            let mut ranked: Vec<(u64, f64, String)> = entries
                .values()
                .map(|entry| (entry.hits, entry.created, entry.key.clone()))
                .collect();
            ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)));
            let drop_n = entries.len() - self.max_entries;
            for (_, _, key) in ranked.into_iter().take(drop_n) {
                entries.remove(&key);
            }
        }
        true
    }

    fn invalidated(&self, root: &str) {
        self.bump("invalidations");
        let entries = self.entries.lock().unwrap();
        let mut hot: Vec<&Entry> = entries
            .values()
            .filter(|entry| entry.root == root && entry.replay.is_some())
            .collect();
        hot.sort_by(|a, b| b.hits.cmp(&a.hits));
        let queued = !hot.is_empty();
        let mut queue = self.prewarm.lock().unwrap();
        for entry in hot.into_iter().take(self.prewarm_limit) {
            if !queue.iter().any(|key| key == &entry.key) {
                queue.push(entry.key.clone());
            }
        }
        drop(queue);
        if queued {
            self.prewarm_cv.notify_one();
        }
    }

    fn prewarmer(self: Arc<Self>) {
        loop {
            if *self.stopping.lock().unwrap() {
                return;
            }
            let key = {
                let mut queue = self.prewarm.lock().unwrap();
                if queue.is_empty() {
                    let waited = self.prewarm_cv.wait_timeout(queue, Duration::from_secs(1)).unwrap();
                    queue = waited.0;
                }
                if queue.is_empty() {
                    continue;
                }
                queue.remove(0)
            };
            let replay = self.entries.lock().unwrap().get(&key).and_then(|entry| {
                entry.replay.as_ref().map(|replay| (entry.root.clone(), clone_replay(replay)))
            });
            let Some((root, replay)) = replay else {
                continue;
            };
            let state = self.root_state(&root);
            let (gen, epoch, ready) = {
                let state = state.lock().unwrap();
                (state.gen.clone(), state.epoch, state.ready)
            };
            let started = now();
            let mut command = Command::new(&replay.argv[0]);
            command.args(&replay.argv[1..]).current_dir(&replay.cwd).stdin(Stdio::null());
            command.env_clear();
            for (name, value) in &replay.env {
                if replay_env_allowed(name) {
                    command.env(name, value);
                }
            }
            command.env("PATH", REPLAY_PATH);
            command.env("MEMTHENA_SERVICE_SOCKET", "/dev/null/recompute");
            let Ok(done) = command.output() else {
                continue;
            };
            if !done.status.success() || !ready {
                continue;
            }
            self.store(
                &key,
                &root,
                &gen,
                started,
                &done.stdout,
                &done.stderr,
                done.status.code().unwrap_or(1),
                None,
                None,
                Some(epoch),
            );
            self.bump("prewarmed");
        }
    }

    fn bump(&self, key: &'static str) {
        *self.stats.lock().unwrap().entry(key).or_insert(0) += 1;
    }
}

fn sweep_loop(service: Arc<Service>, state: Arc<Mutex<RootState>>) {
    let sock = service.sock.clone();
    let cache = service.cache.clone();
    let interval = service.sweep_interval;
    loop {
        if *service.stopping.lock().unwrap() || !Path::new(&sock).exists() {
            return;
        }
        let changed = sweep(&state, &cache) | check_generation(&state);
        if changed {
            let root = state.lock().unwrap().root.clone();
            service.invalidated(&root);
        }
        let wait = {
            let state = state.lock().unwrap();
            interval.max(2.0 * state.sweep_seconds)
        };
        let end = Instant::now() + Duration::from_secs_f64(wait.max(0.1));
        while Instant::now() < end {
            thread::sleep(Duration::from_millis(200));
            if *service.stopping.lock().unwrap() || !Path::new(&sock).exists() {
                return;
            }
            if check_generation(&state) {
                let root = state.lock().unwrap().root.clone();
                service.invalidated(&root);
            }
        }
    }
}

fn sweep(state: &Arc<Mutex<RootState>>, cache: &str) -> bool {
    let root = state.lock().unwrap().root.clone();
    let started = now();
    let stamps = walk(&root);
    let digest = vault::hex_sha256(stamps_json(&stamps).as_bytes());
    let mut changed = false;
    let write_catalogue;
    {
        let mut state = state.lock().unwrap();
        state.sweep_seconds = now() - started;
        state.files = stamps.len();
        if !state.digest.is_empty() && digest != state.digest {
            changed = true;
            state.epoch += 1;
            state.changed_at = started;
        }
        if !state.ready {
            state.changed_at = started;
        }
        let folder = Path::new(cache).join(&vault::hex_sha256(state.root.as_bytes())[..16]);
        write_catalogue = changed || !folder.join("catalogue.sqlite").exists();
        state.digest = digest.clone();
    }
    if write_catalogue && write_catalogue_db(cache, &root, &stamps, &digest) {
        state.lock().unwrap().ready = true;
    } else if !write_catalogue {
        state.lock().unwrap().ready = true;
    }
    changed
}

fn check_generation(state: &Arc<Mutex<RootState>>) -> bool {
    let root = state.lock().unwrap().root.clone();
    let current = generation(&root);
    let mut state = state.lock().unwrap();
    if current == state.gen {
        return false;
    }
    state.gen = current;
    state.epoch += 1;
    true
}

fn walk(root: &str) -> Vec<(String, i64, u64)> {
    let mut stamps = Vec::new();
    let mut stack = vec![PathBuf::from(root)];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                if name != ".locks" && name != "context-packs" && name != "audit" {
                    stack.push(path);
                }
            } else if name != "audit.v2.tsv" && name != "roots.tsv" {
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                stamps.push((rel, meta.mtime() * 1_000_000_000 + meta.mtime_nsec(), meta.len()));
            }
        }
    }
    stamps.sort();
    stamps
}

fn stamps_json(stamps: &[(String, i64, u64)]) -> String {
    let mut out = String::from("[");
    for (index, (rel, mtime, size)) in stamps.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('[');
        json_escape(rel, &mut out);
        out.push_str(&format!(",{mtime},{size}]"));
    }
    out.push(']');
    out
}

fn write_catalogue_db(cache: &str, root: &str, stamps: &[(String, i64, u64)], digest: &str) -> bool {
    let folder = Path::new(cache).join(&vault::hex_sha256(root.as_bytes())[..16]);
    if fs::create_dir_all(&folder).is_err() {
        return false;
    }
    let _ = fs::set_permissions(&folder, fs::Permissions::from_mode(0o700));
    let path = folder.join("catalogue.sqlite");
    if !path.exists() {
        let created = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path);
        if created.is_err() && !path.exists() {
            return false;
        }
    }
    if fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).is_err() {
        return false;
    }
    let mut sql = String::from(
        "create table if not exists stamp(rel text primary key, mtime_ns integer, size integer);\ncreate table if not exists meta(k text primary key, v text);\ndelete from stamp;\n",
    );
    for (rel, mtime, size) in stamps {
        sql.push_str(&format!(
            "insert into stamp values('{}',{mtime},{size});\n",
            rel.replace('\'', "''")
        ));
    }
    sql.push_str(&format!(
        "insert or replace into meta values('digest','{}');\n",
        digest.replace('\'', "''")
    ));
    let wrote = Command::new("sqlite3").arg(&path).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().and_then(|mut child| {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(sql.as_bytes())?;
        }
        child.wait()
    });
    let ok = matches!(wrote, Ok(status) if status.success()) && path.is_file();
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    ok
}

fn client_get(args: &[String]) -> i32 {
    let (opts, argv) = parse_opts(args);
    let cli = opts.get("cli").cloned().unwrap_or_default();
    let extra = opts.get("extra").cloned().unwrap_or_default();
    let extras: Vec<String> = if extra.is_empty() { Vec::new() } else { vec![extra] };
    // --extra may repeat; parse_opts keeps the last. Collect repeats below.
    let extras = collect_extra(args, extras);
    let key = request_key(
        opts.get("ns").map(String::as_str).unwrap_or("top"),
        &cli,
        &argv,
        &realpath(&env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).to_string_lossy()),
        &extras,
    );
    if let Some(fd) = opts.get("key-fd") {
        if let Ok(fd) = fd.parse::<i32>() {
            let _ = write_fd(fd, key.as_bytes());
        }
    }
    let root = opts.get("root").cloned().unwrap_or_default();
    let req = format!("{{\"op\":\"get\",\"key\":\"{key}\",\"root\":{}}}", json_string(&root));
    let Some(reply) = call_sock(&socket_path(), &req, 5.0) else {
        return MISS;
    };
    if reply.get("hit").and_then(Json::as_bool) != Some(true) {
        return MISS;
    }
    if let Some(meta_out) = opts.get("meta-out") {
        if let Some(meta) = reply.get("meta").and_then(Json::as_str) {
            let _ = fs::write(meta_out, unb64(meta));
        }
    }
    let _ = std::io::stdout().write_all(&unb64(reply.get("out").and_then(Json::as_str).unwrap_or("")));
    let _ = std::io::stderr().write_all(&unb64(reply.get("err").and_then(Json::as_str).unwrap_or("")));
    reply.get("rc").and_then(Json::as_i64).unwrap_or(1) as i32
}

fn collect_extra(args: &[String], fallback: Vec<String>) -> Vec<String> {
    let mut extra = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            break;
        }
        if args[i] == "--extra" {
            if let Some(value) = args.get(i + 1) {
                extra.push(value.clone());
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    if extra.is_empty() { fallback } else { extra }
}

fn client_put(args: &[String]) -> i32 {
    let (opts, argv) = parse_opts(args);
    for name in ["stdout", "stderr"] {
        if let Some(path) = opts.get(name) {
            if !path.is_empty() && !Path::new(path).is_file() {
                return 1;
            }
        }
    }
    let replay = if opts.get("replay").map(String::as_str) == Some("1") {
        let cli = realpath(opts.get("cli").map(String::as_str).unwrap_or(""));
        let mut full = vec![cli];
        full.extend(argv);
        Some(Replay {
            argv: full,
            cwd: env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).to_string_lossy().into_owned(),
            env: env::vars().collect(),
        })
    } else {
        None
    };
    let meta = opts.get("meta").filter(|path| Path::new(path).exists()).map(|path| read_bytes(path));
    let mut req = String::from("{\"op\":\"put\"");
    req.push_str(",\"key\":");
    json_escape(opts.get("key").map(String::as_str).unwrap_or(""), &mut req);
    req.push_str(",\"root\":");
    json_escape(opts.get("root").map(String::as_str).unwrap_or(""), &mut req);
    req.push_str(",\"gen\":");
    json_escape(opts.get("gen").map(String::as_str).unwrap_or(""), &mut req);
    req.push_str(",\"start\":");
    req.push_str(opts.get("start").map(String::as_str).unwrap_or("0"));
    req.push_str(",\"out\":");
    json_escape(&b64(&read_bytes(opts.get("stdout").map(String::as_str).unwrap_or(""))), &mut req);
    req.push_str(",\"err\":");
    json_escape(&b64(&read_bytes(opts.get("stderr").map(String::as_str).unwrap_or(""))), &mut req);
    req.push_str(",\"rc\":");
    req.push_str(opts.get("rc").map(String::as_str).unwrap_or("1"));
    req.push_str(",\"meta\":");
    match meta {
        Some(bytes) => json_escape(&b64(&bytes), &mut req),
        None => req.push_str("null"),
    }
    req.push_str(",\"replay\":");
    match replay {
        Some(replay) => {
            req.push_str("{\"argv\":[");
            for (index, arg) in replay.argv.iter().enumerate() {
                if index > 0 {
                    req.push(',');
                }
                json_escape(arg, &mut req);
            }
            req.push_str("],\"cwd\":");
            json_escape(&replay.cwd, &mut req);
            req.push_str(",\"env\":{");
            for (index, (name, value)) in replay.env.iter().enumerate() {
                if index > 0 {
                    req.push(',');
                }
                json_escape(name, &mut req);
                req.push(':');
                json_escape(value, &mut req);
            }
            req.push_str("}}");
        }
        None => req.push_str("null"),
    }
    req.push('}');
    match call_sock(&socket_path(), &req, 5.0) {
        Some(reply) if reply.get("stored").and_then(Json::as_bool) == Some(true) => 0,
        _ => 1,
    }
}

fn client_key(args: &[String]) -> i32 {
    let (opts, argv) = parse_opts(args);
    let extras = collect_extra(args, Vec::new());
    let key = request_key(
        opts.get("ns").map(String::as_str).unwrap_or("top"),
        opts.get("cli").map(String::as_str).unwrap_or(""),
        &argv,
        &realpath(opts.get("cwd").map(String::as_str).unwrap_or(&env::current_dir().unwrap_or_default().to_string_lossy())),
        &extras,
    );
    println!("{key}");
    0
}

fn client_simple(cmd: &str) -> i32 {
    let req = format!("{{\"op\":\"{cmd}\"}}");
    let Some(reply) = call_sock(&socket_path(), &req, 5.0) else {
        println!("{}", if cmd == "status" { "service=stopped" } else { "service=unavailable" });
        return 3;
    };
    if cmd == "status" {
        let stats = reply.get("stats");
        let roots = reply.get("roots").and_then(Json::as_list).map(|list| list.len()).unwrap_or(0);
        println!(
            "service=running pid={} uptime_seconds={} entries={} roots={} hits={} misses={} stores={} rejected={} invalidations={} prewarmed={} ttl_seconds={} sweep_seconds={}",
            reply.get("pid").and_then(Json::as_i64).unwrap_or(0),
            fmt_g(reply.get("uptime_seconds").and_then(Json::as_f64).unwrap_or(0.0)),
            reply.get("entries").and_then(Json::as_i64).unwrap_or(0),
            roots,
            stat_num(stats, "hits"),
            stat_num(stats, "misses"),
            stat_num(stats, "stores"),
            stat_num(stats, "rejected"),
            stat_num(stats, "invalidations"),
            stat_num(stats, "prewarmed"),
            fmt_g(reply.get("ttl_seconds").and_then(Json::as_f64).unwrap_or(0.0)),
            fmt_g(reply.get("sweep_seconds").and_then(Json::as_f64).unwrap_or(0.0)),
        );
        if let Some(list) = reply.get("roots").and_then(Json::as_list) {
            for root in list {
                println!(
                    "root ready={} files={} sweep_seconds={} epoch={}",
                    if root.get("ready").and_then(Json::as_bool) == Some(true) { "true" } else { "false" },
                    root.get("files").and_then(Json::as_i64).unwrap_or(0),
                    root.get("sweep_seconds").map(Json::raw_number).unwrap_or_else(|| "0".into()),
                    root.get("epoch").and_then(Json::as_i64).unwrap_or(0),
                );
            }
        }
        return 0;
    }
    println!("service={}", if cmd == "stop" { "stopping" } else { "running" });
    0
}

fn stat_num(stats: Option<&Json>, key: &str) -> i64 {
    stats.and_then(|stats| stats.get(key)).and_then(Json::as_i64).unwrap_or(0)
}

fn parse_opts(args: &[String]) -> (HashMap<String, String>, Vec<String>) {
    let mut opts = HashMap::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            rest = args[i + 1..].to_vec();
            break;
        }
        if args[i].starts_with("--") && i + 1 < args.len() {
            opts.insert(args[i][2..].to_string(), args[i + 1].clone());
            i += 2;
            continue;
        }
        i += 1;
    }
    (opts, rest)
}

fn request_key(ns: &str, cli: &str, argv: &[String], cwd: &str, extra: &[String]) -> String {
    let mut blob = String::from("[");
    blob.push_str(&PROTOCOL.to_string());
    blob.push(',');
    json_escape(ns, &mut blob);
    blob.push(',');
    blob.push('[');
    for (index, stamp) in cli_identity(cli).iter().enumerate() {
        if index > 0 {
            blob.push(',');
        }
        json_escape(stamp, &mut blob);
    }
    blob.push(']');
    blob.push(',');
    json_escape(cwd, &mut blob);
    blob.push(',');
    blob.push('[');
    for (index, arg) in argv.iter().enumerate() {
        if index > 0 {
            blob.push(',');
        }
        json_escape(arg, &mut blob);
    }
    blob.push(']');
    blob.push(',');
    blob.push('[');
    for (index, (key, value)) in key_env_process().iter().enumerate() {
        if index > 0 {
            blob.push(',');
        }
        blob.push('[');
        json_escape(key, &mut blob);
        blob.push(',');
        json_escape(value, &mut blob);
        blob.push(']');
    }
    blob.push(']');
    blob.push(',');
    let mut extra = extra.to_vec();
    extra.sort();
    blob.push('[');
    for (index, item) in extra.iter().enumerate() {
        if index > 0 {
            blob.push(',');
        }
        json_escape(item, &mut blob);
    }
    blob.push_str("]]");
    vault::hex_sha256(blob.as_bytes())
}

fn cli_identity(cli: &str) -> Vec<String> {
    let real = realpath(cli);
    let base = Path::new(&real).parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let mut stamps = vec![real.clone()];
    let mut candidates = vec![PathBuf::from(&real), base.join("VERSION")];
    for folder in [Path::new(&real).parent().unwrap_or(Path::new(".")).to_path_buf(), base.join("lib")] {
        if let Ok(entries) = fs::read_dir(&folder) {
            let mut names: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("py")).collect();
            names.sort();
            candidates.extend(names);
        }
    }
    for path in candidates {
        match fs::metadata(&path) {
            Ok(meta) => stamps.push(format!(
                "{}:{}:{}",
                path.display(),
                meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
                meta.len()
            )),
            Err(_) => stamps.push(format!("{}:-", path.display())),
        }
    }
    stamps
}

fn key_env_process() -> Vec<(String, String)> {
    let mut merged: HashMap<String, String> = env::vars().filter(|(key, _)| !key.starts_with("LLM_BRAIN_")).collect();
    for (name, value) in env::vars() {
        if name.starts_with("LLM_BRAIN_") && name.len() > 10 && !value.is_empty() {
            let canon = format!("MEMTHENA_{}", &name[10..]);
            if merged.get(&canon).map(|current| current.is_empty()).unwrap_or(true) {
                merged.insert(canon, value);
            }
        }
    }
    let mut pairs: Vec<(String, String)> = merged
        .into_iter()
        .filter(|(key, _)| !volatile(key))
        .collect();
    pairs.sort();
    pairs
}

fn key_env_json(text: &str) -> Vec<(String, String)> {
    let Some(Json::Map(pairs)) = parse_json(text) else {
        return Vec::new();
    };
    let mut env = HashMap::new();
    for (key, value) in pairs {
        if let Some(value) = value.as_str() {
            env.insert(key, value.to_string());
        }
    }
    let mut merged: HashMap<String, String> = env.iter().filter(|(key, _)| !key.starts_with("LLM_BRAIN_")).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (name, value) in &env {
        if name.starts_with("LLM_BRAIN_") && name.len() > 10 && !value.is_empty() {
            let canon = format!("MEMTHENA_{}", &name[10..]);
            if merged.get(&canon).map(|current| current.is_empty()).unwrap_or(true) {
                merged.insert(canon, value.clone());
            }
        }
    }
    let mut out: Vec<(String, String)> = merged.into_iter().filter(|(key, _)| !volatile(key)).collect();
    out.sort();
    out
}

fn volatile(key: &str) -> bool {
    matches!(key, "PWD" | "OLDPWD" | "SHLVL" | "_" | "TMPDIR" | "XDG_CACHE_HOME" | "TERM" | "COLUMNS" | "LINES" | "PS1" | "PS2" | "PS4" | "BASH_XTRACEFD" | "LD_PRELOAD" | "PYTHONDONTWRITEBYTECODE" | "PYTHONPYCACHEPREFIX")
        || key.starts_with("MEMTHENA_SERVICE")
        || key.starts_with("BASH_FUNC_")
        || key.starts_with("LBCOUNT")
        || key.starts_with("SSH_")
        || key.starts_with("TERM_")
}

fn generation(root: &str) -> String {
    let path = Path::new(root).join(".locks").join("generation");
    match fs::read(&path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
            let trimmed = text.trim();
            if trimmed.is_empty() { "empty".into() } else { trimmed.to_string() }
        }
        Err(_) => "none".into(),
    }
}

fn socket_path() -> String {
    env::var("MEMTHENA_SERVICE_SOCKET").unwrap_or_else(|_| {
        let cache = env::var("XDG_CACHE_HOME").unwrap_or_else(|_| format!("{}/.cache", env::var("HOME").unwrap_or_else(|_| "/".into())));
        format!("{cache}/llm-brain/service.sock")
    })
}

fn cache_dir() -> String {
    env::var("MEMTHENA_SERVICE_CACHE").unwrap_or_else(|_| {
        let cache = env::var("XDG_CACHE_HOME").unwrap_or_else(|_| format!("{}/.cache", env::var("HOME").unwrap_or_else(|_| "/".into())));
        format!("{cache}/llm-brain/service")
    })
}

fn socket_safe(path: &str) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let parent = Path::new(path).parent().unwrap_or(Path::new("."));
    let Ok(parent_meta) = fs::metadata(parent) else {
        return false;
    };
    use std::os::unix::fs::FileTypeExt;
    if !meta.file_type().is_socket() {
        return false;
    }
    let uid = unsafe { libc::getuid() };
    if meta.uid() != uid || parent_meta.uid() != uid {
        return false;
    }
    meta.mode() & 0o077 == 0 && parent_meta.mode() & 0o077 == 0
}

fn call_sock(path: &str, req: &str, timeout: f64) -> Option<Json> {
    if !socket_safe(path) {
        return None;
    }
    let mut conn = UnixStream::connect(path).ok()?;
    let _ = conn.set_read_timeout(Some(Duration::from_secs_f64(timeout)));
    let _ = conn.set_write_timeout(Some(Duration::from_secs_f64(timeout)));
    send_raw(&mut conn, req.as_bytes()).ok()?;
    let text = recv_raw(&mut conn)?;
    parse_json(&text)
}

fn send_json(conn: &mut UnixStream, text: &str) -> std::io::Result<()> {
    send_raw(conn, text.as_bytes())
}

fn send_raw(conn: &mut UnixStream, data: &[u8]) -> std::io::Result<()> {
    conn.write_all(&(data.len() as u32).to_be_bytes())?;
    conn.write_all(data)
}

fn recv_json(conn: &mut UnixStream) -> Option<Json> {
    parse_json(&recv_raw(conn)?)
}

fn recv_raw(conn: &mut UnixStream) -> Option<String> {
    let mut head = [0u8; 4];
    conn.read_exact(&mut head).ok()?;
    let size = u32::from_be_bytes(head) as usize;
    if size > 256 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; size];
    conn.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

fn realpath(path: &str) -> String {
    fs::canonicalize(path).map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
}

fn read_bytes(path: &str) -> Vec<u8> {
    if path.is_empty() {
        return Vec::new();
    }
    fs::read(path).unwrap_or_default()
}

fn write_fd(fd: i32, data: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).open(format!("/dev/fd/{fd}"))?;
    let _ = fd;
    file.write_all(data)
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn env_f64(name: &str, default: f64) -> f64 {
    env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

fn env_usize(name: &str, default: usize) -> usize {
    env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

fn round1(value: f64) -> String {
    format!("{:.1}", value)
}
fn round3(value: f64) -> String {
    format!("{:.3}", value)
}
fn fmt_g(value: f64) -> String {
    let text = format!("{value}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text }
}

fn b64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(TABLE[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < data.len() {
            out.push(TABLE[(b2 & 63) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn unb64(text: &str) -> Vec<u8> {
    fn val(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = text.bytes().filter(|byte| *byte != b'=' && !byte.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let a = val(bytes[i]).unwrap_or(0);
        let b = bytes.get(i + 1).and_then(|byte| val(*byte)).unwrap_or(0);
        let c = bytes.get(i + 2).and_then(|byte| val(*byte)).unwrap_or(0);
        let d = bytes.get(i + 3).and_then(|byte| val(*byte)).unwrap_or(0);
        out.push((a << 2) | (b >> 4));
        if i + 2 < bytes.len() {
            out.push((b << 4) | (c >> 2));
        }
        if i + 3 < bytes.len() {
            out.push((c << 6) | d);
        }
        i += 4;
    }
    out
}

fn json_string(value: &str) -> String {
    let mut out = String::new();
    json_escape(value, &mut out);
    out
}

fn json_escape(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 || (ch as u32) > 0x7e => {
                let code = ch as u32;
                if code > 0xffff {
                    let n = code - 0x10000;
                    out.push_str(&format!("\\u{:04x}\\u{:04x}", 0xd800 + (n >> 10), 0xdc00 + (n & 0x3ff)));
                } else {
                    out.push_str(&format!("\\u{code:04x}"));
                }
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn clone_entry(entry: &Entry) -> Entry {
    Entry {
        key: entry.key.clone(),
        root: entry.root.clone(),
        gen: entry.gen.clone(),
        epoch: entry.epoch,
        created: entry.created,
        out: entry.out.clone(),
        err: entry.err.clone(),
        rc: entry.rc,
        meta: entry.meta.clone(),
        hits: entry.hits,
        replay: entry.replay.as_ref().map(clone_replay),
    }
}

fn clone_replay(replay: &Replay) -> Replay {
    Replay {
        argv: replay.argv.clone(),
        cwd: replay.cwd.clone(),
        env: replay.env.clone(),
    }
}

fn parse_replay(value: &Json) -> Option<Replay> {
    let argv: Vec<String> = value.get("argv")?.as_list()?.iter().filter_map(|item| item.as_str().map(str::to_string)).collect();
    if !replay_argv_pinned(&argv) {
        return None;
    }
    let cwd = value.get("cwd")?.as_str()?.to_string();
    let mut env = Vec::new();
    if let Some(Json::Map(pairs)) = value.get("env") {
        for (key, item) in pairs {
            if replay_env_allowed(key) {
                if let Some(text) = item.as_str() {
                    env.push((key.clone(), text.to_string()));
                }
            }
        }
    }
    Some(Replay { argv, cwd, env })
}

fn replay_argv_pinned(argv: &[String]) -> bool {
    let Some(arg0) = argv.first() else {
        return false;
    };
    let real = realpath(arg0);
    let name = Path::new(&real).file_name().and_then(|name| name.to_str()).unwrap_or("");
    if name != "memthena" && name != "llm-brain" {
        return false;
    }
    if !allowed_cli().iter().any(|allowed| allowed == &real) {
        return false;
    }
    replay_command_allowed(argv)
}

// The lookup cache stores replays only for the read-only top-level lookups
// accepted by lookup_top_cacheable in bin/memthena: search, brief PROJECT_ID,
// browse show, and memory browse show, optionally after --root/--cwd/--project-id.
fn replay_command_allowed(argv: &[String]) -> bool {
    let mut index = 1;
    while index < argv.len() {
        match argv[index].as_str() {
            "--root" | "--cwd" | "--project-id" => {
                if index + 1 >= argv.len() {
                    return false;
                }
                index += 2;
            }
            _ => break,
        }
    }
    let Some(command) = argv.get(index).map(String::as_str) else {
        return false;
    };
    let rest = &argv[index + 1..];
    match command {
        "search" => !rest.iter().any(|arg| matches!(arg.as_str(), "--receipt" | "--metadata-file" | "--help" | "-h" | "help")),
        "brief" => {
            let Some(project) = rest.first() else {
                return false;
            };
            if project.is_empty() || project.starts_with('-') {
                return false;
            }
            !rest.iter().any(|arg| matches!(arg.as_str(), "--source-root" | "--reattach-since" | "--help" | "-h"))
        }
        "browse" => rest.first().map(String::as_str) == Some("show"),
        "memory" => rest.first().map(String::as_str) == Some("browse") && rest.get(1).map(String::as_str) == Some("show"),
        _ => false,
    }
}

fn allowed_cli() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(exe) = env::current_exe() else {
        return out;
    };
    let mut dirs = Vec::new();
    if let Some(dir) = exe.parent() {
        dirs.push(dir.to_path_buf());
        if let Some(parent) = dir.parent() {
            dirs.push(parent.join("bin"));
            dirs.push(parent.to_path_buf());
        }
    }
    for dir in dirs {
        for name in ["memthena", "llm-brain"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                let real = realpath(&candidate.to_string_lossy());
                if !out.iter().any(|seen| seen == &real) {
                    out.push(real);
                }
            }
        }
    }
    out
}

fn replay_env_allowed(key: &str) -> bool {
    // PATH and variables that select executables or libraries are not taken
    // from the client: the prewarmer supplies a fixed PATH.
    if replay_env_selects_executable(key) {
        return false;
    }
    matches!(key, "HOME" | "USER" | "LOGNAME" | "LANG" | "LC_ALL" | "LC_CTYPE" | "TMPDIR" | "TZ")
        || key.starts_with("MEMTHENA_")
        || key.starts_with("LLM_BRAIN_")
        || key.starts_with("XDG_")
}

fn replay_env_selects_executable(key: &str) -> bool {
    let name = key.strip_prefix("LLM_BRAIN_").or_else(|| key.strip_prefix("MEMTHENA_")).unwrap_or(key);
    key == "PATH"
        || matches!(
            name,
            "CORE_BIN"
                | "MODEL_PYTHON"
                | "OKF_PYTHON"
                | "OKF_HELPER"
                | "EMBEDDER"
                | "QUERY_EMBEDDER"
                | "CORE_EMBED_CMD"
                | "REFLECTOR"
                | "ONNXRUNTIME_LIB"
        )
}

const REPLAY_PATH: &str = "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin";

fn bind_private(path: &str) -> std::io::Result<UnixListener> {
    // Sockets are created 0666. 0177 leaves 0600 with no bind-then-chmod window.
    let previous = unsafe { libc::umask(0o177) };
    let bound = UnixListener::bind(path);
    unsafe { libc::umask(previous) };
    bound
}

fn peer_is_self(conn: &UnixStream) -> bool {
    let Some(uid) = peer_uid(conn) else {
        return false;
    };
    uid == unsafe { libc::getuid() }
}

fn peer_uid(conn: &UnixStream) -> Option<u32> {
    let fd = conn.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut libc::ucred as *mut libc::c_void,
                &mut len,
            )
        };
        if rc == 0 { Some(cred.uid) } else { None }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
        if rc == 0 { Some(uid) } else { None }
    }
}

#[derive(Clone, Debug)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Map(pairs) => pairs.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(value) => Some(value),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }
    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Number(value) => value.parse().ok(),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Number(value) => value.parse().ok(),
            Json::String(value) => value.parse().ok(),
            _ => None,
        }
    }
    fn as_list(&self) -> Option<&[Json]> {
        match self {
            Json::List(value) => Some(value),
            _ => None,
        }
    }
    fn raw_number(&self) -> String {
        match self {
            Json::Number(value) => value.clone(),
            _ => "0".into(),
        }
    }
}

fn parse_json(text: &str) -> Option<Json> {
    let mut parser = Parser { bytes: text.as_bytes(), index: 0 };
    let value = parser.value().ok()?;
    Some(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl Parser<'_> {
    fn skip(&mut self) {
        while matches!(self.bytes.get(self.index), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.index += 1;
        }
    }
    fn value(&mut self) -> Result<Json, ()> {
        self.skip();
        match self.bytes.get(self.index) {
            Some(b'n') => self.lit(b"null", Json::Null),
            Some(b't') => self.lit(b"true", Json::Bool(true)),
            Some(b'f') => self.lit(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => self.list(),
            Some(b'{') => self.map(),
            Some(_) => self.number(),
            None => Err(()),
        }
    }
    fn lit(&mut self, token: &[u8], value: Json) -> Result<Json, ()> {
        if self.bytes.get(self.index..self.index + token.len()) == Some(token) {
            self.index += token.len();
            Ok(value)
        } else {
            Err(())
        }
    }
    fn string(&mut self) -> Result<String, ()> {
        self.index += 1;
        let mut out = String::new();
        while let Some(&byte) = self.bytes.get(self.index) {
            self.index += 1;
            match byte {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self.bytes.get(self.index).ok_or(())?;
                    self.index += 1;
                    match esc {
                        b'"' | b'\\' | b'/' => out.push(esc as char),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = std::str::from_utf8(self.bytes.get(self.index..self.index + 4).ok_or(())?).map_err(|_| ())?;
                            self.index += 4;
                            let code = u32::from_str_radix(hex, 16).map_err(|_| ())?;
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return Err(()),
                    }
                }
                _ => {
                    self.index -= 1;
                    let rest = std::str::from_utf8(&self.bytes[self.index..]).map_err(|_| ())?;
                    let ch = rest.chars().next().ok_or(())?;
                    out.push(ch);
                    self.index += ch.len_utf8();
                }
            }
        }
        Err(())
    }
    fn list(&mut self) -> Result<Json, ()> {
        self.index += 1;
        let mut items = Vec::new();
        self.skip();
        if self.bytes.get(self.index) == Some(&b']') {
            self.index += 1;
            return Ok(Json::List(items));
        }
        loop {
            items.push(self.value()?);
            self.skip();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return Ok(Json::List(items));
                }
                _ => return Err(()),
            }
        }
    }
    fn map(&mut self) -> Result<Json, ()> {
        self.index += 1;
        let mut items = Vec::new();
        self.skip();
        if self.bytes.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Ok(Json::Map(items));
        }
        loop {
            self.skip();
            if self.bytes.get(self.index) != Some(&b'"') {
                return Err(());
            }
            let key = self.string()?;
            self.skip();
            if self.bytes.get(self.index) != Some(&b':') {
                return Err(());
            }
            self.index += 1;
            items.push((key, self.value()?));
            self.skip();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Json::Map(items));
                }
                _ => return Err(()),
            }
        }
    }
    fn number(&mut self) -> Result<Json, ()> {
        let start = self.index;
        if self.bytes.get(self.index) == Some(&b'-') {
            self.index += 1;
        }
        while matches!(self.bytes.get(self.index), Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')) {
            self.index += 1;
        }
        if start == self.index {
            return Err(());
        }
        Ok(Json::Number(String::from_utf8_lossy(&self.bytes[start..self.index]).into_owned()))
    }
}

#[cfg(test)]
mod replay_regression {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn replay_keeps_read_only_lookups_and_rejects_mutations() {
        // Exercise the command filter directly: the test binary is not named memthena.
        let cli = "memthena";
        let ok = [
            vec![cli, "search", "proj", "query"],
            vec![cli, "--root", "/tmp/vault", "search", "proj", "query"],
            vec![cli, "brief", "proj"],
            vec![cli, "browse", "show", "proj"],
            vec![cli, "memory", "browse", "show"],
        ];
        for case in ok {
            assert!(replay_command_allowed(&args(&case)), "{case:?}");
        }
        let bad = [
            vec![cli, "update", "apply"],
            vec![cli, "migrate"],
            vec![cli, "search", "proj", "query", "--metadata-file", "/tmp/x"],
            vec![cli, "browse", "list"],
            vec![cli, "memory", "browse"],
            vec![cli, "--root"],
        ];
        for case in bad {
            assert!(!replay_command_allowed(&args(&case)), "{case:?}");
        }
    }

    #[test]
    fn replay_drops_client_path_and_executable_overrides() {
        for key in ["PATH", "MEMTHENA_CORE_BIN", "LLM_BRAIN_CORE_BIN", "MEMTHENA_MODEL_PYTHON", "MEMTHENA_OKF_PYTHON", "MEMTHENA_EMBEDDER"] {
            assert!(!replay_env_allowed(key), "{key}");
        }
        for key in ["HOME", "MEMTHENA_ROOT", "XDG_CACHE_HOME", "LANG"] {
            assert!(replay_env_allowed(key), "{key}");
        }
    }
}
