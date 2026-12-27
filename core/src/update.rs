//! Signed self-update: manifest check, verified install, rollback, schedule.

use crate::ed25519::{self, parse_public_key};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PINNED_PUBLIC_KEYS: &[&str] = &[
    "RWTAJ7oB8gyIF8hm0NLT1YUp6l8KqxTiZwj1VTjkTPxSmJpFrdDiA5oe",
];
const DEFAULT_MANIFEST_URL: &str = "https://memthena.com/stable/update-manifest.json";
const USER_AGENT: &str = "memthena-update/1";
const FORMAT: &str = "memthena-update/v1";
const CHANNEL: &str = "stable";
const MANIFEST_MAX: u64 = 64 * 1024;
const SIGNATURE_MAX: u64 = 4 * 1024;
const ARTIFACT_MAX: i64 = 256 * 1024 * 1024;
const MAX_VALIDITY: i64 = 90 * 24 * 3600;
const CLOCK_SKEW: i64 = 10 * 60;
const ARTIFACT_KINDS: &[&str] = &["standalone", "plugin", "hermes"];
const EXIT_USAGE: i32 = 64;
const EXIT_DATA: i32 = 65;
const EXIT_NOINPUT: i32 = 66;
const EXIT_UNAVAILABLE: i32 = 69;
const EXIT_SOFTWARE: i32 = 70;
const EXIT_TEMPFAIL: i32 = 75;
const SCHEDULE_LABEL: &str = "com.memthena.update";
const SCHEDULE_UNIT: &str = "memthena-update";
const CRON_MARKER: &str = "# memthena-update";
const DEFAULT_JITTER_SECONDS: i64 = 1800;
const SCHEDULE_PATH: &str = "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin";

#[derive(Debug)]
struct UpdateError {
    code: i32,
    message: String,
}

impl UpdateError {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

type Result<T> = std::result::Result<T, UpdateError>;

#[derive(Clone, Debug)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

struct Args {
    cli_version: String,
    package_root: String,
    action: String,
    scheduled: bool,
}

struct Manifest {
    sequence: i64,
    version: String,
    expires_at: String,
    artifacts: Vec<Artifact>,
}

struct Artifact {
    kind: String,
    name: String,
    url: String,
    sha256: String,
    size: i64,
}

static LAST_SAID: OnceLock<std::sync::Mutex<BTreeMap<String, String>>> = OnceLock::new();

fn last_said() -> &'static std::sync::Mutex<BTreeMap<String, String>> {
    LAST_SAID.get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
}

pub fn run(args: &[String]) -> i32 {
    apply_compat_env();
    if args.first().map(String::as_str) == Some("make-manifest") {
        return match cmd_make_manifest(&args[1..]) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("memthena update: {err}");
                err.code
            }
        };
    }
    if args.first().map(String::as_str) == Some("verify-files") {
        return match cmd_verify_files(&args[1..]) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("memthena update: {err}");
                err.code
            }
        };
    }
    let parsed = match parse_cli(args) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let actions = [
        "check",
        "apply",
        "rollback",
        "status",
        "schedule",
        "unschedule",
        "schedule-auto",
        "off",
        "on",
    ];
    if !actions.contains(&parsed.action.as_str()) {
        eprintln!("memthena update: use check, apply, rollback, status, off, on, schedule or unschedule");
        return EXIT_USAGE;
    }
    let recorded = matches!(parsed.action.as_str(), "check" | "apply" | "rollback");
    let label = if parsed.scheduled {
        format!("{} (scheduled)", parsed.action)
    } else {
        parsed.action.clone()
    };
    match dispatch(&parsed) {
        Ok(code) => {
            if recorded {
                let result = last_said()
                    .lock()
                    .ok()
                    .and_then(|map| map.get("update").cloned())
                    .unwrap_or_else(|| "ok".into());
                record_result(&label.replace(' ', "-").replace(['(', ')'], ""), &result, "");
            }
            code
        }
        Err(err) => {
            eprintln!("memthena update: {err}");
            if recorded {
                record_result(
                    &label.replace(' ', "-").replace(['(', ')'], ""),
                    "error",
                    &err.message,
                );
            }
            err.code
        }
    }
}

fn apply_compat_env() {
    let vars: Vec<(String, String)> = env::vars().collect();
    for (name, value) in vars {
        if let Some(rest) = name.strip_prefix("LLM_BRAIN_") {
            if !rest.is_empty() && !value.is_empty() {
                let new = format!("MEMTHENA_{rest}");
                if env::var(&new).ok().filter(|v| !v.is_empty()).is_none() {
                    env::set_var(new, value);
                }
            }
        }
    }
}

fn parse_cli(args: &[String]) -> std::result::Result<Args, i32> {
    let mut cli_version = None;
    let mut package_root = None;
    let mut action = None;
    let mut scheduled = false;
    let mut extra = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cli-version" => {
                i += 1;
                cli_version = args.get(i).cloned();
            }
            "--package-root" => {
                i += 1;
                package_root = args.get(i).cloned();
            }
            "--scheduled" => scheduled = true,
            other if other.starts_with("--cli-version=") => {
                cli_version = Some(other["--cli-version=".len()..].to_string());
            }
            other if other.starts_with("--package-root=") => {
                package_root = Some(other["--package-root=".len()..].to_string());
            }
            other if other.starts_with('-') => extra.push(other.to_string()),
            other => {
                if action.is_none() {
                    action = Some(other.to_string());
                } else {
                    extra.push(other.to_string());
                }
            }
        }
        i += 1;
    }
    let action = action.unwrap_or_else(|| "check".into());
    if !extra.is_empty() || (scheduled && action != "apply") {
        let shown = if extra.is_empty() {
            "--scheduled".to_string()
        } else {
            extra.join(" ")
        };
        eprintln!("memthena update: unexpected arguments: {shown}");
        return Err(EXIT_USAGE);
    }
    let Some(cli_version) = cli_version else {
        eprintln!("memthena update: the following arguments are required: --cli-version");
        return Err(EXIT_USAGE);
    };
    let Some(package_root) = package_root else {
        eprintln!("memthena update: the following arguments are required: --package-root");
        return Err(EXIT_USAGE);
    };
    Ok(Args {
        cli_version,
        package_root,
        action,
        scheduled,
    })
}

fn dispatch(args: &Args) -> Result<i32> {
    match args.action.as_str() {
        "check" => cmd_check(args),
        "apply" => cmd_apply(args),
        "rollback" => cmd_rollback(args),
        "status" => cmd_status(args),
        "schedule" => cmd_schedule(args),
        "unschedule" => cmd_unschedule(args),
        "schedule-auto" => cmd_schedule_auto(args),
        "off" => cmd_switch(args, "off"),
        "on" => cmd_switch(args, "on"),
        _ => Ok(EXIT_USAGE),
    }
}

fn say(fields: &[(&str, String)]) {
    if let Ok(mut map) = last_said().lock() {
        map.clear();
        for (k, v) in fields {
            map.insert((*k).to_string(), v.clone());
        }
    }
    let line = fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ");
    println!("{line}");
}

fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_else(|_| "~".into()))
}

fn state_dir() -> PathBuf {
    PathBuf::from(env::var("XDG_STATE_HOME").unwrap_or_else(|_| home().join(".local/state").to_string_lossy().into_owned()))
        .join("llm-brain")
        .join("update")
}

fn cache_dir() -> PathBuf {
    PathBuf::from(env::var("XDG_CACHE_HOME").unwrap_or_else(|_| home().join(".cache").to_string_lossy().into_owned()))
        .join("llm-brain")
        .join("update")
}

fn config_file() -> PathBuf {
    PathBuf::from(env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| home().join(".config").to_string_lossy().into_owned()))
        .join("llm-brain")
        .join("update.conf")
}

fn install_root() -> PathBuf {
    env::var("MEMTHENA_STANDALONE_ROOT")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/lib/llm-brain"))
}

fn bin_dir() -> PathBuf {
    home().join(".local/bin")
}

fn mkdir_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    Ok(())
}

fn read_config() -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    if let Ok(text) = fs::read_to_string(config_file()) {
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if let Some((key, value)) = line.split_once('=') {
                values.insert(key.trim().to_string(), value.trim().to_string());
            }
        }
    }
    values
}

fn off_reason() -> String {
    let offline = env::var("MEMTHENA_OFFLINE").unwrap_or_default();
    if matches!(offline.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on") {
        return "offline".into();
    }
    if matches!(env::var("MEMTHENA_UPDATE").unwrap_or_default().as_str(), "0" | "off" | "false" | "no") {
        return "env".into();
    }
    let updates = read_config().get("updates").cloned().unwrap_or_else(|| "on".into());
    if matches!(updates.to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no") {
        return "config".into();
    }
    String::new()
}

fn write_config_switch(value: &str) -> Result<()> {
    let path = config_file();
    if let Some(parent) = path.parent() {
        mkdir_mode(parent, 0o700).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    }
    let body = format!(
        "# Memthena update switch. `off` stops every update network call.\n# Set by `memthena update off|on`; see README \"Updates\".\nupdates={value}\n"
    );
    atomic_write(&path, body.as_bytes())
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        mkdir_mode(parent, 0o700).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    }
    let tmp = path.with_file_name(format!(
        ".tmp.{}.{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    let write = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        file.write_all(data)?;
        file.flush()?;
        file.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write.map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))
}

