use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_TEXT: usize = 65536;
const TOOL_TIMEOUT: u64 = 120;
const PROTOCOL: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Clone)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) if n.fract() == 0.0 => Some(*n as i64),
            _ => None,
        }
    }
}

fn parse_json(text: &str) -> Result<Json, ()> {
    let mut p = Parser { b: text.as_bytes(), i: 0 };
    p.skip();
    let value = p.value()?;
    p.skip();
    if p.i != p.b.len() {
        return Err(());
    }
    Ok(value)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn skip(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Result<Json, ()> {
        self.skip();
        match self.b.get(self.i) {
            Some(b'n') => self.lit(b"null", Json::Null),
            Some(b't') => self.lit(b"true", Json::Bool(true)),
            Some(b'f') => self.lit(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[') => self.array(),
            Some(b'{') => self.object(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(()),
        }
    }
    fn lit(&mut self, lit: &[u8], value: Json) -> Result<Json, ()> {
        if self.b.get(self.i..self.i + lit.len()) == Some(lit) {
            self.i += lit.len();
            Ok(value)
        } else {
            Err(())
        }
    }
    fn string(&mut self) -> Result<String, ()> {
        self.i += 1;
        let mut out = String::new();
        while let Some(&b) = self.b.get(self.i) {
            self.i += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self.b.get(self.i).ok_or(())?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'u' => {
                            let cp = self.hex4()?;
                            if (0xD800..=0xDBFF).contains(&cp) {
                                if self.b.get(self.i) != Some(&b'\\') || self.b.get(self.i + 1) != Some(&b'u') {
                                    return Err(());
                                }
                                self.i += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(());
                                }
                                let combined = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                                out.push(char::from_u32(combined).ok_or(())?);
                            } else if (0xDC00..=0xDFFF).contains(&cp) {
                                return Err(());
                            } else {
                                out.push(char::from_u32(cp).ok_or(())?);
                            }
                        }
                        _ => return Err(()),
                    }
                }
                _ => {
                    let start = self.i - 1;
                    let width = utf8_width(b);
                    let slice = self.b.get(start..start + width).ok_or(())?;
                    out.push_str(std::str::from_utf8(slice).map_err(|_| ())?);
                    self.i = start + width;
                }
            }
        }
        Err(())
    }
    fn hex4(&mut self) -> Result<u32, ()> {
        let hex = std::str::from_utf8(self.b.get(self.i..self.i + 4).ok_or(())?).map_err(|_| ())?;
        self.i += 4;
        u32::from_str_radix(hex, 16).map_err(|_| ())
    }
    fn number(&mut self) -> Result<Json, ()> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        while matches!(self.b.get(self.i), Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')) {
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?;
        Ok(Json::Num(text.parse().map_err(|_| ())?))
    }
    fn array(&mut self) -> Result<Json, ()> {
        self.i += 1;
        let mut items = Vec::new();
        self.skip();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(()),
            }
        }
    }
    fn object(&mut self) -> Result<Json, ()> {
        self.i += 1;
        let mut items = Vec::new();
        self.skip();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(Json::Obj(items));
        }
        loop {
            self.skip();
            if self.b.get(self.i) != Some(&b'"') {
                return Err(());
            }
            let key = self.string()?;
            self.skip();
            if self.b.get(self.i) != Some(&b':') {
                return Err(());
            }
            self.i += 1;
            let value = self.value()?;
            items.push((key, value));
            self.skip();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Obj(items));
                }
                _ => return Err(()),
            }
        }
    }
}

fn utf8_width(b: u8) -> usize {
    if b < 0x80 { 1 } else if b < 0xe0 { 2 } else if b < 0xf0 { 3 } else { 4 }
}

fn dump(value: &Json) -> String {
    match value {
        Json::Null => "null".into(),
        Json::Bool(true) => "true".into(),
        Json::Bool(false) => "false".into(),
        Json::Num(n) => {
            if n.fract() == 0.0 { format!("{}", *n as i64) } else { format!("{n}") }
        }
        Json::Str(s) => dump_str(s),
        Json::Arr(items) => format!("[{}]", items.iter().map(dump).collect::<Vec<_>>().join(", ")),
        Json::Obj(items) => format!("{{{}}}", items.iter().map(|(k, v)| format!("{}: {}", dump_str(k), dump(v))).collect::<Vec<_>>().join(", ")),
    }
}

fn dump_str(text: &str) -> String {
    dump_str_mode(text, false)
}

fn dump_str_ascii(text: &str) -> String {
    dump_str_mode(text, true)
}