fn load_state() -> Result<BTreeMap<String, Json>> {
    let path = state_dir().join("state.json");
    match fs::read_to_string(&path) {
        Ok(text) => match parse_json(&text) {
            Some(Json::Map(fields)) => Ok(fields.into_iter().collect()),
            Some(_) => Ok(BTreeMap::new()),
            None => Err(UpdateError::new(EXIT_DATA, "update state file is damaged; move it aside to reset")),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err(UpdateError::new(EXIT_DATA, "update state file is damaged; move it aside to reset")),
    }
}

fn save_state(state: &BTreeMap<String, Json>) -> Result<()> {
    let json = Json::Map(state.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    let mut text = dump_json(&json, 0);
    text.push('\n');
    atomic_write(&state_dir().join("state.json"), text.as_bytes())
}

fn log_line(action: &str, fields: &[(&str, String)]) {
    let _ = mkdir_mode(&state_dir(), 0o700);
    let path = state_dir().join("update.log");
    let mut sorted = fields.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let extra = sorted
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ");
    let line = format!("{} action={action} {extra}\n", format_time(now_secs()));
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).mode(0o600).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

struct UpdateLock {
    _file: File,
}

fn update_lock() -> Result<UpdateLock> {
    mkdir_mode(&state_dir(), 0o700).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .open(state_dir().join("lock"))
        .map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err(UpdateError::new(EXIT_TEMPFAIL, "another update is running for this user"));
    }
    Ok(UpdateLock { _file: file })
}

fn now_secs() -> i64 {
    if let Ok(override_now) = env::var("MEMTHENA_UPDATE_NOW") {
        if !override_now.is_empty() {
            if let Ok(ts) = parse_time(&override_now, "MEMTHENA_UPDATE_NOW") {
                return ts;
            }
        }
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_time(ts: i64) -> String {
    let days = ts.div_euclid(86400);
    let tod = ts.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let mut y = y as i64;
    let m = m as i64;
    let d = d as i64;
    y -= if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp as u64 + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn parse_time(text: &str, field: &str) -> Result<i64> {
    let re = time_re();
    if !re.is_match(text) {
        return Err(UpdateError::new(
            EXIT_DATA,
            format!("manifest {field} must be UTC like 2026-12-01T00:00:00Z"),
        ));
    }
    let y: i32 = text[0..4].parse().unwrap_or(0);
    let m: u32 = text[5..7].parse().unwrap_or(0);
    let d: u32 = text[8..10].parse().unwrap_or(0);
    let hh: i64 = text[11..13].parse().unwrap_or(0);
    let mm: i64 = text[14..16].parse().unwrap_or(0);
    let ss: i64 = text[17..19].parse().unwrap_or(0);
    Ok(days_from_civil(y, m, d) * 86400 + hh * 3600 + mm * 60 + ss)
}

fn version_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$").unwrap())
}
fn time_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$").unwrap())
}
fn name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$").unwrap())
}
fn sha_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-f]{64}$").unwrap())
}

fn version_key(text: &str) -> Result<(i64, i64, i64)> {
    let Some(caps) = version_re().captures(text) else {
        return Err(UpdateError::new(EXIT_DATA, "version must look like 1.2.3"));
    };
    Ok((
        caps[1].parse().unwrap_or(0),
        caps[2].parse().unwrap_or(0),
        caps[3].parse().unwrap_or(0),
    ))
}

fn is_loopback(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    if let Ok(addr) = host.parse::<std::net::IpAddr>() {
        return addr.is_loopback();
    }
    false
}

struct UrlParts {
    scheme: String,
    username: String,
    password: String,
    hostname: String,
    query: String,
    fragment: String,
}

fn split_url(url: &str) -> UrlParts {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let authority = rest.split('/').next().unwrap_or("");
    let (userinfo, hostport) = authority.rsplit_once('@').unwrap_or(("", authority));
    let (username, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
    let hostname = if hostport.starts_with('[') {
        hostport
            .trim_start_matches('[')
            .split(']')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    } else {
        hostport.split(':').next().unwrap_or("").to_ascii_lowercase()
    };
    UrlParts {
        scheme: scheme.to_ascii_lowercase(),
        username: username.to_string(),
        password: password.to_string(),
        hostname,
        query: query.to_string(),
        fragment: fragment.to_string(),
    }
}

fn check_url(url: &str, what: &str) -> Result<String> {
    let parts = split_url(url);
    if !parts.username.is_empty() || !parts.password.is_empty() {
        return Err(UpdateError::new(EXIT_DATA, format!("{what} URL must not contain credentials")));
    }
    if !parts.query.is_empty() || !parts.fragment.is_empty() {
        return Err(UpdateError::new(EXIT_DATA, format!("{what} URL must not carry a query or fragment")));
    }
    if parts.scheme == "https" && !parts.hostname.is_empty() {
        return Ok("https".into());
    }
    if parts.scheme == "http" && !parts.hostname.is_empty() && is_loopback(&parts.hostname) {
        return Ok("http".into());
    }
    Err(UpdateError::new(EXIT_DATA, format!("{what} URL must be https")))
}

fn which(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            if let Ok(meta) = fs::metadata(&candidate) {
                if meta.permissions().mode() & 0o111 != 0 {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn fetch(url: &str, dest: &Path, limit: u64, what: &str) -> Result<()> {
    let scheme = check_url(url, what)?;
    let Some(curl) = which("curl") else {
        return Err(UpdateError::new(EXIT_UNAVAILABLE, "curl is required for updates"));
    };
    let mut command = Command::new(curl);
    command.args([
        "-q",
        "--silent",
        "--show-error",
        "--fail",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        &format!("={scheme}"),
        "--proto-redir",
        "=https",
        "--max-filesize",
        &limit.to_string(),
        "--connect-timeout",
        "15",
        "--max-time",
        "600",
        "--user-agent",
        USER_AGENT,
        "--output",
    ]);
    command.arg(dest);
    command.args(["--", url]);
    command.stdin(Stdio::null());
    command.stdout(Stdio::null());
    command.stderr(Stdio::piped());
    for (key, _) in env::vars() {
        if key.starts_with("CURL_") || key.starts_with("SSLKEYLOG") {
            command.env_remove(key);
        }
    }
    let output = command
        .output()
        .map_err(|e| UpdateError::new(EXIT_UNAVAILABLE, e.to_string()))?;
    if !output.status.success() {
        let _ = fs::remove_file(dest);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .trim()
            .lines()
            .last()
            .map(str::to_string)
            .unwrap_or_else(|| format!("curl {}", output.status.code().unwrap_or(1)));
        return Err(UpdateError::new(
            EXIT_UNAVAILABLE,
            format!("{what} download failed ({detail})"),
        ));
    }
    let size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    if size > limit {
        let _ = fs::remove_file(dest);
        return Err(UpdateError::new(EXIT_DATA, format!("{what} is larger than allowed")));
    }
    Ok(())
}

fn json_get<'a>(map: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    map.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn json_str(value: &Json) -> Option<&str> {
    match value {
        Json::String(s) => Some(s),
        _ => None,
    }
}

fn json_int(value: &Json) -> Option<i64> {
    match value {
        Json::Number(n) if !n.contains('.') && !n.contains('e') && !n.contains('E') => n.parse().ok(),
        _ => None,
    }
}

fn validate_manifest(raw: &[u8], now: i64) -> Result<Manifest> {
    let text = std::str::from_utf8(raw).map_err(|_| UpdateError::new(EXIT_DATA, "manifest is not valid JSON"))?;
    let Some(Json::Map(fields)) = parse_json(text) else {
        if parse_json(text).is_some() {
            return Err(UpdateError::new(EXIT_DATA, "manifest must be a JSON object"));
        }
        return Err(UpdateError::new(EXIT_DATA, "manifest is not valid JSON"));
    };
    let top = ["format", "channel", "sequence", "version", "published_at", "expires_at", "artifacts", "notes"];
    let mut unknown: Vec<String> = fields
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| !top.contains(&k.as_str()))
        .collect();
    unknown.sort();
    unknown.dedup();
    let mut missing: Vec<&str> = top
        .iter()
        .copied()
        .filter(|k| *k != "notes" && json_get(&fields, k).is_none())
        .collect();
    missing.sort();
    if !unknown.is_empty() || !missing.is_empty() {
        return Err(UpdateError::new(
            EXIT_DATA,
            format!(
                "manifest fields wrong (unknown={} missing={})",
                if unknown.is_empty() { "-".into() } else { unknown.join(",") },
                if missing.is_empty() { "-".into() } else { missing.join(",") }
            ),
        ));
    }
    if json_get(&fields, "format").and_then(json_str) != Some(FORMAT) {
        return Err(UpdateError::new(EXIT_DATA, format!("manifest format is not {FORMAT}")));
    }
    if json_get(&fields, "channel").and_then(json_str) != Some(CHANNEL) {
        return Err(UpdateError::new(EXIT_DATA, format!("manifest channel is not {CHANNEL}")));
    }
    let Some(seq) = json_get(&fields, "sequence").and_then(json_int) else {
        return Err(UpdateError::new(EXIT_DATA, "manifest sequence must be a positive integer"));
    };
    if seq <= 0 {
        return Err(UpdateError::new(EXIT_DATA, "manifest sequence must be a positive integer"));
    }
    let version = json_get(&fields, "version")
        .and_then(json_str)
        .ok_or_else(|| UpdateError::new(EXIT_DATA, "version must look like 1.2.3"))?
        .to_string();
    version_key(&version)?;
    let published_s = json_get(&fields, "published_at").and_then(json_str).unwrap_or("");
    let expires_s = json_get(&fields, "expires_at").and_then(json_str).unwrap_or("");
    let published = parse_time(published_s, "published_at")?;
    let expires = parse_time(expires_s, "expires_at")?;
    if published - CLOCK_SKEW > now {
        return Err(UpdateError::new(EXIT_DATA, "manifest is published in the future (check the clock)"));
    }
    if expires <= now {
        return Err(UpdateError::new(EXIT_DATA, "manifest has expired"));
    }
    if expires <= published || expires - published > MAX_VALIDITY {
        return Err(UpdateError::new(EXIT_DATA, "manifest validity must be under 90 days"));
    }
    if let Some(notes) = json_get(&fields, "notes") {
        match notes {
            Json::String(s) if s.chars().count() <= 4000 => {}
            _ => {
                return Err(UpdateError::new(
                    EXIT_DATA,
                    "manifest notes must be text under 4000 characters",
                ))
            }
        }
    }
    let Some(Json::List(items)) = json_get(&fields, "artifacts") else {
        return Err(UpdateError::new(EXIT_DATA, "manifest artifacts must be a short non-empty list"));
    };
    if items.is_empty() || items.len() > 8 {
        return Err(UpdateError::new(EXIT_DATA, "manifest artifacts must be a short non-empty list"));
    }
    let artifact_fields = ["kind", "name", "sha256", "size", "url"];
    let mut kinds = Vec::new();
    let mut artifacts = Vec::new();
    for item in items {
        let Json::Map(map) = item else {
            return Err(UpdateError::new(
                EXIT_DATA,
                "manifest artifact fields must be exactly kind,name,sha256,size,url",
            ));
        };
        let mut keys: Vec<&str> = map.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort();
        keys.dedup();
        if keys != artifact_fields {
            return Err(UpdateError::new(
                EXIT_DATA,
                "manifest artifact fields must be exactly kind,name,sha256,size,url",
            ));
        }
        let kind = json_get(map, "kind").and_then(json_str).unwrap_or("").to_string();
        if !ARTIFACT_KINDS.contains(&kind.as_str()) || kinds.contains(&kind) {
            return Err(UpdateError::new(EXIT_DATA, "manifest artifact kind is unknown or repeated"));
        }
        kinds.push(kind.clone());
        let name = json_get(map, "name").and_then(json_str).unwrap_or("").to_string();
        if !name_re().is_match(&name) {
            return Err(UpdateError::new(EXIT_DATA, "manifest artifact name is unsafe"));
        }
        let sha256 = json_get(map, "sha256").and_then(json_str).unwrap_or("").to_string();
        if !sha_re().is_match(&sha256) {
            return Err(UpdateError::new(
                EXIT_DATA,
                "manifest artifact sha256 must be 64 lowercase hex characters",
            ));
        }
        let Some(size) = json_get(map, "size").and_then(json_int) else {
            return Err(UpdateError::new(EXIT_DATA, "manifest artifact size is out of range"));
        };
        if size <= 0 || size > ARTIFACT_MAX {
            return Err(UpdateError::new(EXIT_DATA, "manifest artifact size is out of range"));
        }
        let url = json_get(map, "url")
            .and_then(json_str)
            .ok_or_else(|| UpdateError::new(EXIT_DATA, "manifest artifact url must be text"))?
            .to_string();
        check_url(&url, "artifact")?;
        artifacts.push(Artifact {
            kind,
            name,
            url,
            sha256,
            size,
        });
    }
    Ok(Manifest {
        sequence: seq,
        version,
        expires_at: expires_s.to_string(),
        artifacts,
    })
}

fn trusted_keys() -> Result<Vec<([u8; 8], [u8; 32])>> {
    if let Ok(path) = env::var("MEMTHENA_UPDATE_PUBKEY") {
        if !path.is_empty() {
            let text = fs::read_to_string(&path).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
            return Ok(vec![parse_public_key(&text).map_err(|e| UpdateError::new(EXIT_DATA, e))?]);
        }
    }
    let mut keys = Vec::new();
    for line in PINNED_PUBLIC_KEYS {
        keys.push(parse_public_key(line).map_err(|e| UpdateError::new(EXIT_DATA, e))?);
    }
    Ok(keys)
}

fn require_keys() -> Result<Vec<([u8; 8], [u8; 32])>> {
    let keys = trusted_keys()?;
    if keys.is_empty() {
        return Err(UpdateError::new(
            EXIT_UNAVAILABLE,
            "this build has no pinned release key, so it cannot verify updates",
        ));
    }
    Ok(keys)
}

fn manifest_url() -> String {
    env::var("MEMTHENA_UPDATE_URL")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string())
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn sha256_bytes(raw: &[u8]) -> String {
    Sha256::digest(raw).iter().map(|b| format!("{b:02x}")).collect()
}

fn fetch_verified_manifest(work: &Path) -> Result<Manifest> {
    let keys = require_keys()?;
    let url = manifest_url();
    let manifest_path = work.join("update-manifest.json");
    let sig_path = work.join("update-manifest.json.minisig");
    fetch(&url, &manifest_path, MANIFEST_MAX, "manifest")?;
    fetch(&(url.clone() + ".minisig"), &sig_path, SIGNATURE_MAX, "manifest signature")?;
    let raw = fs::read(&manifest_path).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
    let signature = fs::read_to_string(&sig_path).unwrap_or_else(|_| {
        String::from_utf8_lossy(&fs::read(&sig_path).unwrap_or_default()).into_owned()
    });
    ed25519::minisign_verify(&raw, &signature, &keys).map_err(|e| UpdateError::new(EXIT_DATA, e))?;
    let manifest = validate_manifest(&raw, now_secs())?;
    let digest = sha256_bytes(&raw);
    let mut state = load_state()?;
    let last_seq = state_int(&state, "last_sequence").unwrap_or(0);
    if manifest.sequence < last_seq {
        return Err(UpdateError::new(
            EXIT_DATA,
            format!(
                "manifest sequence {} is older than one already seen ({last_seq}): replay refused",
                manifest.sequence
            ),
        ));
    }
    if manifest.sequence == last_seq {
        if let Some(prev) = state_str(&state, "last_manifest_sha256") {
            if prev != digest {
                return Err(UpdateError::new(EXIT_DATA, "manifest changed without a new sequence: refused"));
            }
        }
    }
    state.insert("last_sequence".into(), Json::Number(manifest.sequence.to_string()));
    state.insert("last_manifest_sha256".into(), Json::String(digest));
    state.insert("last_check".into(), Json::String(format_time(now_secs())));
    save_state(&state)?;
    Ok(manifest)
}

fn state_str(state: &BTreeMap<String, Json>, key: &str) -> Option<String> {
    match state.get(key) {
        Some(Json::String(s)) => Some(s.clone()),
        Some(Json::Number(n)) => Some(n.clone()),
        _ => None,
    }
}

fn state_int(state: &BTreeMap<String, Json>, key: &str) -> Option<i64> {
    match state.get(key) {
        Some(Json::Number(n)) => n.parse().ok(),
        Some(Json::String(s)) => s.parse().ok(),
        Some(Json::Bool(false)) | Some(Json::Null) | None => Some(0).filter(|_| state.get(key).is_some() && !matches!(state.get(key), Some(Json::Null) | Some(Json::Bool(false)))),
        _ => None,
    }
    .or_else(|| {
        if !state.contains_key(key) {
            None
        } else {
            match state.get(key) {
                Some(Json::Number(n)) => n.parse().ok(),
                Some(Json::String(s)) if !s.is_empty() => s.parse().ok(),
                _ => Some(0),
            }
        }
    })
}

fn state_list(state: &BTreeMap<String, Json>, key: &str) -> Vec<String> {
    match state.get(key) {
        Some(Json::List(items)) => items.iter().filter_map(json_str).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn realpath(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        let mut current = PathBuf::new();
        for part in path.components() {
            current.push(part);
            if let Ok(canon) = fs::canonicalize(&current) {
                current = canon;
            }
        }
        current
    })
}

fn managed_version(package_root: &str) -> String {
    let root = realpath(&install_root());
    let package = realpath(Path::new(package_root));
    if package.parent() != Some(root.as_path()) {
        return String::new();
    }
    let name = package.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if version_key(name).is_err() {
        return String::new();
    }
    name.to_string()
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn cli_in(version_dir: &Path) -> String {
    for rel in ["bin/memthena", "memthena", "bin/llm-brain", "llm-brain"] {
        let path = version_dir.join(rel);
        if is_executable(&path) {
            return path.to_string_lossy().into_owned();
        }
    }
    String::new()
}

fn launchers(version_dir: &Path) -> Vec<(PathBuf, String)> {
    let cli = cli_in(version_dir);
    if cli.is_empty() {
        return Vec::new();
    }
    vec![
        (bin_dir().join("memthena"), cli.clone()),
        (bin_dir().join("llm-brain"), cli),
    ]
}

fn point_launchers(version_dir: &Path) -> Result<()> {
    fs::create_dir_all(bin_dir()).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    for (link, target) in launchers(version_dir) {
        if link.exists() || link.symlink_metadata().is_ok() {
            if !link.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                return Err(UpdateError::new(
                    EXIT_TEMPFAIL,
                    format!(
                        "refusing to replace a launcher that is not a symlink: ~/.local/bin/{}",
                        link.file_name().and_then(|s| s.to_str()).unwrap_or("")
                    ),
                ));
            }
        }
        let tmp = PathBuf::from(format!("{}.update.{}", link.display(), std::process::id()));
        let _ = fs::remove_file(&tmp);
        std::os::unix::fs::symlink(&target, &tmp).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
        fs::rename(&tmp, &link).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    }
    Ok(())
}

fn octal(bytes: &[u8]) -> u64 {
    let text = std::str::from_utf8(bytes).unwrap_or("").trim_matches(|c| c == '\0' || c == ' ');
    u64::from_str_radix(text, 8).unwrap_or(0)
}

fn tar_name(header: &[u8; 512]) -> String {
    let name = cstr(&header[0..100]);
    let magic = &header[257..263];
    if magic.starts_with(b"ustar") {
        let prefix = cstr(&header[345..500]);
        if !prefix.is_empty() {
            return format!("{prefix}/{name}");
        }
    }
    name
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

const EXTRACT_MAX: u64 = 1024 * 1024 * 1024;

fn safe_extract(archive: &Path, dest: &Path) -> Result<PathBuf> {
    let mut child = Command::new("gzip")
        .args(["-dc"])
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
    let mut stdout = child.stdout.take().unwrap();
    let extracted = extract_members(&mut stdout, dest);
    match extracted {
        Err(err) => {
            // Never wait while the read end is open: gzip may still be blocked
            // writing unread output. Drop it, stop gzip, reap it, and keep the
            // extraction error rather than gzip's exit status.
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
            Err(err)
        }
        Ok(root) => {
            // The parser stops at the first zero block, so tar padding and any
            // trailing bytes can remain. Drain a bounded tail so gzip is not
            // killed by SIGPIPE, and fail closed if the tail is too large.
            let drained = drain_trailing(&mut stdout);
            if let Err(err) = drained {
                drop(stdout);
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
            drop(stdout);
            let status = child.wait().map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
            if !status.success() {
                return Err(UpdateError::new(EXIT_DATA, "artifact gzip stream failed"));
            }
            Ok(root)
        }
    }
}

const TRAILING_MAX: u64 = 64 * 1024;
const METADATA_MAX: u64 = 64 * 1024;

fn drain_trailing(reader: &mut impl Read) -> Result<()> {
    let mut buf = [0u8; 8192];
    let mut seen = 0u64;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                seen += n as u64;
                if seen > TRAILING_MAX {
                    return Err(UpdateError::new(EXIT_DATA, "artifact has too much trailing data"));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(UpdateError::new(EXIT_DATA, "artifact gzip stream failed")),
        }
    }
}

fn extract_members(stdout: &mut impl Read, dest: &Path) -> Result<PathBuf> {
    let mut total = 0u64;
    let mut tops: Vec<String> = Vec::new();
    let mut long_name: Option<String> = None;
    let extracted = (|| -> Result<PathBuf> {
        loop {
            let mut header = [0u8; 512];
            if read_exact_or_eof(stdout, &mut header)? {
                break;
            }
            add_extract_bytes(&mut total, 512)?;
            if header.iter().all(|&b| b == 0) {
                break;
            }
            let size = octal(&header[124..136]);
            let mode = octal(&header[100..108]);
            let typeflag = header[156];
            let pad = (512 - (size % 512)) % 512;
            add_extract_bytes(&mut total, size)?;
            add_extract_bytes(&mut total, pad)?;
            if typeflag == b'L' || typeflag == b'x' || typeflag == b'g' {
                if size > METADATA_MAX {
                    return Err(UpdateError::new(EXIT_DATA, "artifact metadata is too large"));
                }
                let data = read_member(stdout, size)?;
                skip_padding(stdout, pad)?;
                if typeflag == b'L' {
                    long_name = Some(cstr(&data));
                }
                continue;
            }
            let name = long_name.take().unwrap_or_else(|| tar_name(&header));
            let parts: Vec<&str> = name.split('/').collect();
            if name.starts_with('/') || parts.iter().any(|p| *p == "..") || name.contains('\\') || parts.first().copied().unwrap_or("").is_empty() {
                return Err(UpdateError::new(EXIT_DATA, "artifact contains an unsafe path"));
            }
            let is_file = typeflag == 0 || typeflag == b'0';
            let is_dir = typeflag == b'5' || name.ends_with('/');
            if !is_file && !is_dir {
                return Err(UpdateError::new(EXIT_DATA, "artifact contains a link or special file"));
            }
            if !tops.iter().any(|top| top == parts[0]) {
                tops.push(parts[0].to_string());
            }
            if tops.len() != 1 {
                return Err(UpdateError::new(EXIT_DATA, "artifact must contain one top-level folder"));
            }
            let target = dest.join(&name);
            if is_dir {
                mkdir_mode(&target, 0o755).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
                skip_member(stdout, size)?;
                skip_padding(stdout, pad)?;
                continue;
            }
            if let Some(parent) = target.parent() {
                mkdir_mode(parent, 0o755).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
            }
            let mut file = File::create(&target).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
            copy_member(stdout, &mut file, size)?;
            skip_padding(stdout, pad)?;
            let perm = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
            fs::set_permissions(&target, fs::Permissions::from_mode(perm)).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
        }
        if tops.len() != 1 {
            return Err(UpdateError::new(EXIT_DATA, "artifact must contain one top-level folder"));
        }
        Ok(dest.join(&tops[0]))
    })();
    extracted
}

fn add_extract_bytes(total: &mut u64, add: u64) -> Result<()> {
    *total = total.checked_add(add).ok_or_else(|| UpdateError::new(EXIT_DATA, "artifact is too large"))?;
    if *total > EXTRACT_MAX {
        return Err(UpdateError::new(EXIT_DATA, "artifact is too large"));
    }
    Ok(())
}

fn read_member(reader: &mut impl Read, size: u64) -> Result<Vec<u8>> {
    if size > EXTRACT_MAX {
        return Err(UpdateError::new(EXIT_DATA, "artifact is too large"));
    }
    let mut data = vec![0u8; size as usize];
    reader
        .read_exact(&mut data)
        .map_err(|_| UpdateError::new(EXIT_DATA, "artifact contains an unsafe path"))?;
    Ok(data)
}

fn copy_member(reader: &mut impl Read, file: &mut impl Write, mut size: u64) -> Result<()> {
    let mut buf = [0u8; 8192];
    while size > 0 {
        let want = buf.len().min(size as usize);
        reader
            .read_exact(&mut buf[..want])
            .map_err(|_| UpdateError::new(EXIT_DATA, "artifact contains an unsafe path"))?;
        file.write_all(&buf[..want]).map_err(|e| UpdateError::new(EXIT_DATA, e.to_string()))?;
        size -= want as u64;
    }
    Ok(())
}

fn skip_member(reader: &mut impl Read, size: u64) -> Result<()> {
    let mut sink = std::io::sink();
    copy_member(reader, &mut SinkFile(&mut sink), size)
}

struct SinkFile<'a>(&'a mut std::io::Sink);

impl Write for SinkFile<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

fn skip_padding(reader: &mut impl Read, pad: u64) -> Result<()> {
    if pad == 0 {
        return Ok(());
    }
    let mut skip = vec![0u8; pad as usize];
    reader
        .read_exact(&mut skip)
        .map_err(|_| UpdateError::new(EXIT_DATA, "artifact contains an unsafe path"))?;
    Ok(())
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(true),
            Ok(0) => return Err(UpdateError::new(EXIT_DATA, "artifact contains an unsafe path")),
            Ok(n) => filled += n,
            Err(_) => return Err(UpdateError::new(EXIT_DATA, "artifact contains an unsafe path")),
        }
    }
    Ok(false)
}