fn dump_str_mode(text: &str, ascii: bool) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (ascii && (c as u32) > 0x7e) => {
                let cp = c as u32;
                if cp > 0xffff {
                    let n = cp - 0x10000;
                    out.push_str(&format!("\\u{:04x}\\u{:04x}", 0xd800 + (n >> 10), 0xdc00 + (n & 0x3ff)));
                } else {
                    out.push_str(&format!("\\u{:04x}", cp));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn obj(pairs: Vec<(&str, Json)>) -> Json {
    Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn s(text: &str) -> Json { Json::Str(text.to_string()) }

fn fill_compat_env() {
    let pairs: Vec<(String, String)> = env::vars().collect();
    for (name, value) in pairs {
        if let Some(rest) = name.strip_prefix("LLM_BRAIN_") {
            let key = format!("MEMTHENA_{rest}");
            if !value.is_empty() && env::var(&key).unwrap_or_default().is_empty() {
                env::set_var(key, value);
            }
        }
    }
}

fn executable(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file() && m.mode() & 0o111 != 0).unwrap_or(false)
}

fn core_bin() -> Option<PathBuf> {
    if let Ok(over) = env::var("MEMTHENA_CORE_BIN") {
        if !over.is_empty() && executable(Path::new(&over)) {
            return Some(PathBuf::from(over));
        }
    }
    let exe = env::current_exe().ok()?;
    if executable(&exe) {
        Some(exe)
    } else {
        None
    }
}

fn run_timed(mut cmd: Command, secs: u64) -> Option<std::process::Output> {
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = std::io::Read::read_to_end(pipe, &mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = std::io::Read::read_to_end(pipe, &mut buf);
        }
        buf
    });
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= Duration::from_secs(secs) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_thread.join();
                let _ = err_thread.join();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    };
    Some(std::process::Output {
        status,
        stdout: out_thread.join().unwrap_or_default(),
        stderr: err_thread.join().unwrap_or_default(),
    })
}

struct Server {
    cli: String,
    root: String,
    read_only: bool,
    cwd: String,
    pinned: String,
    tools: String,
    scratch: PathBuf,
    env: HashMap<String, String>,
    structured: Option<Json>,
}

fn create_private_scratch() -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let base = env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..32u32 {
        let candidate = base.join(format!(
            "memthena-mcp-{}-{}-{}",
            std::process::id(),
            nanos,
            attempt
        ));
        match fs::DirBuilder::new().mode(0o700).create(&candidate) {
            Ok(()) => {
                fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700))
                    .map_err(|e| e.to_string())?;
                let meta = fs::symlink_metadata(&candidate).map_err(|e| e.to_string())?;
                if !meta.file_type().is_dir() || meta.permissions().mode() & 0o077 != 0 {
                    let _ = fs::remove_dir(&candidate);
                    return Err("MCP scratch directory is not private".into());
                }
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    Err("could not create private MCP scratch directory".into())
}

impl Server {
    fn new(cli: String, root: String, read_only: bool, cwd: String, pinned: String, tools: String) -> Result<Self, String> {
        if tools != "full" && tools != "core" {
            return Err("--tools must be core or full".into());
        }
        let root = pin_brain(&root)?;
        let scratch = create_private_scratch()?;
        let mut envmap: HashMap<String, String> = env::vars().filter(|(k, _)| !k.starts_with("MEMTHENA_ROOT")).collect();
        envmap.insert("MEMTHENA_ROOT".into(), root.clone());
        envmap.insert("TMPDIR".into(), scratch.to_string_lossy().into_owned());
        envmap.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
        envmap.insert("MEMTHENA_VIA_MCP".into(), "1".into());
        let server = Self { cli, root, read_only, cwd, pinned, tools, scratch, env: envmap, structured: None };
        if core_bin().is_some() {
            let mut start = Command::new(&server.cli);
            start.args(["service", "start"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).current_dir(&server.cwd).env_clear().envs(&server.env);
            let _ = run_timed(start, 15);
        }
        Ok(server)
    }

    fn run(&mut self, args: &[String], report: bool) -> Result<(String, i32), String> {
        let mut cmd = Command::new(&self.cli);
        cmd.arg("--root").arg(&self.root).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).current_dir(&self.cwd);
        let mut envmap = self.env.clone();
        cmd.env_clear().envs(&envmap);
        let output = run_timed(cmd, TOOL_TIMEOUT).ok_or_else(|| "memthena command timed out".to_string())?;
        let code = output.status.code().unwrap_or(1);
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if report {
            let text = format!("{stdout}{stderr}").trim().to_string();
            if code != 0 && code != 1 {
                let last = text.lines().last().unwrap_or("").to_string();
                return Err(if last.is_empty() { format!("memthena exited {code}") } else { last });
            }
            return Ok((text, code));
        }
        if code != 0 {
            let text = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
            let last = text.lines().last().unwrap_or("").to_string();
            return Err(if last.is_empty() { format!("memthena exited {code}") } else { last });
        }
        Ok((stdout, 0))
    }