fn runtime_dir(version: &str) -> PathBuf {
    PathBuf::from(env::var("XDG_DATA_HOME").unwrap_or_else(|_| home().join(".local/share").to_string_lossy().into_owned()))
        .join("llm-brain")
        .join("runtimes")
        .join(version)
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from)?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&from)?;
            std::os::unix::fs::symlink(target, to)?;
        } else if meta.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
            fs::set_permissions(&to, meta.permissions())?;
        }
    }
    Ok(())
}

fn prepare_runtime(new_dir: &Path, old_dir: &Path, version: &str, old_version: &str) -> Result<String> {
    let old_rt = runtime_dir(old_version);
    let new_rt = runtime_dir(version);
    if new_rt.exists() || !old_rt.is_dir() {
        return Ok("kept".into());
    }
    let old_lock = old_dir.join("requirements-okf.lock");
    let new_lock = new_dir.join("requirements-okf.lock");
    let stage = PathBuf::from(format!("{}.update.{}", new_rt.display(), std::process::id()));
    let how;
    if old_lock.is_file() && new_lock.is_file() && sha256_file(&old_lock)? == sha256_file(&new_lock)? {
        copy_tree(&old_rt, &stage).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
        how = "copied";
    } else {
        let Some(python) = which("python3") else {
            return Ok("skipped".into());
        };
        if !new_lock.is_file() {
            return Ok("skipped".into());
        }
        let status = Command::new(&python)
            .args(["-m", "venv"])
            .arg(&stage)
            .stdout(Stdio::null())
            .status()
            .map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
        if !status.success() {
            return Err(UpdateError::new(EXIT_SOFTWARE, "venv failed"));
        }
        let status = Command::new(stage.join("bin/pip"))
            .args(["install", "--quiet", "--require-hashes", "--no-binary", "PyYAML", "-r"])
            .arg(&new_lock)
            .status()
            .map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
        if !status.success() {
            return Err(UpdateError::new(EXIT_SOFTWARE, "pip install failed"));
        }
        how = "built";
    }
    if let Some(parent) = new_rt.parent() {
        fs::create_dir_all(parent).ok();
    }
    fs::rename(&stage, &new_rt).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    Ok(how.into())
}

fn run_cli(argv: &[String], env_extra: &[(&str, &str)], cwd: &Path, timeout: u64) -> std::result::Result<(i32, String), ()> {
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]);
    command.current_dir(cwd);
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command.env_remove("MEMTHENA_ROOT");
    for (k, v) in env_extra {
        command.env(k, v);
    }
    let mut child = command.spawn().map_err(|_| ())?;
    let mut stdout_pipe = child.stdout.take().ok_or(())?;
    let mut stderr_pipe = child.stderr.take().ok_or(())?;
    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_handle.join().unwrap_or_default();
                let _ = stderr_handle.join();
                return Ok((status.code().unwrap_or(1), String::from_utf8_lossy(&stdout).into_owned()));
            }
            Ok(None) => {
                if start.elapsed() > Duration::from_secs(timeout) {
                    let _ = child.kill();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(());
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return Err(()),
        }
    }
}

fn post_install_check(cli: &str, version: &str) -> String {
    let tmp = match make_temp("memthena-update-check.", None) {
        Ok(tmp) => tmp,
        Err(err) => return err.message,
    };
    let vault = tmp.path.join("vault");
    let workspace = tmp.path.join("workspace");
    let _ = fs::create_dir_all(&workspace);
    let steps: Vec<(Vec<String>, fn(&str, &str) -> bool)> = vec![
        (vec![cli.to_string(), "--version".into()], |out, version| out.trim() == version),
        (
            vec![
                cli.to_string(),
                "--root".into(),
                vault.to_string_lossy().into_owned(),
                "project".into(),
                "ensure".into(),
                workspace.to_string_lossy().into_owned(),
                "--id".into(),
                "proj_update_selfcheck".into(),
            ],
            |out, _| out.contains("project=ok"),
        ),
        (
            vec![
                cli.to_string(),
                "--root".into(),
                vault.to_string_lossy().into_owned(),
                "search".into(),
                "proj_update_selfcheck".into(),
                "selfcheck".into(),
            ],
            |_, _| true,
        ),
        (
            vec![cli.to_string(), "doctor".into(), vault.to_string_lossy().into_owned()],
            |out, _| out.contains("doctor=ok"),
        ),
    ];
    let mut problem = String::new();
    for (argv, ok) in steps {
        match run_cli(&argv, &[("MEMTHENA_SERVICE", "0"), ("MEMTHENA_UPDATE", "0")], &tmp.path, 120) {
            Err(()) => {
                problem = format!("{} did not run", argv.last().cloned().unwrap_or_default());
                break;
            }
            Ok((code, out)) => {
                if code != 0 || !ok(&out, version) {
                    let label = if argv.get(1).map(String::as_str) != Some("--root") {
                        argv[1..argv.len().min(3)].join(" ")
                    } else {
                        argv[3..argv.len().min(5)].join(" ")
                    };
                    problem = format!("step `{label}` failed");
                    break;
                }
            }
        }
    }
    problem
}

fn newer(latest: &str, current: &str) -> bool {
    match (version_key(latest), version_key(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => true,
    }
}

fn cmd_check(args: &Args) -> Result<i32> {
    let reason = off_reason();
    if !reason.is_empty() {
        say(&[
            ("update", "off".into()),
            ("reason", reason),
            ("network", "none".into()),
        ]);
        return Ok(0);
    }
    require_keys()?;
    let _lock = update_lock()?;
    let work = make_temp("memthena-update.", None)?;
    let manifest = fetch_verified_manifest(&work.path)?;
    let current = args.cli_version.clone();
    let latest = manifest.version.clone();
    let install = if managed_version(&args.package_root).is_empty() {
        "unmanaged"
    } else {
        "managed"
    };
    let skipped = state_list(&load_state()?, "skip_versions").iter().any(|v| v == &latest);
    let is_newer = newer(&latest, &current);
    let status = if is_newer && !skipped {
        "available"
    } else if is_newer {
        "skipped"
    } else {
        "none"
    };
    say(&[
        ("update", status.into()),
        ("current", current),
        ("latest", latest),
        ("sequence", manifest.sequence.to_string()),
        ("expires", manifest.expires_at),
        ("install", install.into()),
    ]);
    Ok(0)
}

struct TempDir {
    path: PathBuf,
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_temp(prefix: &str, dir: Option<&Path>) -> Result<TempDir> {
    let base = dir.map(Path::to_path_buf).unwrap_or_else(env::temp_dir);
    exclusive_dir(&base, prefix).map(|path| TempDir { path })
}

fn exclusive_dir(base: &Path, prefix: &str) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    for _ in 0..32 {
        let path = base.join(format!("{prefix}{}", unique_suffix()));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
                let meta = fs::symlink_metadata(&path).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
                if !meta.file_type().is_dir() || meta.permissions().mode() & 0o077 != 0 {
                    let _ = fs::remove_dir(&path);
                    return Err(UpdateError::new(EXIT_SOFTWARE, "temp directory is not private"));
                }
                return Ok(path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(UpdateError::new(EXIT_SOFTWARE, err.to_string())),
        }
    }
    Err(UpdateError::new(EXIT_SOFTWARE, "could not create a private temp directory"))
}

fn unique_suffix() -> String {
    format!(
        "{}.{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    )
}

fn jitter_seconds() -> i64 {
    match env::var("MEMTHENA_UPDATE_JITTER_SECONDS") {
        Ok(v) if v.is_empty() => 0,
        Ok(v) => v.parse().unwrap_or(0),
        Err(_) => DEFAULT_JITTER_SECONDS,
    }
}

fn sleep_jitter(seconds: i64) {
    if seconds <= 0 {
        return;
    }
    let mut buf = [0u8; 8];
    let _ = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf));
    let frac = (u64::from_le_bytes(buf) as f64) / (u64::MAX as f64);
    thread::sleep(Duration::from_secs_f64(frac * seconds as f64));
}

fn cmd_apply(args: &Args) -> Result<i32> {
    let reason = off_reason();
    if !reason.is_empty() {
        say(&[
            ("update", "off".into()),
            ("reason", reason),
            ("network", "none".into()),
        ]);
        return Ok(0);
    }
    if args.scheduled {
        let jitter = jitter_seconds();
        if jitter > 0 {
            sleep_jitter(jitter);
        }
        let reason = off_reason();
        if !reason.is_empty() {
            say(&[
                ("update", "off".into()),
                ("reason", reason),
                ("network", "none".into()),
            ]);
            return Ok(0);
        }
    }
    let current_version = managed_version(&args.package_root);
    if current_version.is_empty() {
        return Err(UpdateError::new(
            EXIT_DATA,
            "update apply only manages the per-user standalone install (~/.local/lib/llm-brain/<version>); this copy is a checkout or a host plugin: update it through its host, or see `upgrade`",
        ));
    }
    require_keys()?;
    let _lock = update_lock()?;
    mkdir_mode(&cache_dir(), 0o700).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
    let work = make_temp("memthena-update.", Some(&cache_dir()))?;
    let result = apply_locked(args, &current_version, &work.path);
    drop(_lock);
    if matches!(result, Ok(0)) {
        let said_installed = last_said()
            .lock()
            .ok()
            .and_then(|map| map.get("update").cloned())
            .as_deref()
            == Some("installed");
        if said_installed {
            ensure_schedule_quietly();
        }
    }
    result
}

fn apply_locked(_args: &Args, current_version: &str, work: &Path) -> Result<i32> {
    let manifest = fetch_verified_manifest(work)?;
    let latest = manifest.version.clone();
    let state = load_state()?;
    if !newer(&latest, current_version) {
        say(&[
            ("update", "none".into()),
            ("current", current_version.to_string()),
            ("latest", latest),
        ]);
        return Ok(0);
    }
    if state_list(&state, "skip_versions").iter().any(|v| v == &latest) {
        say(&[
            ("update", "skipped".into()),
            ("current", current_version.to_string()),
            ("latest", latest),
            ("reason", "rolled-back-before".into()),
        ]);
        return Ok(0);
    }
    let Some(artifact) = manifest.artifacts.iter().find(|a| a.kind == "standalone") else {
        return Err(UpdateError::new(EXIT_NOINPUT, "manifest has no standalone artifact"));
    };
    let archive = work.join(format!("{}.part", artifact.name));
    fetch(&artifact.url, &archive, artifact.size as u64, "artifact")?;
    let size = fs::metadata(&archive).map(|m| m.len() as i64).unwrap_or(-1);
    if size != artifact.size || sha256_file(&archive)? != artifact.sha256 {
        let _ = fs::remove_file(&archive);
        log_line(
            "apply",
            &[
                ("result", "refused".into()),
                ("reason", "hash-mismatch".into()),
                ("version", latest.clone()),
            ],
        );
        return Err(UpdateError::new(
            EXIT_DATA,
            "artifact sha256/size does not match the signed manifest: nothing installed",
        ));
    }
    let root = install_root();
    let old_dir = root.join(current_version);
    let new_dir = root.join(&latest);
    if new_dir.exists() {
        return Err(UpdateError::new(
            EXIT_TEMPFAIL,
            format!("install folder for {latest} already exists; remove it or run `update rollback`"),
        ));
    }
    let staging = exclusive_dir(&root, ".staging-")?;
    let extract_result = (|| -> Result<()> {
        let tree = safe_extract(&archive, &staging)?;
        let version_text = fs::read_to_string(tree.join("VERSION")).unwrap_or_default();
        if version_text.trim() != latest {
            return Err(UpdateError::new(EXIT_DATA, "artifact VERSION does not match the manifest"));
        }
        if cli_in(&tree).is_empty() {
            return Err(UpdateError::new(EXIT_DATA, "artifact has no bin/memthena"));
        }
        fs::rename(&tree, &new_dir).map_err(|e| UpdateError::new(EXIT_SOFTWARE, e.to_string()))?;
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging);
    extract_result?;
    let runtime = prepare_runtime(&new_dir, &old_dir, &latest, current_version)?;
    point_launchers(&new_dir)?;
    let problem = post_install_check(&cli_in(&new_dir), &latest);
    if !problem.is_empty() {
        point_launchers(&old_dir)?;
        let _ = fs::remove_dir_all(&new_dir);
        if runtime == "copied" || runtime == "built" {
            let _ = fs::remove_dir_all(runtime_dir(&latest));
        }
        let mut state = load_state()?;
        let mut skip = state_list(&state, "skip_versions");
        if !skip.contains(&latest) {
            skip.push(latest.clone());
        }
        skip.sort();
        state.insert(
            "skip_versions".into(),
            Json::List(skip.into_iter().map(Json::String).collect()),
        );
        save_state(&state)?;
        log_line(
            "apply",
            &[
                ("kept", current_version.to_string()),
                ("reason", problem.replace(' ', "-")),
                ("result", "rolled-back".into()),
                ("version", latest.clone()),
            ],
        );
        say(&[
            ("update", "rolled-back".into()),
            ("current", current_version.to_string()),
            ("failed", latest),
            ("reason", "post-install-check".into()),
        ]);
        eprintln!("post-install check: {problem}; {current_version} is still installed");
        return Ok(EXIT_SOFTWARE);
    }
    let mut state = load_state()?;
    state.insert("current".into(), Json::String(latest.clone()));
    state.insert("previous".into(), Json::String(current_version.to_string()));
    let mut installed = state_list(&state, "installed");
    if !installed.contains(&latest) {
        installed.push(latest.clone());
    }
    installed.sort_by(|a, b| version_key(a).unwrap_or((0, 0, 0)).cmp(&version_key(b).unwrap_or((0, 0, 0))));
    state.insert(
        "installed".into(),
        Json::List(installed.into_iter().map(Json::String).collect()),
    );
    prune(&mut state);
    save_state(&state)?;
    log_line(
        "apply",
        &[
            ("previous", current_version.to_string()),
            ("result", "installed".into()),
            ("runtime", runtime),
            ("sequence", manifest.sequence.to_string()),
            ("version", latest.clone()),
        ],
    );
    say(&[
        ("update", "installed".into()),
        ("previous", current_version.to_string()),
        ("current", latest),
        ("sequence", manifest.sequence.to_string()),
        ("rollback", "memthena update rollback".into()),
    ]);
    Ok(0)
}

fn ensure_schedule_quietly() {
    let saved = last_said().lock().ok().map(|m| m.clone()).unwrap_or_default();
    if let Err(err) = install_schedule(false) {
        eprintln!("memthena update: daily job not refreshed: {err}");
    }
    if let Ok(mut map) = last_said().lock() {
        *map = saved;
    }
}

fn prune(state: &mut BTreeMap<String, Json>) {
    let keep_current = state_str(state, "current");
    let keep_previous = state_str(state, "previous");
    let mut remaining = Vec::new();
    for version in state_list(state, "installed") {
        if keep_current.as_deref() == Some(version.as_str()) || keep_previous.as_deref() == Some(version.as_str()) {
            remaining.push(version);
        } else if version_key(&version).is_ok() && !version.contains('/') && !version.contains('\\') && version != "." && version != ".." {
            let target = install_root().join(&version);
            if target.parent() == Some(install_root().as_path()) {
                let _ = fs::remove_dir_all(target);
            }
        }
    }
    state.insert(
        "installed".into(),
        Json::List(remaining.into_iter().map(Json::String).collect()),
    );
}

fn cmd_rollback(args: &Args) -> Result<i32> {
    let current_version = managed_version(&args.package_root);
    if current_version.is_empty() {
        return Err(UpdateError::new(
            EXIT_DATA,
            "update rollback only manages the per-user standalone install",
        ));
    }
    let _lock = update_lock()?;
    let mut state = load_state()?;
    let previous = state_str(&state, "previous").unwrap_or_default();
    let prev_dir = if previous.is_empty() {
        PathBuf::new()
    } else {
        install_root().join(&previous)
    };
    if previous.is_empty() || cli_in(&prev_dir).is_empty() {
        return Err(UpdateError::new(
            EXIT_NOINPUT,
            "no previous version is kept, so there is nothing to roll back to",
        ));
    }
    point_launchers(&prev_dir)?;
    let check = Command::new(cli_in(&prev_dir))
        .arg("--version")
        .env("MEMTHENA_SERVICE", "0")
        .output();
    let ok = match check {
        Ok(out) => out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == previous,
        Err(_) => false,
    };
    if !ok {
        point_launchers(&install_root().join(&current_version))?;
        return Err(UpdateError::new(
            EXIT_SOFTWARE,
            format!("previous version failed its check; {current_version} stays installed"),
        ));
    }
    state.insert("current".into(), Json::String(previous.clone()));
    state.insert("previous".into(), Json::String(current_version.clone()));
    let mut skip = state_list(&state, "skip_versions");
    if !skip.contains(&current_version) {
        skip.push(current_version.clone());
    }
    skip.retain(|v| v != &previous);
    skip.sort();
    state.insert(
        "skip_versions".into(),
        Json::List(skip.into_iter().map(Json::String).collect()),
    );
    save_state(&state)?;
    log_line(
        "rollback",
        &[("left", current_version.clone()), ("version", previous.clone())],
    );
    say(&[
        ("update", "rolled-back".into()),
        ("current", previous),
        ("previous", current_version.clone()),
        ("auto_apply_skips", current_version),
    ]);
    Ok(0)
}

fn cmd_switch(args: &Args, value: &str) -> Result<i32> {
    write_config_switch(value)?;
    say(&[
        ("update", value.into()),
        ("config", tilde(&config_file())),
        (
            "scheduled_run",
            if value == "off" {
                "makes-no-request".into()
            } else {
                "enabled".into()
            },
        ),
    ]);
    if value == "on" && !managed_version(&args.package_root).is_empty() {
        let mut state = load_state()?;
        if state.remove("schedule_opt_out").is_some() {
            save_state(&state)?;
        }
        ensure_schedule_quietly();
    }
    Ok(0)
}

fn uid() -> String {
    unsafe { libc::getuid() }.to_string()
}

fn scheduler_kind() -> Result<String> {
    if let Ok(forced) = env::var("MEMTHENA_UPDATE_SCHEDULER") {
        if !forced.is_empty() {
            if !matches!(forced.as_str(), "launchd" | "systemd" | "cron" | "none") {
                return Err(UpdateError::new(
                    EXIT_USAGE,
                    "MEMTHENA_UPDATE_SCHEDULER must be launchd, systemd, cron or none",
                ));
            }
            return Ok(forced);
        }
    }
    if cfg!(target_os = "macos") {
        return Ok(if which("launchctl").is_some() {
            "launchd".into()
        } else {
            "none".into()
        });
    }
    if which("systemctl").is_some() {
        let probe = Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if probe.map(|s| s.success()).unwrap_or(false) {
            return Ok("systemd".into());
        }
    }
    Ok(if which("crontab").is_some() {
        "cron".into()
    } else {
        "none".into()
    })
}

fn schedule_files(kind: &str) -> Vec<PathBuf> {
    match kind {
        "launchd" => vec![home().join("Library/LaunchAgents").join(format!("{SCHEDULE_LABEL}.plist"))],
        "systemd" => {
            let base = PathBuf::from(
                env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| home().join(".config").to_string_lossy().into_owned()),
            )
            .join("systemd")
            .join("user");
            vec![
                base.join(format!("{SCHEDULE_UNIT}.service")),
                base.join(format!("{SCHEDULE_UNIT}.timer")),
            ]
        }
        _ => Vec::new(),
    }
}