    fn text_arg(args: &Json, key: &str, required: bool) -> Result<String, String> {
        let value = match args.get(key) {
            None | Some(Json::Null) => String::new(),
            Some(Json::Str(s)) => s.clone(),
            Some(_) => return Err(format!("{key} must be a string")),
        };
        if required && value.trim().is_empty() {
            return Err(format!("{key} is required"));
        }
        if value.len() > MAX_TEXT {
            return Err(format!("{key} exceeds 64 KiB"));
        }
        Ok(value)
    }
    fn line_arg(args: &Json, key: &str, required: bool) -> Result<String, String> {
        let value = Self::text_arg(args, key, required)?;
        if value.contains('\n') || value.contains('\r') {
            return Err(format!("{key} must be a single line"));
        }
        Ok(value.trim().to_string())
    }
    fn int_arg(args: &Json, key: &str, default: i64, low: i64, high: i64) -> Result<i64, String> {
        let value = match args.get(key) {
            None => default,
            Some(Json::Bool(_)) => return Err(format!("{key} must be an integer between {low} and {high}")),
            Some(v) => v.as_i64().ok_or_else(|| format!("{key} must be an integer between {low} and {high}"))?,
        };
        if value < low || value > high {
            return Err(format!("{key} must be an integer between {low} and {high}"));
        }
        Ok(value)
    }
    fn paths_arg(args: &Json) -> Result<Vec<String>, String> {
        let values = match args.get("paths") {
            None | Some(Json::Null) => return Ok(Vec::new()),
            Some(Json::Arr(items)) if items.len() <= 32 => items,
            _ => return Err("paths must be a list of at most 32 relative paths".into()),
        };
        let mut out = Vec::new();
        for value in values {
            let Some(text) = value.as_str() else { return Err("paths must be relative paths inside the project".into()) };
            if text.is_empty() || text.contains('\n') || text.starts_with('/') || text.split('/').any(|p| p == "..") {
                return Err("paths must be relative paths inside the project".into());
            }
            out.push(text.to_string());
        }
        Ok(out)
    }
    fn source_root(&self, args: &Json) -> Result<String, String> {
        let root = {
            let given = Self::line_arg(args, "source_root", false)?;
            if given.is_empty() { self.cwd.clone() } else { given }
        };
        if !Path::new(&root).is_dir() {
            return Err("source_root is not a directory".into());
        }
        Ok(root)
    }
    fn project(&mut self, args: &Json) -> Result<String, String> {
        let project_id = Self::line_arg(args, "project_id", false)?;
        if !self.pinned.is_empty() {
            if !project_id.is_empty() && project_id != self.pinned {
                return Err("this server is pinned to a different project".into());
            }
            return Ok(self.pinned.clone());
        }
        if !project_id.is_empty() {
            if !project_ok(&project_id) {
                return Err("invalid project_id".into());
            }
            return Ok(project_id);
        }
        let source = self.source_root(args)?;
        let (out, _) = self.run(&["--cwd".into(), source, "detect".into()], false)?;
        let mut scope = String::new();
        let mut found = String::new();
        for line in out.lines() {
            if let Some((k, v)) = line.split_once('=') {
                if k == "scope" { scope = v.to_string(); }
                if k == "project_id" { found = v.to_string(); }
            }
        }
        if scope != "existing-project" || found.is_empty() {
            return Err("no existing Memthena project for this source root; pass project_id".into());
        }
        Ok(found)
    }
    fn principal(args: &Json) -> Result<Vec<String>, String> {
        let principal = Self::line_arg(args, "principal", false)?;
        if principal.is_empty() { Ok(Vec::new()) } else { Ok(vec!["--principal".into(), principal]) }
    }
    fn budget(args: &Json, key: &str, flag: &str, value: i64) -> Vec<String> {
        let window = env::var("MEMTHENA_CONTEXT_WINDOW").unwrap_or_default();
        let window = window.trim();
        if args.get(key).is_none() && window.chars().all(|c| c.is_ascii_digit()) && window.parse::<i64>().unwrap_or(0) >= 512 {
            vec!["--context-window".into(), window.to_string()]
        } else {
            vec![flag.into(), value.to_string()]
        }
    }