fn job_argv() -> Vec<String> {
    vec![
        bin_dir().join("memthena").to_string_lossy().into_owned(),
        "update".into(),
        "apply".into(),
        "--scheduled".into(),
    ]
}

fn job_log() -> PathBuf {
    state_dir().join("scheduled.log")
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_schedule(kind: &str, hour: i64, minute: i64) -> Result<BTreeMap<PathBuf, String>> {
    let argv = job_argv();
    let mut out = BTreeMap::new();
    match kind {
        "launchd" => {
            let mut plist = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
            );
            plist.push_str("\t<key>Label</key>\n\t<string>com.memthena.update</string>\n");
            plist.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
            for part in &argv {
                plist.push_str(&format!("\t\t<string>{}</string>\n", xml_escape(part)));
            }
            plist.push_str("\t</array>\n");
            plist.push_str("\t<key>StartCalendarInterval</key>\n\t<dict>\n");
            plist.push_str(&format!("\t\t<key>Hour</key>\n\t\t<integer>{hour}</integer>\n"));
            plist.push_str(&format!("\t\t<key>Minute</key>\n\t\t<integer>{minute}</integer>\n"));
            plist.push_str("\t</dict>\n");
            plist.push_str(&format!(
                "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key>\n\t\t<string>{SCHEDULE_PATH}</string>\n\t</dict>\n"
            ));
            let log = job_log();
            plist.push_str(&format!(
                "\t<key>StandardOutPath</key>\n\t<string>{}</string>\n",
                xml_escape(&log.to_string_lossy())
            ));
            plist.push_str(&format!(
                "\t<key>StandardErrorPath</key>\n\t<string>{}</string>\n",
                xml_escape(&log.to_string_lossy())
            ));
            plist.push_str("\t<key>ProcessType</key>\n\t<string>Background</string>\n");
            plist.push_str("\t<key>LowPriorityIO</key>\n\t<true/>\n");
            plist.push_str("\t<key>RunAtLoad</key>\n\t<false/>\n");
            plist.push_str("</dict>\n</plist>\n");
            out.insert(schedule_files(kind)[0].clone(), plist);
        }
        "systemd" => {
            let files = schedule_files(kind);
            let exec_start = argv
                .iter()
                .map(|part| {
                    if part.contains(' ') {
                        format!("\"{part}\"")
                    } else {
                        part.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            out.insert(
                files[0].clone(),
                format!(
                    "[Unit]\nDescription=Memthena daily signed update (memthena update apply)\n\n[Service]\nType=oneshot\nEnvironment=MEMTHENA_UPDATE_JITTER_SECONDS=0\nExecStart={exec_start}\nNice=10\n"
                ),
            );
            out.insert(
                files[1].clone(),
                format!(
                    "[Unit]\nDescription=Run Memthena's daily update check\n\n[Timer]\nOnCalendar=*-*-* {hour:02}:{minute:02}:00\nRandomizedDelaySec={DEFAULT_JITTER_SECONDS}\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
                ),
            );
        }
        "cron" => {
            let line = format!(
                "{minute} {hour} * * * {} >>{} 2>&1 {CRON_MARKER}",
                argv.iter().map(|p| shlex_quote(p)).collect::<Vec<_>>().join(" "),
                shlex_quote(&job_log().to_string_lossy())
            );
            out.insert(PathBuf::from("crontab"), line);
        }
        _ => {}
    }
    Ok(out)
}

fn shlex_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c))
    {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

fn run_quiet(argv: &[&str], stdin: Option<&[u8]>) -> (i32, Vec<u8>) {
    let mut command = Command::new(argv[0]);
    command.args(&argv[1..]);
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    match command.spawn() {
        Ok(mut child) => {
            if let Some(data) = stdin {
                if let Some(mut pipe) = child.stdin.take() {
                    let _ = pipe.write_all(data);
                }
            }
            match child.wait_with_output() {
                Ok(out) => (out.status.code().unwrap_or(1), out.stdout),
                Err(_) => (1, Vec::new()),
            }
        }
        Err(_) => (1, Vec::new()),
    }
}

fn crontab_lines() -> Vec<String> {
    let (code, stdout) = run_quiet(&["crontab", "-l"], None);
    let text = if code == 0 {
        String::from_utf8_lossy(&stdout).into_owned()
    } else {
        String::new()
    };
    text.lines().filter(|line| !line.trim().is_empty()).map(str::to_string).collect()
}

fn activate(kind: &str, changed: bool) -> Result<()> {
    if kind == "launchd" && changed {
        let path = schedule_files(kind)[0].clone();
        run_quiet(&["launchctl", "bootout", &format!("gui/{}/{}", uid(), SCHEDULE_LABEL)], None);
        let (code, _) = run_quiet(&["launchctl", "bootstrap", &format!("gui/{}", uid()), &path.to_string_lossy()], None);
        if code != 0 {
            return Err(UpdateError::new(EXIT_UNAVAILABLE, "launchctl could not load the update job"));
        }
    } else if kind == "systemd" && changed {
        run_quiet(&["systemctl", "--user", "daemon-reload"], None);
        let (code, _) = run_quiet(&["systemctl", "--user", "enable", "--now", &format!("{SCHEDULE_UNIT}.timer")], None);
        if code != 0 {
            return Err(UpdateError::new(
                EXIT_UNAVAILABLE,
                "systemctl --user could not enable the update timer",
            ));
        }
    }
    Ok(())
}

fn random_u8() -> u8 {
    let mut buf = [0u8; 1];
    let _ = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf));
    buf[0]
}

fn install_schedule(explicit: bool) -> Result<Vec<(String, String)>> {
    let mut state = load_state()?;
    if state.get("schedule_opt_out").is_some() && !explicit {
        return Ok(vec![
            ("schedule".into(), "skipped".into()),
            ("reason".into(), "removed-by-user".into()),
        ]);
    }
    if trusted_keys()?.is_empty() {
        return Ok(vec![
            ("schedule".into(), "skipped".into()),
            ("reason".into(), "no-release-key".into()),
        ]);
    }
    let kind = scheduler_kind()?;
    if kind == "none" {
        return Ok(vec![
            ("schedule".into(), "skipped".into()),
            ("reason".into(), "no-user-scheduler".into()),
        ]);
    }
    if let Some(prev) = state_str(&state, "schedule_kind") {
        if prev != kind {
            remove_schedule(&prev);
        }
    }
    if !state.contains_key("schedule_time") {
        let hour = (random_u8() as i64) % 24;
        let minute = (random_u8() as i64) % 60;
        state.insert("schedule_time".into(), Json::String(format!("{hour:02}:{minute:02}")));
    }
    let time = state_str(&state, "schedule_time").unwrap_or_else(|| "00:00".into());
    let mut parts = time.split(':');
    let hour: i64 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let minute: i64 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let rendered = render_schedule(&kind, hour, minute)?;
    let mut changed = false;
    if kind == "cron" {
        let lines = crontab_lines();
        let kept: Vec<String> = lines.iter().filter(|line| !line.contains(CRON_MARKER)).cloned().collect();
        let rendered_line = rendered.get(&PathBuf::from("crontab")).cloned().unwrap_or_default();
        let mut next = kept.clone();
        next.push(rendered_line);
        if next != lines {
            let text = next.join("\n") + "\n";
            if run_quiet(&["crontab", "-"], Some(text.as_bytes())).0 != 0 {
                return Err(UpdateError::new(EXIT_UNAVAILABLE, "crontab could not be updated"));
            }
            changed = true;
        }
    } else {
        for (path, text) in &rendered {
            let same = fs::read_to_string(path).ok().as_deref() == Some(text.as_str());
            if !same {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).ok();
                }
                atomic_write(path, text.as_bytes())?;
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o644));
                changed = true;
            }
        }
        activate(&kind, changed)?;
    }
    mkdir_mode(&state_dir(), 0o700).ok();
    let mut state = load_state()?;
    state.insert("schedule_kind".into(), Json::String(kind.clone()));
    state.insert("schedule_time".into(), Json::String(format!("{hour:02}:{minute:02}")));
    state.remove("schedule_opt_out");
    save_state(&state)?;
    if changed {
        log_line(
            "schedule",
            &[("kind", kind.clone()), ("time", format!("{hour:02}:{minute:02}"))],
        );
    }
    Ok(vec![
        ("schedule".into(), "installed".into()),
        ("kind".into(), kind),
        ("time".into(), format!("{hour:02}:{minute:02}")),
        ("changed".into(), if changed { "yes".into() } else { "no".into() }),
    ])
}

fn remove_schedule(kind: &str) {
    if kind == "launchd" {
        run_quiet(&["launchctl", "bootout", &format!("gui/{}/{}", uid(), SCHEDULE_LABEL)], None);
    } else if kind == "systemd" {
        run_quiet(
            &["systemctl", "--user", "disable", "--now", &format!("{SCHEDULE_UNIT}.timer")],
            None,
        );
    } else if kind == "cron" && which("crontab").is_some() {
        let lines = crontab_lines();
        let kept: Vec<String> = lines.iter().filter(|line| !line.contains(CRON_MARKER)).cloned().collect();
        if kept != lines {
            let text = if kept.is_empty() {
                String::new()
            } else {
                kept.join("\n") + "\n"
            };
            run_quiet(&["crontab", "-"], Some(text.as_bytes()));
        }
    }
    for path in schedule_files(kind) {
        let _ = fs::remove_file(path);
    }
    if kind == "systemd" {
        run_quiet(&["systemctl", "--user", "daemon-reload"], None);
    }
}

fn say_pairs(fields: &[(String, String)]) {
    let refs: Vec<(&str, String)> = fields.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    say(&refs);
}

fn cmd_schedule(args: &Args) -> Result<i32> {
    if managed_version(&args.package_root).is_empty() {
        return Err(UpdateError::new(
            EXIT_DATA,
            "the daily update job is only for the per-user standalone install (~/.local/lib/llm-brain/<version>)",
        ));
    }
    say_pairs(&install_schedule(true)?);
    Ok(0)
}

fn cmd_schedule_auto(args: &Args) -> Result<i32> {
    if !managed_version(&args.package_root).is_empty() {
        say_pairs(&install_schedule(false)?);
    } else {
        say(&[
            ("schedule", "skipped".into()),
            ("reason", "not-a-per-user-install".into()),
        ]);
    }
    Ok(0)
}

fn cmd_unschedule(_args: &Args) -> Result<i32> {
    let state = load_state()?;
    let kind = state_str(&state, "schedule_kind").unwrap_or_else(|| scheduler_kind().unwrap_or_else(|_| "none".into()));
    remove_schedule(&kind);
    let mut state = load_state()?;
    state.remove("schedule_kind");
    state.insert("schedule_opt_out".into(), Json::Bool(true));
    save_state(&state)?;
    log_line("unschedule", &[("kind", kind.clone())]);
    say(&[("schedule", "removed".into()), ("kind", kind)]);
    Ok(0)
}

fn tilde(path: &Path) -> String {
    let home = home();
    let home_s = home.to_string_lossy();
    let home_s = home_s.trim_end_matches('/');
    let path_s = path.to_string_lossy();
    if let Some(rest) = path_s.strip_prefix(&format!("{home_s}/")) {
        format!("~/{rest}")
    } else {
        path_s.into_owned()
    }
}

fn cmd_status(args: &Args) -> Result<i32> {
    let state = load_state()?;
    let reason = off_reason();
    if reason.is_empty() {
        say(&[("update", "on".into())]);
    } else {
        say(&[("update", "off".into()), ("reason", reason.clone())]);
    }
    let kind = state_str(&state, "schedule_kind").unwrap_or_default();
    let files = if kind.is_empty() {
        Vec::new()
    } else {
        schedule_files(&kind)
    };
    if kind.is_empty() {
        let reason = if state.get("schedule_opt_out").is_some() {
            "removed-by-user"
        } else {
            "not-installed"
        };
        say(&[("schedule", "none".into()), ("reason", reason.into())]);
    } else {
        let present = if !files.is_empty() {
            files.iter().all(|p| p.exists())
        } else if which("crontab").is_some() {
            crontab_lines().iter().any(|line| line.contains(CRON_MARKER))
        } else {
            false
        };
        let where_ = if files.is_empty() {
            "crontab".into()
        } else {
            files.iter().map(|p| tilde(p)).collect::<Vec<_>>().join(",")
        };
        say(&[
            ("schedule", kind),
            (
                "time",
                format!("{}-local", state_str(&state, "schedule_time").unwrap_or_else(|| "-".into())),
            ),
            ("jitter", format!("{}m", DEFAULT_JITTER_SECONDS / 60)),
            ("installed", if present { "yes".into() } else { "missing".into() }),
            ("where", where_),
        ]);
        if !reason.is_empty() {
            say(&[
                ("scheduled_run", "runs-daily-but-makes-no-request".into()),
                ("until", "memthena update on".into()),
            ]);
        }
    }
    say(&[
        (
            "last_check",
            state_str(&state, "last_check").unwrap_or_else(|| "never".into()),
        ),
        (
            "last_sequence",
            state_str(&state, "last_sequence").unwrap_or_else(|| "-".into()),
        ),
    ]);
    say(&[
        (
            "last_result",
            state_str(&state, "last_result").unwrap_or_else(|| "none-yet".into()),
        ),
        (
            "action",
            state_str(&state, "last_action").unwrap_or_else(|| "-".into()),
        ),
        (
            "at",
            state_str(&state, "last_result_at").unwrap_or_else(|| "-".into()),
        ),
        (
            "detail",
            state_str(&state, "last_result_detail").unwrap_or_else(|| "-".into()),
        ),
    ]);
    let managed = managed_version(&args.package_root);
    say(&[
        (
            "current",
            if managed.is_empty() {
                args.cli_version.clone()
            } else {
                managed.clone()
            },
        ),
        (
            "install",
            if managed.is_empty() {
                "unmanaged".into()
            } else {
                "managed".into()
            },
        ),
        (
            "previous",
            state_str(&state, "previous").unwrap_or_else(|| "-".into()),
        ),
    ]);
    Ok(0)
}

fn record_result(action: &str, result: &str, detail: &str) {
    let Ok(mut state) = load_state() else {
        return;
    };
    let collapsed = detail.split_whitespace().collect::<Vec<_>>().join("-");
    let detail = if collapsed.is_empty() {
        "-".into()
    } else {
        collapsed.chars().take(160).collect()
    };
    state.insert("last_action".into(), Json::String(action.into()));
    state.insert("last_result".into(), Json::String(result.into()));
    state.insert("last_result_at".into(), Json::String(format_time(now_secs())));
    state.insert("last_result_detail".into(), Json::String(detail));
    let _ = save_state(&state);
}

fn cmd_make_manifest(argv: &[String]) -> Result<i32> {
    let mut version = None;
    let mut sequence: Option<i64> = None;
    let mut base_url = None;
    let mut valid_days = 60i64;
    let mut notes_file = None;
    let mut artifacts = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--version" => {
                i += 1;
                version = argv.get(i).cloned();
            }
            "--sequence" => {
                i += 1;
                sequence = argv.get(i).and_then(|s| s.parse().ok());
            }
            "--base-url" => {
                i += 1;
                base_url = argv.get(i).cloned();
            }
            "--valid-days" => {
                i += 1;
                valid_days = argv.get(i).and_then(|s| s.parse().ok()).unwrap_or(60);
            }
            "--notes-file" => {
                i += 1;
                notes_file = argv.get(i).cloned();
            }
            "--artifact" => {
                i += 1;
                if let Some(spec) = argv.get(i) {
                    artifacts.push(spec.clone());
                }
            }
            other => {
                return Err(UpdateError::new(EXIT_USAGE, format!("unexpected argument {other}")));
            }
        }
        i += 1;
    }
    let version = version.ok_or_else(|| UpdateError::new(EXIT_USAGE, "make-manifest requires --version"))?;
    let sequence = sequence.ok_or_else(|| UpdateError::new(EXIT_USAGE, "make-manifest requires --sequence"))?;
    let base_url = base_url.ok_or_else(|| UpdateError::new(EXIT_USAGE, "make-manifest requires --base-url"))?;
    version_key(&version)?;
    let now = now_secs();
    let mut artifact_json = Vec::new();
    for spec in artifacts {
        let (kind, path) = spec.split_once('=').unwrap_or((spec.as_str(), ""));
        let path = PathBuf::from(path);
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let size = fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(0);
        artifact_json.push(Json::Map(vec![
            ("kind".into(), Json::String(kind.to_string())),
            ("name".into(), Json::String(name.clone())),
            (
                "url".into(),
                Json::String(format!(
                    "{}/stable/{version}/{name}",
                    base_url.trim_end_matches('/')
                )),
            ),
            ("sha256".into(), Json::String(sha256_file(&path)?)),
            ("size".into(), Json::Number(size.to_string())),
        ]));
    }
    let mut fields = vec![
        ("format".into(), Json::String(FORMAT.into())),
        ("channel".into(), Json::String(CHANNEL.into())),
        ("sequence".into(), Json::Number(sequence.to_string())),
        ("version".into(), Json::String(version)),
        ("published_at".into(), Json::String(format_time(now))),
        (
            "expires_at".into(),
            Json::String(format_time(now + valid_days * 86400)),
        ),
        ("artifacts".into(), Json::List(artifact_json)),
    ];
    if let Some(notes_file) = notes_file {
        let notes = fs::read_to_string(notes_file).unwrap_or_default();
        fields.push(("notes".into(), Json::String(notes.trim().to_string())));
    }
    let raw = {
        let mut text = dump_json(&Json::Map(fields), 0);
        text.push('\n');
        text
    };
    validate_manifest(raw.as_bytes(), now)?;
    print!("{raw}");
    Ok(0)
}