    fn call(&mut self, name: &str, args: &Json) -> Result<String, String> {
        match name {
            "brain_search" => {
                let limit = Self::int_arg(args, "limit", 8, 1, 50)?;
                let mut command = vec!["search".into(), self.project(args)?, Self::line_arg(args, "query", true)?, "--limit".into(), limit.to_string(), "--current-only".into()];
                for path in Self::paths_arg(args)? {
                    command.push("--path".into());
                    command.push(path);
                }
                command.extend(Self::principal(args)?);
                // One execution returns content and metadata, including on a lookup-cache hit.
                let meta = self.scratch.join("search-metadata");
                let _ = fs::remove_file(&meta);
                command.extend(["--metadata-file".into(), meta.to_string_lossy().into_owned()]);
                let result = self.run(&command, false);
                let metadata = fs::read_to_string(&meta);
                let _ = fs::remove_file(&meta);
                let out = result?.0;
                let metadata = metadata.map_err(|_| "search metadata unavailable".to_string())?;
                let integer = |key: &str| -> Result<Json, String> {
                    let values: Vec<_> = metadata.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| *k == key).map(|(_, v)| v.trim()).collect();
                    if values.len() == 1 && !values[0].is_empty() && values[0].bytes().all(|b| b.is_ascii_digit()) {
                        if let Ok(n) = values[0].parse::<u32>() { return Ok(Json::Num(n as f64)); }
                    }
                    Err(format!("invalid search metadata: {key}"))
                };
                self.structured = Some(obj(vec![
                    ("applied_limit", integer("applied_limit")?),
                    ("dropped_below_vector_floor", integer("dropped_below_vector_floor")?),
                    ("lookup_service_fallback", Json::Bool(false)),
                ]));
                Ok(out)
            }
            "brain_pack_build" => {
                let mut command = vec!["pack".into(), "build".into(), self.project(args)?, "--task".into(), Self::line_arg(args, "task", true)?, "--agent".into(), "mcp".into()];
                command.extend(Self::budget(args, "budget_tokens", "--budget-tokens", Self::int_arg(args, "budget_tokens", 1200, 1, 32000)?));
                for path in Self::paths_arg(args)? {
                    command.push("--path".into());
                    command.push(path);
                }
                if let Some(risk) = args.get("action_risk") {
                    let risk = risk.as_str().unwrap_or("");
                    if !matches!(risk, "low" | "medium" | "high") {
                        return Err("action_risk must be low, medium or high".into());
                    }
                    command.push("--action-risk".into());
                    command.push(risk.into());
                }
                if let Some(layout) = args.get("layout") {
                    let layout = layout.as_str().unwrap_or("");
                    if !matches!(layout, "ranked" | "auto" | "timeline" | "current-first" | "side-by-side" | "steps") {
                        return Err("layout must be ranked, auto, timeline, current-first, side-by-side or steps".into());
                    }
                    command.push("--layout".into());
                    command.push(layout.into());
                }
                let task_type = Self::line_arg(args, "task_type", false)?;
                if !task_type.is_empty() {
                    command.push("--task-type".into());
                    command.push(task_type);
                }
                command.extend(Self::principal(args)?);
                let (output, _) = self.run(&command, false)?;
                let mut file = String::new();
                for part in output.split_whitespace() {
                    if let Some(value) = part.strip_prefix("file=") {
                        file = value.to_string();
                    }
                }
                if !file.is_empty() && Path::new(&file).is_file() {
                    let body = fs::read_to_string(&file).unwrap_or_default();
                    return Ok(format!("{output}\n{body}"));
                }
                Ok(output)
            }
            "brain_recall" => {
                let query = Self::text_arg(args, "query", true)?;
                let dir = self.scratch.join(format!("recall-{}", stamp()));
                fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let query_file = dir.join("query.txt");
                fs::write(&query_file, format!("{query}\n")).map_err(|e| e.to_string())?;
                let mut command = vec!["bridge".into(), "recall".into(), "--source-root".into(), self.source_root(args)?, "--query-file".into(), query_file.to_string_lossy().into_owned()];
                command.extend(Self::budget(args, "budget_tokens", "--budget-tokens", Self::int_arg(args, "budget_tokens", 4000, 1, 32000)?));
                let project_id = Self::line_arg(args, "project_id", false)?;
                command.push("--project-id".into());
                command.push(if project_id.is_empty() { self.project(args)? } else { project_id });
                command.extend(Self::principal(args)?);
                let (out, _) = self.run(&command, false)?;
                let _ = fs::remove_dir_all(&dir);
                let Ok(mut parsed @ Json::Obj(_)) = parse_json(&out) else { return Ok(out); };
                let limit = parsed.get("applied_limit").cloned().unwrap_or(Json::Null);
                let dropped = parsed.get("dropped_below_vector_floor").cloned().unwrap_or(Json::Num(0.0));
                let valid = |v: &Json| matches!(v, Json::Num(n) if *n >= 0.0 && n.fract() == 0.0);
                if !(matches!(limit, Json::Null) || valid(&limit)) || !valid(&dropped) { return Err("invalid recall metadata".into()); }
                let structured = obj(vec![("applied_limit", limit), ("dropped_below_vector_floor", dropped), ("lookup_service_fallback", Json::Bool(false))]);
                fn merge(target: &mut Json, source: &Json) {
                    if let (Json::Obj(items), Json::Obj(src)) = (target, source) {
                        for (k, v) in src {
                            if let Some(item) = items.iter_mut().find(|(key, _)| key == k) { item.1 = v.clone(); }
                            else { items.push((k.clone(), v.clone())); }
                        }
                    }
                }
                merge(&mut parsed, &structured);
                if let Json::Obj(items) = &mut parsed {
                    for (key, retrieval) in items.iter_mut() {
                        if key == "retrieval" { merge(retrieval, &structured); }
                    }
                }
                self.structured = Some(structured);
                Ok(dump(&parsed))
            }
            "brain_status" => {
                let mut command = vec!["maintenance".into(), "status".into(), self.project(args)?];
                command.extend(Self::principal(args)?);
                Ok(self.run(&command, false)?.0)
            }
            "brain_brief" => {
                let mut command = vec!["brief".into(), self.project(args)?];
                command.extend(Self::budget(args, "max_bytes", "--max-bytes", Self::int_arg(args, "max_bytes", 4000, 256, 16000)?));
                command.extend(Self::principal(args)?);
                Ok(self.run(&command, false)?.0)
            }
            "brain_share_audit" => {
                let principals = match args.get("as_principals") {
                    Some(Json::Arr(items)) if !items.is_empty() && items.len() <= 32 => items,
                    _ => return Err("as_principals must be a non-empty list of at most 32 principals".into()),
                };
                let mut command = vec!["share".into(), "audit".into(), self.project(args)?];
                for principal in principals {
                    let Some(text) = principal.as_str() else { return Err("as_principals must be single-line strings".into()) };
                    if text.trim().is_empty() || text.contains('\n') || text.contains('\r') {
                        return Err("as_principals must be single-line strings".into());
                    }
                    command.push("--as".into());
                    command.push(text.trim().into());
                }
                let agent = Self::line_arg(args, "agent", false)?;
                if !agent.is_empty() {
                    command.push("--agent".into());
                    command.push(agent);
                }
                let (output, code) = self.run(&command, true)?;
                if code == 1 {
                    return Err(if output.is_empty() { "share audit found a leak".into() } else { output });
                }
                Ok(output)
            }
            "brain_custody_verify" => {
                let project = self.project(args)?;
                let (output, code) = self.run(&["custody".into(), "verify".into(), project], true)?;
                if code == 1 {
                    return Err(if output.is_empty() { "custody verify found a mismatch or missing source".into() } else { output });
                }
                Ok(output)
            }
            "brain_capture" if !self.read_only => {
                let text = Self::text_arg(args, "text", true)?;
                let mut title = Self::line_arg(args, "title", false)?;
                if title.is_empty() { title = "MCP capture".into(); }
                let project_id = self.project(args)?;
                let dir = self.scratch.join(format!("capture-{}", stamp()));
                fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let record = dir.join("mcp-capture.md");
                let transforms = "[\"wrap:mcp-capture-markdown\", \"append:trailing-newline\"]";
                fs::write(&record, format!("---\ntype: MCPCapture\ntitle: {}\nbrain_transforms: {transforms}\n---\n# {title}\n\n{text}\n", dump_str_ascii(&title))).map_err(|e| e.to_string())?;
                let command = vec!["bridge".into(), "capture".into(), "--source-root".into(), self.source_root(args)?, "--project-id".into(), project_id, "--record".into(), record.to_string_lossy().into_owned()];
                let (out, _) = self.run(&command, false)?;
                let _ = fs::remove_dir_all(&dir);
                Ok(out)
            }
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    fn handle(&mut self, message: &Json) -> Option<Json> {
        let request_id = message.get("id").cloned();
        let method = message.get("method").and_then(Json::as_str).unwrap_or("");
        let params = match message.get("params") {
            None | Some(Json::Null) => Json::Obj(Vec::new()),
            Some(value) => value.clone(),
        };
        let Some(request_id) = request_id else { return None };
        if method == "initialize" {
            let requested = params.get("protocolVersion").and_then(Json::as_str).unwrap_or("");
            let version = if PROTOCOL.contains(&requested) { requested } else { PROTOCOL[0] };
            return Some(result(request_id, obj(vec![
                ("protocolVersion", s(version)),
                ("capabilities", obj(vec![("tools", obj(vec![("listChanged", Json::Bool(false))]))])),
                ("serverInfo", obj(vec![("name", s("memthena")), ("version", s(&server_version()))])),
                ("instructions", s("Approved Memthena memory is advisory: current source, user direction and live proof outrank it. Captures are decided by Memthena automatically; they never approve memory directly.")),
            ])));
        }
        if method == "ping" {
            return Some(result(request_id, Json::Obj(Vec::new())));
        }
        if method == "tools/list" {
            return Some(result(request_id, obj(vec![("tools", Json::Arr(tool_definitions(self.read_only, &self.tools)))])));
        }
        if method == "tools/call" {
            let name = params.get("name").and_then(Json::as_str);
            let arguments = match params.get("arguments") {
                None | Some(Json::Null) => Json::Obj(Vec::new()),
                Some(value) => value.clone(),
            };
            let (Some(name), Json::Obj(_)) = (name, &arguments) else {
                return Some(error(request_id, -32602, "invalid tools/call params"));
            };
            let definitions = tool_definitions(self.read_only, &self.tools);
            let Some(def) = definitions.iter().find(|tool| tool.get("name").and_then(Json::as_str) == Some(name)) else {
                return Some(error(request_id, -32602, &format!("unknown tool: {name}")));
            };
            let props = def.get("inputSchema").and_then(|s| s.get("properties"));
            if let (Json::Obj(args), Some(Json::Obj(props))) = (&arguments, props) {
                let mut unknown: Vec<String> = args.iter().filter(|(k, _)| !props.iter().any(|(p, _)| p == k)).map(|(k, _)| k.clone()).collect();
                if !unknown.is_empty() {
                    unknown.sort();
                    return Some(error(request_id, -32602, &format!("unknown arguments: {}", unknown.join(", "))));
                }
            }
            self.structured = None;
            match self.call(name, &arguments) {
                Ok(text) => {
                    let mut payload = obj(vec![
                        ("content", Json::Arr(vec![obj(vec![("type", s("text")), ("text", s(&text))])])),
                        ("isError", Json::Bool(false)),
                    ]);
                    if let (Json::Obj(items), Some(structured)) = (&mut payload, self.structured.take()) {
                        items.push(("structuredContent".into(), structured));
                    }
                    Some(result(request_id, payload))
                },
                Err(failure) => Some(result(request_id, obj(vec![
                    ("content", Json::Arr(vec![obj(vec![("type", s("text")), ("text", s(&format!("error: {failure}")))])])),
                    ("isError", Json::Bool(true)),
                ]))),
            }
        } else {
            Some(error(request_id, -32601, &format!("method not found: {method}")))
        }
    }
}

fn project_ok(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else { return false };
    if !(first.is_ascii_alphanumeric()) || id.len() > 128 {
        return false;
    }
    id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn pin_brain(root: &str) -> Result<String, String> {
    let path = Path::new(root);
    if !path.is_absolute() {
        return Err("brain root must be absolute".into());
    }
    if path.is_symlink() {
        return Err("brain root must not be a symlink".into());
    }
    let info = fs::metadata(path).map_err(|_| "brain root is unavailable".to_string())?;
    if !info.is_dir() {
        return Err("brain root is not a directory".into());
    }
    if info.uid() != unsafe { libc::getuid() } {
        return Err("brain root is owned by another OS user".into());
    }
    if info.mode() & 0o022 != 0 {
        return Err("brain root is writable by group or others; run: chmod 700 BRAIN".into());
    }
    if info.mode() & 0o077 != 0 {
        eprintln!("memthena mcp: warning: brain root is readable by other OS users; run: chmod 700 BRAIN");
    }
    fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).map_err(|_| "brain root is unavailable".into())
}

fn server_version() -> String {
    if let Ok(exe) = env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            let Some(here) = dir else { break };
            let candidate = here.join("VERSION");
            if let Ok(text) = fs::read_to_string(&candidate) {
                return text.trim().to_string();
            }
            dir = here.parent().map(Path::to_path_buf);
        }
    }
    "unknown".into()
}

fn result(id: Json, payload: Json) -> Json {
    obj(vec![("jsonrpc", s("2.0")), ("id", id), ("result", payload)])
}
fn error(id: Json, code: i64, message: &str) -> Json {
    obj(vec![("jsonrpc", s("2.0")), ("id", id), ("error", obj(vec![("code", Json::Num(code as f64)), ("message", s(message))]))])
}

fn stamp() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

fn text_prop(description: &str) -> Json {
    obj(vec![("type", s("string")), ("description", s(description))])
}

fn annotations(read_only: bool) -> Json {
    obj(vec![
        ("readOnlyHint", Json::Bool(read_only)),
        ("destructiveHint", Json::Bool(false)),
        ("idempotentHint", Json::Bool(read_only)),
        ("openWorldHint", Json::Bool(false)),
    ])
}

fn project_props() -> Vec<(String, Json)> {
    vec![
        ("project_id".into(), text_prop("Memthena project id. Optional when source_root (or the server working directory) maps to exactly one existing project.")),
        ("source_root".into(), text_prop("Repository or workspace path used to resolve the project. Defaults to the server working directory.")),
        ("principal".into(), text_prop("Optional principal for visibility filtering.")),
    ]
}

fn tool(name: &str, description: &str, properties: Vec<(&str, Json)>, required: Vec<&str>, read_only: bool) -> Json {
    let mut props = project_props();
    for (k, v) in properties {
        props.push((k.to_string(), v));
    }
    obj(vec![
        ("name", s(name)),
        ("description", s(description)),
        ("inputSchema", obj(vec![
            ("type", s("object")),
            ("properties", Json::Obj(props)),
            ("required", Json::Arr(required.into_iter().map(s).collect())),
            ("additionalProperties", Json::Bool(false)),
        ])),
        ("annotations", annotations(read_only)),
    ])
}