fn cmd_verify_files(argv: &[String]) -> Result<i32> {
    let mut manifest = None;
    let mut artifacts_dir = None;
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--manifest" => {
                i += 1;
                manifest = argv.get(i).cloned();
            }
            "--artifacts-dir" => {
                i += 1;
                artifacts_dir = argv.get(i).cloned();
            }
            other => return Err(UpdateError::new(EXIT_USAGE, format!("unexpected argument {other}"))),
        }
        i += 1;
    }
    let manifest = manifest.ok_or_else(|| UpdateError::new(EXIT_USAGE, "verify-files requires --manifest"))?;
    let keys = trusted_keys()?;
    if keys.is_empty() {
        return Err(UpdateError::new(
            EXIT_UNAVAILABLE,
            "no pinned release key (set MEMTHENA_UPDATE_PUBKEY to the .pub file to check a new key)",
        ));
    }
    let raw = fs::read(&manifest).map_err(|e| UpdateError::new(EXIT_NOINPUT, e.to_string()))?;
    let signature = fs::read_to_string(format!("{manifest}.minisig")).map_err(|e| UpdateError::new(EXIT_NOINPUT, e.to_string()))?;
    ed25519::minisign_verify(&raw, &signature, &keys).map_err(|e| UpdateError::new(EXIT_DATA, e))?;
    let parsed = validate_manifest(&raw, now_secs())?;
    if let Some(dir) = artifacts_dir {
        for item in &parsed.artifacts {
            let path = Path::new(&dir).join(&item.name);
            let size = fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(-1);
            if sha256_file(&path)? != item.sha256 || size != item.size {
                return Err(UpdateError::new(
                    EXIT_DATA,
                    format!("artifact {} does not match the manifest", item.name),
                ));
            }
        }
    }
    say(&[
        ("verify", "ok".into()),
        ("version", parsed.version),
        ("sequence", parsed.sequence.to_string()),
        ("expires", parsed.expires_at),
    ]);
    Ok(0)
}

fn parse_json(text: &str) -> Option<Json> {
    let mut parser = JsonParser {
        bytes: text.as_bytes(),
        index: 0,
    };
    parser.skip_ws();
    let value = parser.value().ok()?;
    parser.skip_ws();
    if parser.index != parser.bytes.len() {
        return None;
    }
    Some(value)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl JsonParser<'_> {
    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.index), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.index += 1;
        }
    }
    fn value(&mut self) -> std::result::Result<Json, ()> {
        self.skip_ws();
        match self.bytes.get(self.index) {
            Some(b'n') => self.literal(b"null", Json::Null),
            Some(b't') => self.literal(b"true", Json::Bool(true)),
            Some(b'f') => self.literal(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => self.list(),
            Some(b'{') => self.map(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(()),
        }
    }
    fn literal(&mut self, token: &[u8], value: Json) -> std::result::Result<Json, ()> {
        if self.bytes.get(self.index..self.index + token.len()) == Some(token) {
            self.index += token.len();
            Ok(value)
        } else {
            Err(())
        }
    }
    fn string(&mut self) -> std::result::Result<String, ()> {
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
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.hex4()?;
                            out.push(char::from_u32(code).ok_or(())?);
                        }
                        _ => return Err(()),
                    }
                }
                b if b < 0x20 => return Err(()),
                b if b < 0x80 => out.push(b as char),
                _ => {
                    let start = self.index - 1;
                    let width = utf8_width(byte).ok_or(())?;
                    let slice = self.bytes.get(start..start + width).ok_or(())?;
                    out.push_str(std::str::from_utf8(slice).map_err(|_| ())?);
                    self.index = start + width;
                }
            }
        }
        Err(())
    }
    fn hex4(&mut self) -> std::result::Result<u32, ()> {
        let slice = self.bytes.get(self.index..self.index + 4).ok_or(())?;
        self.index += 4;
        u32::from_str_radix(std::str::from_utf8(slice).map_err(|_| ())?, 16).map_err(|_| ())
    }
    fn number(&mut self) -> std::result::Result<Json, ()> {
        let start = self.index;
        if self.bytes.get(self.index) == Some(&b'-') {
            self.index += 1;
        }
        match self.bytes.get(self.index) {
            Some(b'0') => self.index += 1,
            Some(b'1'..=b'9') => {
                self.index += 1;
                while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                    self.index += 1;
                }
            }
            _ => return Err(()),
        }
        if self.bytes.get(self.index) == Some(&b'.') {
            self.index += 1;
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        if matches!(self.bytes.get(self.index), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.bytes.get(self.index), Some(b'+' | b'-')) {
                self.index += 1;
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        let token = std::str::from_utf8(&self.bytes[start..self.index]).map_err(|_| ())?;
        Ok(Json::Number(token.to_string()))
    }
    fn list(&mut self) -> std::result::Result<Json, ()> {
        self.index += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.index) == Some(&b']') {
            self.index += 1;
            return Ok(Json::List(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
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
    fn map(&mut self) -> std::result::Result<Json, ()> {
        self.index += 1;
        let mut fields = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Ok(Json::Map(fields));
        }
        loop {
            self.skip_ws();
            if self.bytes.get(self.index) != Some(&b'"') {
                return Err(());
            }
            let key = self.string()?;
            self.skip_ws();
            if self.bytes.get(self.index) != Some(&b':') {
                return Err(());
            }
            self.index += 1;
            fields.push((key, self.value()?));
            self.skip_ws();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Json::Map(fields));
                }
                _ => return Err(()),
            }
        }
    }
}

fn utf8_width(byte: u8) -> Option<usize> {
    match byte {
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}

fn dump_json(value: &Json, indent: usize) -> String {
    match value {
        Json::Null => "null".into(),
        Json::Bool(true) => "true".into(),
        Json::Bool(false) => "false".into(),
        Json::Number(n) => n.clone(),
        Json::String(s) => dump_string(s),
        Json::List(items) => {
            if items.is_empty() {
                return "[]".into();
            }
            let mut out = String::from("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                out.push_str(&dump_json(item, indent + 1));
                if i + 1 != items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push(']');
            out
        }
        Json::Map(fields) => {
            if fields.is_empty() {
                return "{}".into();
            }
            let mut sorted = fields.clone();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            let mut out = String::from("{\n");
            for (i, (k, v)) in sorted.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                out.push_str(&dump_string(k));
                out.push_str(": ");
                out.push_str(&dump_json(v, indent + 1));
                if i + 1 != sorted.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
            out
        }
    }
}

fn dump_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod extract_regression {
    use super::*;

    fn header(name: &str, size: u64, typeflag: u8) -> [u8; 512] {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let mode = b"0000644\0";
        header[100..108].copy_from_slice(mode);
        let size_text = format!("{size:011o}\0");
        header[124..136].copy_from_slice(size_text.as_bytes());
        header[156] = typeflag;
        header[257..263].copy_from_slice(b"ustar\0");
        header
    }

    fn pad(data: &mut Vec<u8>) {
        while data.len() % 512 != 0 {
            data.push(0);
        }
    }

    fn member(name: &str, typeflag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = header(name, body.len() as u64, typeflag).to_vec();
        out.extend_from_slice(body);
        pad(&mut out);
        out
    }

    fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
        let mut child = Command::new("gzip")
            .args(["-n", "-c"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(raw).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        output.stdout
    }

    fn workdir(label: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("memthena-extract-{}-{label}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run(label: &str, tar: &[u8]) -> (Result<PathBuf>, PathBuf) {
        let dir = workdir(label);
        let archive = dir.join("artifact.tar.gz");
        fs::write(&archive, gzip_bytes(tar)).unwrap();
        let dest = dir.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let result = safe_extract(&archive, &dest);
        (result, dest)
    }

    #[test]
    fn symlink_followed_by_large_tail_returns_promptly() {
        let mut tar = member("pkg/link", b'2', b"");
        tar.extend(member("pkg/big", b'0', &vec![b'a'; 256 * 1024]));
        tar.extend([0u8; 1024]);
        let (result, _) = run("symlink", &tar);
        let err = result.expect_err("symlink must be rejected");
        assert!(err.message.contains("link or special file"), "{}", err.message);
    }

    #[test]
    fn large_trailing_data_after_zero_blocks_fails_closed() {
        let mut tar = member("pkg/file.txt", b'0', b"hello\n");
        tar.extend([0u8; 1024]);
        tar.extend(vec![b'z'; 256 * 1024]);
        let (result, _) = run("trail", &tar);
        let err = result.expect_err("oversized trailing data must fail");
        assert!(err.message.contains("trailing"), "{}", err.message);
    }

    #[test]
    fn normal_archive_with_tar_padding_extracts() {
        let mut tar = member("pkg/file.txt", b'0', b"hello\n");
        tar.extend([0u8; 1024]);
        tar.resize(tar.len() + 10 * 1024, 0);
        let (result, _) = run("normal", &tar);
        let root = result.expect("normal archive extracts");
        assert_eq!(fs::read(root.join("file.txt")).unwrap(), b"hello\n");
    }

    #[test]
    fn oversized_metadata_headers_are_rejected_before_allocation() {
        for flag in [b'L', b'x', b'g'] {
            let mut tar = member("pkg/meta", flag, &vec![b'n'; 128 * 1024]);
            tar.extend(member("pkg/file.txt", b'0', b"hello\n"));
            tar.extend([0u8; 1024]);
            let (result, _) = run(&format!("meta-{}", flag as char), &tar);
            let err = result.expect_err("oversized metadata must be rejected");
            assert!(err.message.contains("metadata is too large"), "{} {}", flag as char, err.message);
        }
    }
}