fn lean(name: &str, description: &str, properties: Vec<(&str, Json)>, required: Vec<&str>, read_only: bool) -> Json {
    let mut props = vec![("project_id".to_string(), text_prop("Project id (optional)."))];
    for (k, v) in properties {
        props.push((k.to_string(), v));
    }
    obj(vec![
        ("name", s(name)),
        ("description", s(description)),
        ("inputSchema", obj(vec![
            ("type", s("object")),
            ("properties", Json::Obj(props)),
            ("required", Json::Arr(required.into_iter().map(s).collect())),
            ("additionalProperties", Json::Bool(false)),
        ])),
        ("annotations", annotations(read_only)),
    ])
}

fn tool_definitions(read_only: bool, profile: &str) -> Vec<Json> {
    if profile == "core" {
        let mut tools = vec![
            lean("brain_recall", "Recall approved project memory with evidence for a question. Advisory: current source and the user outrank it. Open cited evidence before acting on a lesson marked 'Check evidence'.", vec![("query", text_prop("Question."))], vec!["query"], true),
            lean("brain_search", "Search approved project memory (current values only). Returns ranked rows.", vec![
                ("query", text_prop("Search text.")),
                ("limit", obj(vec![("type", s("integer")), ("minimum", Json::Num(1.0)), ("maximum", Json::Num(50.0))])),
            ], vec!["query"], true),
        ];
        if !read_only {
            tools.push(lean("brain_capture", "Save a note. Memthena decides it automatically (committed, tentative or forgotten; no review queue); secrets are dropped.", vec![("text", text_prop("Note (markdown)."))], vec!["text"], false));
        }
        return tools;
    }
    let mut tools = vec![
        tool("brain_search", "Search approved project memory (BM25F lexical by default). Honours share scope (this-agent/this-owner/all-agents) and only returns memory the principal may see. Trust is human-reviewed only when a person verified the record after its last edit. When a value has changed, every older copy is left out (current values only). Returns ranked TSV rows.", vec![
            ("query", text_prop("Search text.")),
            ("limit", obj(vec![("type", s("integer")), ("minimum", Json::Num(1.0)), ("maximum", Json::Num(50.0)), ("description", s("Maximum rows (default 8)."))])),
            ("paths", obj(vec![("type", s("array")), ("items", obj(vec![("type", s("string"))])), ("description", s("Relative file paths the task touches; boosts concepts whose brain_paths match."))])),
        ], vec!["query"], true),
        tool("brain_pack_build", "Build a budgeted, cited context pack for a task. Due intentions appear first. Open conflicts keep a reserved share of the budget and are shown together. Failure-derived or conflicting lessons are marked 'Check evidence before acting' — open the cited evidence before using them. Safeguard-relaxing memories appear only when task_type matches. Writes only a derived pack file.", vec![
            ("task", text_prop("Task description.")),
            ("budget_tokens", obj(vec![("type", s("integer")), ("minimum", Json::Num(1.0)), ("maximum", Json::Num(32000.0)), ("description", s("Approximate token budget (default 1200)."))])),
            ("paths", obj(vec![("type", s("array")), ("items", obj(vec![("type", s("string"))])), ("description", s("Relative file paths the task touches."))])),
            ("action_risk", obj(vec![("type", s("string")), ("enum", Json::Arr(vec![s("low"), s("medium"), s("high")])), ("description", s("Optional. high flags stale or single-source premises 're-verify before acting'; low/medium (or omitted) give the default pack."))])),
            ("layout", obj(vec![("type", s("string")), ("enum", Json::Arr(vec![s("ranked"), s("auto"), s("timeline"), s("current-first"), s("side-by-side"), s("steps")])), ("description", s("Optional pack layout. auto picks timeline, current-first, side-by-side or steps from the question; default is ranked (0.13 order). Same records, different order."))])),
            ("task_type", text_prop("Optional task type (passed as --task-type). Required to surface a safeguard-relaxing memory that is scoped to that task.")),
        ], vec!["task"], false),
        tool("brain_recall", "Bridge recall: approved memory plus captured evidence, rendered as bounded markdown in JSON. Honours share scope. Failure-derived or conflicting lessons are marked 'Check evidence before acting' — open the cited evidence before using them. When a value has changed, older copies are omitted and counted in superseded_omitted.", vec![
            ("query", text_prop("Recall question.")),
            ("budget_tokens", obj(vec![("type", s("integer")), ("minimum", Json::Num(1.0)), ("maximum", Json::Num(32000.0)), ("description", s("Approximate token budget (default 4000)."))])),
        ], vec!["query"], true),
        tool("brain_status", "Read-only maintenance status for the project (health, findings and advisory signals).", vec![], vec![], true),
        tool("brain_brief", "Size-capped project brief: durable approved facts, due intentions and recent changes. Honours share scope and safeguard-task scope.", vec![
            ("max_bytes", obj(vec![("type", s("integer")), ("minimum", Json::Num(256.0)), ("maximum", Json::Num(16000.0)), ("description", s("Byte cap (default 4000)."))])),
        ], vec![], true),
        tool("brain_share_audit", "Read-only leak probe: check that no owner-only or agent-only lesson reaches another principal. Prints paths only; a leak is reported as isError with those paths (CLI exit 1).", vec![
            ("as_principals", obj(vec![("type", s("array")), ("items", obj(vec![("type", s("string"))])), ("description", s("Principals to search as. Required; repeat to probe several."))])),
            ("agent", text_prop("Optional agent identity when probing this-agent lessons (passed as --agent).")),
        ], vec!["as_principals"], true),
        tool("brain_custody_verify", "Read-only: re-hash every stored source and list ingest transforms (paths and transform names only). A mismatch or missing file is reported as isError with the table (CLI exit 1).", vec![], vec![], true),
    ];
    if !read_only {
        tools.push(tool("brain_capture", "Capture a note as source custody plus an episode. Memthena then decides it automatically in the background: committed, tentative (forgotten unless confirmed) or forgotten, with no review queue; secrets are dropped by the scanner. MEMTHENA_WORK_AUTORUN=0 defers the decision to the next work run.", vec![
            ("title", text_prop("Short title for the note.")),
            ("text", text_prop("Note body (markdown).")),
        ], vec!["text"], false));
    }
    tools
}

// Former LLM_BRAIN_* settings fill unset MEMTHENA_* ones (MEMTHENA_* wins), the
// same rule as the CLI, for when this module is entered without the CLI.
pub fn run(args: &[String]) -> i32 {
    fill_compat_env();
    let mut cli = String::new();
    let mut root = String::new();
    let mut project = String::new();
    let mut read_only = false;
    let mut tools = env::var("MEMTHENA_MCP_TOOLS").unwrap_or_default();
    if tools.trim().is_empty() { tools = "full".into(); } else { tools = tools.trim().to_string(); }
    let mut cwd = env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| ".".into());
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cli" => { cli = args.get(i + 1).cloned().unwrap_or_default(); i += 2; }
            "--root" => { root = args.get(i + 1).cloned().unwrap_or_default(); i += 2; }
            "--project-id" => { project = args.get(i + 1).cloned().unwrap_or_default(); i += 2; }
            "--read-only" => { read_only = true; i += 1; }
            "--tools" => { tools = args.get(i + 1).cloned().unwrap_or_default(); i += 2; }
            "--cwd" => { cwd = args.get(i + 1).cloned().unwrap_or_default(); i += 2; }
            _ => { eprintln!("usage: memthena-core mcp --cli PATH --root PATH"); return 2; }
        }
    }
    if cli.is_empty() || root.is_empty() {
        eprintln!("usage: memthena-core mcp --cli PATH --root PATH");
        return 2;
    }
    let cli = fs::canonicalize(&cli).map(|p| p.to_string_lossy().into_owned()).unwrap_or(cli);
    let cwd = fs::canonicalize(&cwd).map(|p| p.to_string_lossy().into_owned()).unwrap_or(cwd);
    let mut server = match Server::new(cli, root, read_only, cwd, project, tools) {
        Ok(server) => server,
        Err(failure) => {
            eprintln!("memthena mcp: {failure}");
            return 2;
        }
    };
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() { continue; }
        let response = match parse_json(line) {
            Err(()) => Some(error(Json::Null, -32700, "parse error")),
            Ok(Json::Obj(_)) => {
                let message = parse_json(line).unwrap();
                server.handle(&message)
            }
            Ok(_) => Some(error(Json::Null, -32600, "invalid request")),
        };
        if let Some(response) = response {
            let _ = writeln!(stdout, "{}", dump(&response));
            let _ = stdout.flush();
        }
    }
    let _ = fs::remove_dir_all(&server.scratch);
    0
}
