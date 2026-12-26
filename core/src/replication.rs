//! Deterministic, custody-aware replication and staged OpenClaw adapter.
//! Straight translation of the former Python helper. Archive layout, manifest
//! JSON, CLI JSON, exit codes, and stderr (`memthena: ...`) stay the same.
//! CLI: `memthena-core replication export|import|openclaw ...`

use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA_VERSION: i64 = 3;
const OKF_VERSION: &str = "0.3";
const SUPPORTED_OKF_VERSIONS: [&str; 2] = ["0.2", "0.3"];
const REPLICATION_FORMAT: &str = "llm-brain-replication.v1";
const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;
const OPENCLAW_VERSIONS: [&str; 2] = ["2026.9.2", "2026.9.6"];

// >>> generated: secret-patterns (edit lib/secret_patterns.py, then run scripts/sync-secret-patterns.py)
const SECRET_MULTILINE_SOURCE: &str = r#"-----BEGIN [A-Z ]*PRIVATE KEY-----|(?<![A-Za-z0-9_])sk-(proj-)?[A-Za-z0-9_-]{16,}|(?<![A-Za-z0-9_])AKIA[0-9A-Z]{16}|(?<![A-Za-z0-9_])gh[pousr]_[A-Za-z0-9_]{20,}|(?<![A-Za-z0-9_])xox[baprs]-[A-Za-z0-9-]{10,}|(api[_-]?key|secret|password|token)\s*[:=]\s*"?[A-Za-z0-9_./+=-]{16,}"#;
// <<< generated: secret-patterns

#[derive(Debug)]
enum Fail {
    Lane { message: String, code: i32 },
    Io(String),
}

impl Fail {
    fn lane(message: impl Into<String>, code: i32) -> Self {
        Fail::Lane {
            message: message.into(),
            code,
        }
    }
}

type R<T> = Result<T, Fail>;

fn error<T>(message: impl Into<String>, code: i32) -> R<T> {
    Err(Fail::lane(message, code))
}

#[derive(Clone, Debug)]
enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

impl Json {
    fn as_map(&self) -> Option<&[(String, Json)]> {
        match self {
            Json::Map(fields) => Some(fields),
            _ => None,
        }
    }

    fn as_map_mut(&mut self) -> Option<&mut Vec<(String, Json)>> {
        match self {
            Json::Map(fields) => Some(fields),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[Json]> {
        match self {
            Json::List(items) => Some(items),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(text) => Some(text),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    fn as_int(&self) -> Option<i64> {
        match self {
            Json::Int(value) => Some(*value),
            _ => None,
        }
    }

    fn get<'a>(&'a self, key: &str) -> Option<&'a Json> {
        self.as_map()
            .and_then(|fields| fields.iter().find(|(name, _)| name == key).map(|(_, value)| value))
    }

    fn truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(value) => *value,
            Json::Int(value) => *value != 0,
            Json::Float(value) => *value != 0.0,
            Json::String(text) => !text.is_empty(),
            Json::List(items) => !items.is_empty(),
            Json::Map(fields) => !fields.is_empty(),
        }
    }

    fn py_eq(&self, other: &Json) -> bool {
        match (self, other) {
            (Json::Null, Json::Null) => true,
            (Json::Bool(a), Json::Bool(b)) => a == b,
            (Json::Int(a), Json::Int(b)) => a == b,
            (Json::Float(a), Json::Float(b)) => a == b,
            (Json::Int(a), Json::Float(b)) | (Json::Float(b), Json::Int(a)) => (*a as f64) == *b,
            (Json::String(a), Json::String(b)) => a == b,
            (Json::List(a), Json::List(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(left, right)| left.py_eq(right))
            }
            (Json::Map(a), Json::Map(b)) => {
                if a.len() != b.len() {
                    return false;
                }
                a.iter().all(|(key, value)| {
                    b.iter()
                        .find(|(other_key, _)| other_key == key)
                        .map(|(_, other_value)| value.py_eq(other_value))
                        .unwrap_or(false)
                })
            }
            _ => false,
        }
    }
}

pub fn run(args: &[String]) -> i32 {
    apply_compat_env();
    match run_inner(args) {
        Ok(code) => code,
        Err(Fail::Lane { message, code }) => {
            eprintln!("memthena: {message}");
            code
        }
        Err(Fail::Io(message)) => {
            eprintln!("memthena: replication I/O failure: {message}");
            73
        }
    }
}

fn run_inner(args: &[String]) -> R<i32> {
    if args.is_empty() {
        return error("replication requires export, import, or openclaw", 64);
    }
    match args[0].as_str() {
        "export" => {
            let result = do_replication_export(&args[1..])?;
            print_json(&result);
            Ok(0)
        }
        "import" => {
            let result = do_replication_import(&args[1..])?;
            print_json(&result);
            Ok(0)
        }
        "openclaw" => {
            let result = do_openclaw(&args[1..])?;
            print_json(&result);
            Ok(0)
        }
        other => error(format!("unknown replication command: {other}"), 64),
    }
}

fn apply_compat_env() {
    let pairs: Vec<(String, String)> = env::vars().collect();
    for (name, value) in pairs {
        if let Some(rest) = name.strip_prefix("LLM_BRAIN_") {
            if rest.is_empty() || value.is_empty() {
                continue;
            }
            let dest = format!("MEMTHENA_{rest}");
            if env::var_os(&dest).map(|v| v.is_empty()).unwrap_or(true) {
                env::set_var(dest, value);
            }
        }
    }
}

fn print_json(value: &Json) {
    let mut out = String::new();
    write_canonical(value, &mut out);
    print!("{out}");
}

fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sha256_file(path: &Path) -> R<String> {
    let data = fs::read(path).map_err(|e| Fail::Io(e.to_string()))?;
    Ok(sha256_bytes(&data))
}

fn canonical_json(value: &Json) -> Vec<u8> {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out.push('\n');
    out.into_bytes()
}

fn write_canonical(value: &Json, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Int(n) => out.push_str(&n.to_string()),
        Json::Float(n) => out.push_str(&python_float(*n)),
        Json::String(text) => write_json_string(text, out),
        Json::List(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Json::Map(fields) => {
            let mut keys: Vec<&(String, Json)> = fields.iter().collect();
            keys.sort_by(|left, right| left.0.cmp(&right.0));
            out.push('{');
            for (index, (key, item)) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

fn python_float(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        };
    }
    let text = format!("{value}");
    if text.contains('.') || text.contains('e') || text.contains('E') {
        text
    } else {
        format!("{text}.0")
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn parse_json(text: &str) -> Result<Json, String> {
    let mut parser = JsonParser {
        bytes: text.as_bytes(),
        index: 0,
    };
    parser.skip_ws();
    let value = parser.value()?;
    parser.skip_ws();
    if parser.index != parser.bytes.len() {
        return Err("invalid JSON".into());
    }
    Ok(value)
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

    fn value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.bytes.get(self.index) {
            Some(b'n') => self.literal(b"null", Json::Null),
            Some(b't') => self.literal(b"true", Json::Bool(true)),
            Some(b'f') => self.literal(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => self.list(),
            Some(b'{') => self.map(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err("invalid JSON".into()),
        }
    }

    fn literal(&mut self, token: &[u8], value: Json) -> Result<Json, String> {
        if self.bytes.get(self.index..self.index + token.len()) == Some(token) {
            self.index += token.len();
            Ok(value)
        } else {
            Err("invalid JSON".into())
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.index += 1;
        let mut out = String::new();
        while let Some(&byte) = self.bytes.get(self.index) {
            self.index += 1;
            match byte {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.index)
                        .ok_or_else(|| "invalid JSON".to_string())?;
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
                            if (0xd800..0xdc00).contains(&code) {
                                if self.bytes.get(self.index..self.index + 2) == Some(b"\\u") {
                                    self.index += 2;
                                    let low = self.hex4()?;
                                    if (0xdc00..0xe000).contains(&low) {
                                        let scalar =
                                            0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
                                        out.push(
                                            char::from_u32(scalar)
                                                .ok_or_else(|| "invalid JSON".to_string())?,
                                        );
                                        continue;
                                    }
                                }
                                return Err("invalid JSON".into());
                            }
                            out.push(
                                char::from_u32(code).ok_or_else(|| "invalid JSON".to_string())?,
                            );
                        }
                        _ => return Err("invalid JSON".into()),
                    }
                }
                b if b < 0x20 => return Err("invalid JSON".into()),
                b if b < 0x80 => out.push(b as char),
                _ => {
                    let start = self.index - 1;
                    let width = utf8_width(byte).ok_or_else(|| "invalid JSON".to_string())?;
                    let end = start + width;
                    let slice = self
                        .bytes
                        .get(start..end)
                        .ok_or_else(|| "invalid JSON".to_string())?;
                    let text = std::str::from_utf8(slice).map_err(|_| "invalid JSON".to_string())?;
                    out.push_str(text);
                    self.index = end;
                }
            }
        }
        Err("invalid JSON".into())
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let slice = self
            .bytes
            .get(self.index..self.index + 4)
            .ok_or_else(|| "invalid JSON".to_string())?;
        self.index += 4;
        let text = std::str::from_utf8(slice).map_err(|_| "invalid JSON".to_string())?;
        u32::from_str_radix(text, 16).map_err(|_| "invalid JSON".to_string())
    }

    fn number(&mut self) -> Result<Json, String> {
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
            _ => return Err("invalid JSON".into()),
        }
        let mut float = false;
        if self.bytes.get(self.index) == Some(&b'.') {
            float = true;
            self.index += 1;
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err("invalid JSON".into());
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        if matches!(self.bytes.get(self.index), Some(b'e' | b'E')) {
            float = true;
            self.index += 1;
            if matches!(self.bytes.get(self.index), Some(b'+' | b'-')) {
                self.index += 1;
            }
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err("invalid JSON".into());
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        let token =
            std::str::from_utf8(&self.bytes[start..self.index]).map_err(|_| "invalid JSON".to_string())?;
        if float {
            let value: f64 = token.parse().map_err(|_| "invalid JSON".to_string())?;
            Ok(Json::Float(value))
        } else {
            match token.parse::<i64>() {
                Ok(value) => Ok(Json::Int(value)),
                Err(_) => {
                    let value: f64 = token.parse().map_err(|_| "invalid JSON".to_string())?;
                    Ok(Json::Float(value))
                }
            }
        }
    }

    fn list(&mut self) -> Result<Json, String> {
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
                _ => return Err("invalid JSON".into()),
            }
        }
    }

    fn map(&mut self) -> Result<Json, String> {
        self.index += 1;
        let mut fields: Vec<(String, Json)> = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Ok(Json::Map(fields));
        }
        loop {
            self.skip_ws();
            if self.bytes.get(self.index) != Some(&b'"') {
                return Err("invalid JSON".into());
            }
            let key = self.string()?;
            self.skip_ws();
            if self.bytes.get(self.index) != Some(&b':') {
                return Err("invalid JSON".into());
            }
            self.index += 1;
            let value = self.value()?;
            if let Some(existing) = fields.iter_mut().find(|(name, _)| name == &key) {
                existing.1 = value;
            } else {
                fields.push((key, value));
            }
            self.skip_ws();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Json::Map(fields));
                }
                _ => return Err("invalid JSON".into()),
            }
        }
    }
}

fn utf8_width(byte: u8) -> Option<usize> {
    match byte {
        0x00..=0x7f => Some(1),
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}

fn secret_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let crate_pattern = format!(
            "(?i){}",
            SECRET_MULTILINE_SOURCE.replace("(?<![A-Za-z0-9_])", "(?:^|[^A-Za-z0-9_])")
        );
        Regex::new(&crate_pattern).expect("secret pattern")
    })
}

fn id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$").unwrap())
}

fn ref_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:okf|episodes|review|sources)/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.md").unwrap()
    })
}

fn is_ref_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' || ch == '-'
}

fn ref_uri_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(okf|episode|episodes|review|source|sources)://([A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*)")
            .unwrap()
    })
}

fn frontmatter_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z][A-Za-z0-9_.-]*):\s*(.*)$").unwrap())
}

fn hex64_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-f]{64}$").unwrap())
}

fn secret_search(text: &str) -> bool {
    secret_re().is_match(text)
}

fn valid_project_id(value: &str) -> bool {
    id_re().is_match(value) && !value.contains('/') && !value.contains('\\')
}

fn posix_parts(value: &str) -> Vec<&str> {
    value.split('/').filter(|part| !part.is_empty() && *part != ".").collect()
}

fn safe_relative(value: &str) -> bool {
    if value.is_empty() || value.contains('\\') || value.contains('\0') {
        return false;
    }
    if value.starts_with('/') {
        return false;
    }
    let parts = posix_parts(value);
    if parts.is_empty() {
        return false;
    }
    if parts.iter().any(|part| *part == "..") {
        return false;
    }
    // pathlib keeps a trailing empty? already filtered. Reject original empty parts
    // that pathlib would collapse, matching `all(part not in ("", ".") ...)`.
    // After pathlib normalisation those collapse, so `foo/./bar` is accepted.
    true
}

fn safe_archive_path(value: &str) -> bool {
    safe_relative(value)
        && value != "manifest.json"
        && (value.starts_with("okf/")
            || value.starts_with("episodes/")
            || value.starts_with("review/")
            || value.starts_with("sources/"))
}

fn expand_user(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text == "~" {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = text.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    path.to_path_buf()
}

fn resolve_path(path: &Path) -> PathBuf {
    let expanded = expand_user(path);
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(expanded)
    };
    let mut pending: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = absolute.clone();
    loop {
        if cursor.exists() {
            let mut resolved = fs::canonicalize(&cursor).unwrap_or(cursor);
            for name in pending.into_iter().rev() {
                resolved.push(name);
            }
            return resolved;
        }
        match cursor.file_name() {
            Some(name) => {
                pending.push(name.to_os_string());
                if !cursor.pop() {
                    break;
                }
            }
            None => break,
        }
    }
    absolute
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn read_bounded(path: &Path) -> R<Vec<u8>> {
    if is_symlink(path) {
        return error(format!("symlinked file is not permitted: {}", path.display()), 73);
    }
    let size = match fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(_) => return error(format!("unable to stat file: {}", path.display()), 66),
    };
    if size > MAX_FILE_BYTES as u64 {
        return error(format!("file exceeds 10 MiB bound: {}", path.display()), 65);
    }
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(_) => return error(format!("unable to read file: {}", path.display()), 66),
    };
    if data.len() as u64 != size {
        return error(format!("file changed while reading: {}", path.display()), 73);
    }
    Ok(data)
}

fn text_for(data: &[u8], path: &str) -> R<String> {
    match std::str::from_utf8(data) {
        Ok(text) => Ok(text.to_string()),
        Err(_) => error(format!("non-UTF-8 text is not permitted: {path}"), 65),
    }
}

fn scalar(value: &str) -> String {
    let value = value.trim();
    let chars: Vec<char> = value.chars().collect();
    if chars.len() >= 2 && chars[0] == chars[chars.len() - 1] && (chars[0] == '"' || chars[0] == '\'') {
        if chars[0] == '"' {
            if let Ok(decoded) = parse_json(value) {
                return match decoded {
                    Json::String(text) => text,
                    other => json_str_fallback(&other),
                };
            }
        }
        return chars[1..chars.len() - 1].iter().collect();
    }
    value.to_string()
}

fn json_str_fallback(value: &Json) -> String {
    match value {
        Json::Null => "None".into(),
        Json::Bool(true) => "True".into(),
        Json::Bool(false) => "False".into(),
        Json::Int(n) => n.to_string(),
        Json::Float(n) => python_float(*n),
        Json::String(text) => text.clone(),
        other => {
            let mut out = String::new();
            write_canonical(other, &mut out);
            out
        }
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let split = match bytes[i] {
            b'\n' => Some(1),
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    Some(2)
                } else {
                    Some(1)
                }
            }
            _ => None,
        };
        if let Some(width) = split {
            lines.push(&text[start..i]);
            i += width;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn frontmatter(data: &[u8], path: &str) -> R<HashMap<String, String>> {
    let text = text_for(data, path)?;
    let mut result = HashMap::new();
    if !text.starts_with("---\n") {
        return Ok(result);
    }
    let lines = split_lines(&text);
    for line in lines.into_iter().skip(1) {
        if line.trim() == "---" {
            break;
        }
        if let Some(caps) = frontmatter_line_re().captures(line) {
            result.insert(caps[1].to_string(), scalar(&caps[2]));
        }
    }
    Ok(result)
}

fn sensitivity(meta: &HashMap<String, String>) -> String {
    meta.get("brain_sensitivity")
        .or_else(|| meta.get("sensitivity"))
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "internal".into())
}

fn strip_quotes(value: &str) -> String {
    value
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .to_lowercase()
}

fn protected(meta: &HashMap<String, String>, data: &[u8], rel: &str) -> Option<String> {
    if Path::new(rel)
        .components()
        .any(|part| part.as_os_str() == "quarantine")
        || rel.split('/').any(|part| part == "quarantine")
    {
        return Some("quarantine-path".into());
    }
    let level = sensitivity(meta);
    if matches!(level.as_str(), "restricted" | "secret" | "private" | "quarantine") {
        return Some(format!("sensitivity-{level}"));
    }
    let state = meta
        .get("brain_review_state")
        .or_else(|| meta.get("review_state"))
        .map(|value| value.to_lowercase())
        .unwrap_or_default();
    if state == "quarantine" {
        return Some("quarantine-state".into());
    }
    let origin = strip_quotes(meta.get("brain_origin").map(String::as_str).unwrap_or(""));
    if matches!(origin.as_str(), "gmail" | "google-drive" | "google-workspace") {
        return Some("google-workspace-origin".into());
    }
    if strip_quotes(meta.get("brain_owner_only").map(String::as_str).unwrap_or("")) == "true" {
        return Some("owner-only".into());
    }
    let share = strip_quotes(meta.get("brain_share_scope").map(String::as_str).unwrap_or(""));
    if !share.is_empty() && share != "all-agents" && share != "this-owner" {
        let label = if share == "this-agent" {
            "this-agent"
        } else {
            "invalid"
        };
        return Some(format!("share-scope-{label}"));
    }
    match text_for(data, rel) {
        Ok(text) => {
            if secret_search(&text) {
                Some("secret-scan".into())
            } else {
                None
            }
        }
        Err(_) => Some("non-utf8".into()),
    }
}

fn relpath(path: &Path, root: &Path) -> R<String> {
    let value = match path.strip_prefix(root) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => return error(format!("path escapes project root: {}", path.display()), 65),
    };
    if !safe_relative(&value) {
        return error(format!("unsafe relative path: {value}"), 65);
    }
    Ok(value)
}

fn iter_markdown(root: &Path, prefix: &str) -> R<Vec<(String, PathBuf)>> {
    let base = root.join(prefix);
    if !base.is_dir() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    collect_markdown(root, &base, &mut result)?;
    result.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(result)
}

fn collect_markdown(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> R<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_symlink(&path) {
            continue;
        }
        if path.is_dir() {
            collect_markdown(root, &path, out)?;
            continue;
        }
        if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            out.push((relpath(&path, root)?, path));
        }
    }
    Ok(())
}

fn index_records(root: &Path) -> R<HashMap<String, String>> {
    let mut result = HashMap::new();
    for prefix in ["okf", "episodes", "review"] {
        for (rel, path) in iter_markdown(root, prefix)? {
            let meta = frontmatter(&read_bounded(&path)?, &rel)?;
            for key in [
                "brain_claim_id",
                "brain_procedure_id",
                "brain_reference_id",
                "brain_topic_id",
                "brain_episode_id",
                "brain_candidate_id",
                "brain_review_id",
            ] {
                let value = meta.get(key).map(|item| item.trim().to_string()).unwrap_or_default();
                if !value.is_empty() && !result.contains_key(&value) {
                    result.insert(value, rel.clone());
                }
            }
            let stem = Path::new(&rel)
                .file_stem()
                .and_then(|item| item.to_str())
                .unwrap_or("")
                .to_string();
            if !stem.is_empty() && !result.contains_key(&stem) {
                result.insert(stem, rel);
            }
        }
    }
    Ok(result)
}

fn path_stem(value: &str) -> String {
    Path::new(value)
        .file_stem()
        .and_then(|item| item.to_str())
        .unwrap_or("")
        .to_string()
}

fn path_from_reference(
    reference: &str,
    indexes: &HashMap<String, String>,
    root: &Path,
) -> Option<String> {
    let mut reference = scalar(reference.trim().trim_matches('`'));
    if reference.is_empty() {
        return None;
    }
    if reference.starts_with("file://") {
        return None;
    }
    if let Some((scheme, value)) = reference.split_once("://") {
        if matches!(
            scheme,
            "okf" | "episode" | "episodes" | "review" | "source" | "sources"
        ) {
            if scheme == "okf" {
                reference = if value.starts_with("okf/") {
                    value.to_string()
                } else {
                    format!("okf/{value}")
                };
            } else if scheme == "source" || scheme == "sources" {
                reference = if value.starts_with("sources/") {
                    value.to_string()
                } else {
                    format!("sources/{value}")
                };
            } else if scheme == "review" {
                reference = if value.starts_with("review/") {
                    value.to_string()
                } else {
                    format!("review/{value}")
                };
            } else {
                let exact = indexes
                    .get(value)
                    .cloned()
                    .or_else(|| indexes.get(&path_stem(value)).cloned());
                if let Some(exact) = exact {
                    if exact.starts_with("episodes/") {
                        return Some(exact);
                    }
                }
                reference = if value.starts_with("episodes/") {
                    value.to_string()
                } else {
                    format!("episodes/{value}")
                };
            }
        }
    }
    if reference.starts_with("okf/")
        || reference.starts_with("episodes/")
        || reference.starts_with("review/")
        || reference.starts_with("sources/")
    {
        if !reference.ends_with(".md")
            && (reference.starts_with("episodes/") || reference.starts_with("review/"))
        {
            reference.push_str(".md");
        }
        if safe_relative(&reference) && root.join(&reference).is_file() {
            return Some(reference);
        }
    }
    let exact = indexes
        .get(&reference)
        .cloned()
        .or_else(|| indexes.get(&path_stem(&reference)).cloned());
    if let Some(exact) = exact {
        if root.join(&exact).is_file() {
            return Some(exact);
        }
    }
    None
}

fn references_from(rel: &str, data: &[u8]) -> R<Vec<String>> {
    let text = text_for(data, rel)?;
    let mut found = BTreeSet::new();
    for mat in ref_path_re().find_iter(&text) {
        let start = mat.start();
        let end = mat.end();
        let before_ok = text[..start]
            .chars()
            .next_back()
            .map(|ch| !is_ref_token_char(ch))
            .unwrap_or(true);
        let after_ok = text[end..]
            .chars()
            .next()
            .map(|ch| !is_ref_token_char(ch))
            .unwrap_or(true);
        if before_ok && after_ok {
            found.insert(mat.as_str().to_string());
        }
    }
    for caps in ref_uri_re().captures_iter(&text) {
        let scheme = &caps[1];
        let value = &caps[2];
        if scheme == "okf" {
            found.insert(if value.starts_with("okf/") {
                value.to_string()
            } else {
                format!("okf/{value}")
            });
        } else if scheme == "source" || scheme == "sources" {
            found.insert(if value.starts_with("sources/") {
                value.to_string()
            } else {
                format!("sources/{value}")
            });
        } else if scheme == "review" {
            found.insert(if value.starts_with("review/") {
                value.to_string()
            } else {
                format!("review/{value}")
            });
        } else {
            found.insert(if value.starts_with("episodes/") {
                value.to_string()
            } else {
                format!("episodes/{value}")
            });
        }
    }
    Ok(found.into_iter().collect())
}

fn json_to_meta_map(value: &Json) -> HashMap<String, Json> {
    let mut map = HashMap::new();
    if let Some(fields) = value.as_map() {
        for (key, item) in fields {
            map.insert(key.clone(), item.clone());
        }
    }
    map
}

fn list_values(value: Option<&Json>, field: &str) -> R<Vec<String>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    match value {
        Json::Null => Ok(Vec::new()),
        Json::String(text) if text.is_empty() => Ok(Vec::new()),
        Json::List(items) => {
            let mut result = Vec::new();
            for item in items {
                match item.as_str() {
                    Some(text) if !text.trim().is_empty() => result.push(text.trim().to_string()),
                    _ => {
                        return error(
                            format!("OpenClaw {field} must contain plain-text principals"),
                            65,
                        )
                    }
                }
            }
            Ok(result)
        }
        Json::String(text) => {
            let raw = text.trim();
            if raw.is_empty() {
                return Ok(Vec::new());
            }
            if raw.starts_with('[') && raw.ends_with(']') {
                let replaced = raw.replace('\'', "\"");
                if let Ok(loaded) = parse_json(&replaced) {
                    if loaded.as_list().is_some() {
                        return list_values(Some(&loaded), field);
                    }
                }
            }
            let stripped = raw.trim_matches(|ch| ch == '[' || ch == ']');
            let mut result = Vec::new();
            for item in stripped.split(',') {
                let value = scalar(item.trim());
                if !value.is_empty() {
                    result.push(value);
                }
            }
            Ok(result)
        }
        _ => error(format!("OpenClaw {field} must be plain-text principals"), 65),
    }
}

fn visibility_identities(meta: &HashMap<String, Json>, context: &str) -> R<(String, Vec<String>)> {
    let mut identities: Vec<(String, String)> = Vec::new();
    for key in ["brain_principal", "principal", "agent_id", "owner"] {
        let Some(value) = meta.get(key) else {
            continue;
        };
        if matches!(value, Json::Null) {
            continue;
        }
        if let Json::String(text) = value {
            if text.is_empty() {
                continue;
            }
            if text.trim().is_empty() {
                return error(
                    format!("OpenClaw {context} {key} must be a plain-text principal"),
                    65,
                );
            }
            identities.push((key.to_string(), text.trim().to_string()));
            continue;
        }
        return error(
            format!("OpenClaw {context} {key} must be a plain-text principal"),
            65,
        );
    }
    let unique: HashSet<String> = identities.iter().map(|(_, value)| value.clone()).collect();
    if unique.len() > 1 {
        return error(
            format!("OpenClaw {context} principal metadata is inconsistent"),
            65,
        );
    }
    let mut audience = Vec::new();
    for key in ["brain_audience", "brain_principals", "audience", "principals"] {
        if let Some(value) = meta.get(key) {
            audience.extend(list_values(Some(value), &format!("{context} {key}"))?);
        }
    }
    let identity = unique.into_iter().next().unwrap_or_default();
    Ok((identity, audience))
}

fn principal_matches_json(meta: &HashMap<String, Json>, principal: &str) -> R<bool> {
    let (identity, audience) = visibility_identities(meta, "record")?;
    if !identity.is_empty() {
        return Ok(identity == principal);
    }
    Ok(audience.iter().any(|item| item == principal))
}

fn has_visibility_metadata_json(meta: &HashMap<String, Json>) -> R<bool> {
    let (identity, audience) = visibility_identities(meta, "record")?;
    Ok(!identity.is_empty() || !audience.is_empty())
}

fn str_meta_to_json(meta: &HashMap<String, String>) -> HashMap<String, Json> {
    meta.iter()
        .map(|(key, value)| (key.clone(), Json::String(value.clone())))
        .collect()
}

fn visible_for_scope(meta: &HashMap<String, String>, scope: &str, principal: &str) -> R<bool> {
    if strip_quotes(meta.get("brain_share_scope").map(String::as_str).unwrap_or("")) == "this-owner" {
        let owner = meta
            .get("brain_share_owner")
            .map(|value| value.trim().trim_matches(|ch| ch == '"' || ch == '\'').to_string())
            .unwrap_or_default();
        return Ok(scope == "principal" && !owner.is_empty() && principal == owner);
    }
    let json_meta = str_meta_to_json(meta);
    if !has_visibility_metadata_json(&json_meta)? {
        return Ok(true);
    }
    Ok(scope == "principal" && principal_matches_json(&json_meta, principal)?)
}

fn resolve_review(root: &Path, reference: &str, indexes: &HashMap<String, String>) -> Option<String> {
    if reference.is_empty() {
        return None;
    }
    let mut candidate = reference.to_string();
    if !candidate.starts_with("review/") {
        candidate = format!("review/{candidate}");
    }
    if !candidate.ends_with(".md") {
        candidate.push_str(".md");
    }
    let path = root.join(&candidate);
    if safe_relative(&candidate) && path.is_file() && !is_symlink(&path) {
        return Some(candidate);
    }
    indexes.get(reference).cloned()
}

fn project_matches(meta: &HashMap<String, String>, project_id: &str) -> bool {
    match meta.get("brain_project_id") {
        Some(value) if !value.is_empty() => value == project_id,
        _ => true,
    }
}

fn source_sidecar(rel: &str) -> String {
    format!("{rel}.sha256")
}

fn validate_sidecar(content: &[u8], expected_hash: &str, source_rel: &str) -> R<()> {
    let text = text_for(content, &format!("{source_rel}.sha256"))?;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() != 1 {
        return error(format!("invalid custody sidecar: {source_rel}.sha256"), 65);
    }
    let fields: Vec<&str> = lines[0].split_whitespace().collect();
    let name = Path::new(source_rel)
        .file_name()
        .and_then(|item| item.to_str())
        .unwrap_or("");
    if fields.len() < 2 || fields[0].to_lowercase() != expected_hash || fields[fields.len() - 1] != name
    {
        return error(
            format!("custody sidecar hash/name mismatch: {source_rel}.sha256"),
            65,
        );
    }
    Ok(())
}

fn validate_read_only_policy(value: &Json, context: &str, require_all: bool) -> R<()> {
    for (key, expected) in [
        ("external_observation", true),
        ("canonical_write", false),
        ("reciprocal_write", false),
    ] {
        let Some(actual) = value.get(key) else {
            if require_all {
                return error(format!("{context} missing {key} policy flag"), 65);
            }
            continue;
        };
        match actual.as_bool() {
            Some(flag) if flag == expected => {}
            _ => return error(format!("{context} has invalid {key} policy flag"), 73),
        }
    }
    Ok(())
}

fn metadata_text(value: Option<&Json>, default: &str, field: &str) -> R<String> {
    let Some(value) = value else {
        return Ok(default.to_string());
    };
    if matches!(value, Json::Null) {
        return Ok(default.to_string());
    }
    if let Json::String(text) = value {
        if text.is_empty() {
            return Ok(default.to_string());
        }
        if text.contains('\0')
            || text
                .chars()
                .any(|ch| (ch as u32) < 32 && ch != '\t' && ch != '\n' && ch != '\r')
        {
            return error(format!("OpenClaw {field} metadata must be plain text"), 65);
        }
        if text.len() > MAX_FILE_BYTES {
            return error(format!("OpenClaw {field} metadata exceeds 10 MiB bound"), 65);
        }
        if secret_search(text) {
            return error("OpenClaw metadata is protected", 65);
        }
        return Ok(text.clone());
    }
    error(format!("OpenClaw {field} metadata must be plain text"), 65)
}

struct CollectResult {
    manifest: Json,
    payload: BTreeMap<String, Vec<u8>>,
}

fn collect_replication(
    project_dir: &Path,
    project_id: &str,
    scope: &str,
    principal: &str,
    review_ref: &str,
) -> R<CollectResult> {
    if !valid_project_id(project_id) {
        return error(format!("invalid project id: {project_id}"), 64);
    }
    if scope != "project" && scope != "principal" {
        return error(format!("invalid replication scope: {scope}"), 64);
    }
    if scope == "principal" && (principal.is_empty() || review_ref.is_empty()) {
        return error("principal replication requires --principal ID and --review REF", 64);
    }
    let project_dir = resolve_path(project_dir);
    if !project_dir.is_dir() {
        return error(
            format!("project directory is missing: {}", project_dir.display()),
            66,
        );
    }
    let indexes = index_records(&project_dir)?;
    let mut selected: HashSet<String> = HashSet::new();
    let mut excluded: Vec<(String, String)> = Vec::new();
    let mut warnings: HashSet<String> = HashSet::new();
    let candidate_paths: Vec<String> = iter_markdown(&project_dir, "okf")?
        .into_iter()
        .map(|(rel, _)| rel)
        .filter(|rel| {
            rel != "okf/index.md" && rel != "okf/log.md" && !rel.starts_with("okf/retractions/")
        })
        .collect();

    let resolved_review = if review_ref.is_empty() {
        None
    } else {
        resolve_review(&project_dir, review_ref, &indexes)
    };
    if !review_ref.is_empty() && resolved_review.is_none() {
        return error(
            format!("replication review reference is missing: {review_ref}"),
            66,
        );
    }
    if scope == "principal" {
        let review_name = resolved_review.clone().unwrap_or_else(|| "review".into());
        let review_data = read_bounded(&project_dir.join(&review_name))?;
        let review_meta = frontmatter(&review_data, &review_name)?;
        if !project_matches(&review_meta, project_id) {
            return error("replication review belongs to another project", 73);
        }
        if review_meta.get("brain_principal").map(String::as_str).unwrap_or("") != principal {
            return error(
                format!("replication review is not bound to principal: {principal}"),
                73,
            );
        }
        if protected(&review_meta, &review_data, &review_name).is_some() {
            return error("replication review is protected or secret", 65);
        }
    } else if let Some(review_name) = &resolved_review {
        let review_data = read_bounded(&project_dir.join(review_name))?;
        let review_meta = frontmatter(&review_data, review_name)?;
        if !project_matches(&review_meta, project_id) {
            return error("replication review belongs to another project", 73);
        }
        if !visible_for_scope(&review_meta, scope, principal)? {
            return error("replication review is outside the requested scope", 73);
        }
    }

    for rel in &candidate_paths {
        let data = read_bounded(&project_dir.join(rel))?;
        let meta = frontmatter(&data, rel)?;
        if !project_matches(&meta, project_id) {
            excluded.push((rel.clone(), "project-mismatch".into()));
            continue;
        }
        if let Some(reason) = protected(&meta, &data, rel) {
            excluded.push((rel.clone(), reason));
            continue;
        }
        if !visible_for_scope(&meta, scope, principal)? {
            excluded.push((rel.clone(), "visibility-scope".into()));
            continue;
        }
        selected.insert(rel.clone());
    }

    if let Some(review_name) = &resolved_review {
        selected.insert(review_name.clone());
    }

    let mut queue: Vec<String> = selected.iter().cloned().collect();
    queue.sort();
    let mut visited: HashSet<String> = HashSet::new();
    while !queue.is_empty() {
        let current = queue.remove(0);
        if visited.contains(&current) {
            continue;
        }
        visited.insert(current.clone());
        let path = project_dir.join(&current);
        if !path.is_file() {
            warnings.insert(format!("missing-reference:{current}"));
            continue;
        }
        let data = read_bounded(&path)?;
        let meta = frontmatter(&data, &current)?;
        if !project_matches(&meta, project_id) {
            selected.remove(&current);
            excluded.push((current.clone(), "project-mismatch".into()));
            warnings.insert("project-reference-excluded".into());
            continue;
        }
        if let Some(reason) = protected(&meta, &data, &current) {
            if selected.contains(&current) {
                selected.remove(&current);
                excluded.push((current.clone(), reason));
            }
            warnings.insert(format!("protected-reference:{current}"));
            continue;
        }
        if !visible_for_scope(&meta, scope, principal)?
            && resolved_review.as_deref() != Some(current.as_str())
        {
            warnings.insert(format!("principal-reference-excluded:{current}"));
            selected.remove(&current);
            continue;
        }
        for reference in references_from(&current, &data)? {
            let Some(resolved) = path_from_reference(&reference, &indexes, &project_dir) else {
                warnings.insert(format!("missing-reference:{reference}"));
                continue;
            };
            if !visited.contains(&resolved) && !selected.contains(&resolved) {
                if resolved.starts_with("okf/")
                    || resolved.starts_with("episodes/")
                    || resolved.starts_with("review/")
                    || resolved.starts_with("sources/")
                {
                    let target_data = read_bounded(&project_dir.join(&resolved))?;
                    let target_meta = frontmatter(&target_data, &resolved)?;
                    if !project_matches(&target_meta, project_id) {
                        excluded.push((resolved.clone(), "project-mismatch".into()));
                        warnings.insert("project-reference-excluded".into());
                        continue;
                    }
                    if resolved.starts_with("okf/retractions/") {
                        let target_ref = target_meta
                            .get("brain_retracts")
                            .cloned()
                            .unwrap_or_default();
                        let target_path = path_from_reference(&target_ref, &indexes, &project_dir);
                        let applies = !target_ref.is_empty()
                            && (target_path
                                .as_ref()
                                .map(|item| selected.contains(item))
                                .unwrap_or(false)
                                || selected.contains(&target_ref));
                        if !applies {
                            excluded.push((resolved.clone(), "unrelated-retraction".into()));
                            warnings.insert("unrelated-retraction".into());
                            continue;
                        }
                    }
                    if !visible_for_scope(&target_meta, scope, principal)? {
                        warnings.insert(format!("principal-reference-excluded:{resolved}"));
                        continue;
                    }
                }
                selected.insert(resolved.clone());
                queue.push(resolved);
            }
        }
    }

    for (rel, path) in iter_markdown(&project_dir, "okf/retractions")? {
        let data = read_bounded(&path)?;
        let meta = frontmatter(&data, &rel)?;
        if !project_matches(&meta, project_id) {
            excluded.push((rel, "project-mismatch".into()));
            continue;
        }
        let reason = protected(&meta, &data, &rel);
        let target = meta.get("brain_retracts").cloned().unwrap_or_default();
        if let Some(reason) = reason {
            excluded.push((rel, reason));
        } else if !visible_for_scope(&meta, scope, principal)? {
            excluded.push((rel, "visibility-scope".into()));
        } else {
            let target_path = if target.is_empty() {
                None
            } else {
                path_from_reference(&target, &indexes, &project_dir)
            };
            if !target.is_empty()
                && (selected.contains(&target)
                    || target_path
                        .as_ref()
                        .map(|item| selected.contains(item))
                        .unwrap_or(false))
            {
                selected.insert(rel);
            } else {
                excluded.push((rel, "unrelated-retraction".into()));
            }
        }
    }

    let mut payload: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut entry_meta: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut selected_sorted: Vec<String> = selected.iter().cloned().collect();
    selected_sorted.sort();
    for rel in selected_sorted {
        let path = project_dir.join(&rel);
        if !path.is_file() || is_symlink(&path) {
            warnings.insert(format!("missing-reference:{rel}"));
            continue;
        }
        let data = read_bounded(&path)?;
        let meta = frontmatter(&data, &rel)?;
        if let Some(reason) = protected(&meta, &data, &rel) {
            excluded.push((rel, reason));
            continue;
        }
        if !visible_for_scope(&meta, scope, principal)? {
            excluded.push((rel, "visibility-scope".into()));
            continue;
        }
        payload.insert(rel.clone(), data);
        let kind = if rel.starts_with("okf/") {
            if rel.contains("/retractions/") {
                "tombstone"
            } else {
                "canonical"
            }
        } else if rel.starts_with("episodes/") {
            "episode"
        } else if rel.starts_with("review/") {
            "review"
        } else {
            "custody"
        };
        let mut item = HashMap::new();
        item.insert("kind".into(), kind.into());
        item.insert("sensitivity".into(), sensitivity(&meta));
        entry_meta.insert(rel, item);
    }

    let source_refs: Vec<String> = payload
        .keys()
        .filter(|rel| rel.starts_with("sources/") && rel.ends_with(".md"))
        .cloned()
        .collect();
    for source_rel in source_refs {
        let source_hash = sha256_bytes(payload.get(&source_rel).unwrap());
        let side_rel = source_sidecar(&source_rel);
        let side_path = project_dir.join(&side_rel);
        if !side_path.is_file() || is_symlink(&side_path) {
            warnings.insert(format!("missing-sidecar:{source_rel}"));
            payload.remove(&source_rel);
            entry_meta.remove(&source_rel);
            continue;
        }
        let side_data = read_bounded(&side_path)?;
        validate_sidecar(&side_data, &source_hash, &source_rel)?;
        payload.insert(side_rel.clone(), side_data);
        let mut side_meta = HashMap::new();
        side_meta.insert("kind".into(), "custody-sidecar".into());
        side_meta.insert("sensitivity".into(), "internal".into());
        side_meta.insert("parent".into(), source_rel.clone());
        entry_meta.insert(side_rel.clone(), side_meta);
        if let Some(item) = entry_meta.get_mut(&source_rel) {
            item.insert("sidecar".into(), side_rel);
        }
    }

    let mut entries = Vec::new();
    for (rel, data) in &payload {
        let meta = entry_meta.get(rel).cloned().unwrap_or_default();
        let mut fields = vec![
            ("path".into(), Json::String(rel.clone())),
            ("sha256".into(), Json::String(sha256_bytes(data))),
            ("bytes".into(), Json::Int(data.len() as i64)),
            (
                "kind".into(),
                Json::String(meta.get("kind").cloned().unwrap_or_default()),
            ),
            (
                "sensitivity".into(),
                Json::String(
                    meta.get("sensitivity")
                        .cloned()
                        .unwrap_or_else(|| "internal".into()),
                ),
            ),
        ];
        if let Some(sidecar) = meta.get("sidecar") {
            fields.push(("sidecar".into(), Json::String(sidecar.clone())));
        }
        if let Some(parent) = meta.get("parent") {
            fields.push(("parent".into(), Json::String(parent.clone())));
        }
        entries.push(Json::Map(fields));
    }

    let mut unique_reasons: BTreeSet<String> = BTreeSet::new();
    for (_, reason) in &excluded {
        unique_reasons.insert(reason.clone());
    }
    let unique_excluded: Vec<Json> = unique_reasons
        .into_iter()
        .map(|reason| {
            Json::Map(vec![
                ("path".into(), Json::String("<redacted>".into())),
                ("reason".into(), Json::String(reason)),
            ])
        })
        .collect();
    let warning_prefixes = [
        "missing-reference",
        "missing-sidecar",
        "protected-reference",
        "principal-reference-excluded",
    ];
    let mut safe_warnings: BTreeSet<String> = BTreeSet::new();
    for warning in warnings {
        let keep = warning_prefixes
            .iter()
            .any(|prefix| warning.starts_with(prefix));
        if keep {
            safe_warnings.insert(warning.split(':').next().unwrap_or(&warning).to_string());
        } else {
            safe_warnings.insert(warning);
        }
    }

    let review_hash = match &resolved_review {
        Some(name) if payload.contains_key(name) => {
            Json::String(sha256_bytes(payload.get(name).unwrap()))
        }
        _ => Json::Null,
    };
    let manifest = Json::Map(vec![
        ("format".into(), Json::String(REPLICATION_FORMAT.into())),
        ("manifest_version".into(), Json::Int(1)),
        ("schema_version".into(), Json::Int(SCHEMA_VERSION)),
        ("okf_version".into(), Json::String(OKF_VERSION.into())),
        ("project_id".into(), Json::String(project_id.into())),
        ("scope".into(), Json::String(scope.into())),
        (
            "principal".into(),
            if scope == "principal" {
                Json::String(principal.into())
            } else {
                Json::Null
            },
        ),
        (
            "review_ref".into(),
            resolved_review
                .clone()
                .map(Json::String)
                .unwrap_or(Json::Null),
        ),
        ("review_hash_sha256".into(), review_hash),
        ("referenced_custody_only".into(), Json::Bool(true)),
        ("external_observation".into(), Json::Bool(true)),
        ("canonical_write".into(), Json::Bool(false)),
        ("reciprocal_write".into(), Json::Bool(false)),
        ("entries".into(), Json::List(entries)),
        ("excluded".into(), Json::List(unique_excluded)),
        (
            "warnings".into(),
            Json::List(safe_warnings.into_iter().map(Json::String).collect()),
        ),
    ]);
    Ok(CollectResult { manifest, payload })
}

fn tar_checksum(header: &[u8; 512]) -> u32 {
    header
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if (148..156).contains(&index) {
                32
            } else {
                *byte as u32
            }
        })
        .sum()
}

fn write_octal(buf: &mut [u8], value: u64) {
    let text = format!("{value:0width$o}", width = buf.len() - 1);
    let bytes = text.as_bytes();
    let start = buf.len() - 1 - bytes.len();
    for slot in buf.iter_mut() {
        *slot = b'0';
    }
    buf[start..start + bytes.len()].copy_from_slice(bytes);
    buf[buf.len() - 1] = 0;
}

fn tar_header(name: &str, size: usize, typeflag: u8) -> [u8; 512] {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    let copy = name_bytes.len().min(100);
    header[..copy].copy_from_slice(&name_bytes[..copy]);
    write_octal(&mut header[100..108], 0o644);
    write_octal(&mut header[108..116], 0);
    write_octal(&mut header[116..124], 0);
    let size_text = format!("{size:011o}");
    header[124..135].copy_from_slice(size_text.as_bytes());
    header[135] = 0;
    header[136..147].copy_from_slice(b"00000000000");
    header[147] = 0;
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum = tar_checksum(&header);
    let chk = format!("{sum:06o}");
    header[148..154].copy_from_slice(chk.as_bytes());
    header[154] = 0;
    header[155] = b' ';
    header
}

fn pax_record(key: &str, value: &str) -> Vec<u8> {
    let body = format!(" {key}={value}\n");
    let mut length = body.len() + 1;
    loop {
        let text = format!("{length}{body}");
        if text.len() == length {
            return text.into_bytes();
        }
        length = text.len();
    }
}

fn append_tar_member(out: &mut Vec<u8>, name: &str, data: &[u8]) {
    if name.len() > 100 {
        let record = pax_record("path", name);
        let header_name = "././@PaxHeader";
        out.extend_from_slice(&tar_header(header_name, record.len(), b'x'));
        out.extend_from_slice(&record);
        let pad = (512 - (record.len() % 512)) % 512;
        out.extend(std::iter::repeat(0).take(pad));
    }
    out.extend_from_slice(&tar_header(name, data.len(), b'0'));
    out.extend_from_slice(data);
    let pad = (512 - (data.len() % 512)) % 512;
    out.extend(std::iter::repeat(0).take(pad));
}

fn build_tar(manifest_bytes: &[u8], payload: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut tar = Vec::new();
    append_tar_member(&mut tar, "manifest.json", manifest_bytes);
    for (name, data) in payload {
        append_tar_member(&mut tar, name, data);
    }
    tar.extend(std::iter::repeat(0).take(1024));
    while tar.len() % 10240 != 0 {
        tar.extend(std::iter::repeat(0).take(512));
    }
    tar
}

fn gzip_compress(data: &[u8]) -> R<Vec<u8>> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|item| item.as_nanos())
        .unwrap_or(0);
    let tar_path = env::temp_dir().join(format!(
        "memthena-replication-{}-{nanos}.tar",
        std::process::id()
    ));
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tar_path)
            .map_err(|e| Fail::Io(e.to_string()))?;
        if let Err(err) = file.write_all(data) {
            let _ = fs::remove_file(&tar_path);
            return Err(Fail::Io(err.to_string()));
        }
    }
    if let Err(err) = fs::set_permissions(&tar_path, {
        use std::os::unix::fs::PermissionsExt;
        fs::Permissions::from_mode(0o600)
    }) {
        let _ = fs::remove_file(&tar_path);
        return Err(Fail::Io(err.to_string()));
    }
    let output = Command::new("gzip")
        .args(["-n", "-9", "-c", "--", &tar_path.to_string_lossy()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let _ = fs::remove_file(&tar_path);
    let output = output.map_err(|e| Fail::Io(e.to_string()))?;
    if !output.status.success() {
        return Err(Fail::Io(String::from_utf8_lossy(&output.stderr).into_owned()));
    }
    Ok(output.stdout)
}

fn gzip_decompress_file(path: &Path) -> R<Vec<u8>> {
    let output = Command::new("gzip")
        .args(["-dc", "--", &path.to_string_lossy()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| Fail::lane("invalid replication tar archive", 65))?;
    if !output.status.success() {
        return error("invalid replication tar archive", 65);
    }
    Ok(output.stdout)
}

fn parse_octal(field: &[u8]) -> Option<u64> {
    if !field.is_empty() && field[0] & 0x80 != 0 {
        let mut value = 0u64;
        for (index, byte) in field.iter().enumerate() {
            let bits = if index == 0 { byte & 0x7f } else { *byte };
            value = (value << 8) | bits as u64;
        }
        return Some(value);
    }
    let text = String::from_utf8_lossy(field);
    let trimmed = text.trim_matches(|ch| ch == '\0' || ch == ' ');
    if trimmed.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(trimmed, 8).ok()
}

fn header_str(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn parse_pax(data: &[u8]) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    let mut index = 0;
    while index < data.len() {
        let rest = &data[index..];
        let Some(space) = rest.iter().position(|b| *b == b' ') else {
            break;
        };
        let Ok(length) = std::str::from_utf8(&rest[..space])
            .ok()
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or(())
        else {
            break;
        };
        let Some(end) = index.checked_add(length) else {
            break;
        };
        if length == 0 || end > data.len() {
            break;
        }
        let record = &data[index..end];
        if let Some(eq) = record.iter().position(|b| *b == b'=') {
            let key = String::from_utf8_lossy(&record[space + 1..eq]).into_owned();
            let mut value = &record[eq + 1..];
            if value.last() == Some(&b'\n') {
                value = &value[..value.len() - 1];
            }
            headers.insert(key, String::from_utf8_lossy(value).into_owned());
        }
        index += length;
    }
    headers
}

struct TarMember {
    name: String,
    data: Vec<u8>,
    regular: bool,
}

fn read_tar_members(tar: &[u8]) -> R<Vec<TarMember>> {
    let mut members = Vec::new();
    let mut offset = 0;
    let mut pending_pax: HashMap<String, String> = HashMap::new();
    let mut global_pax: HashMap<String, String> = HashMap::new();
    let mut long_name: Option<String> = None;
    while offset + 512 <= tar.len() {
        let block = &tar[offset..offset + 512];
        if block.iter().all(|b| *b == 0) {
            break;
        }
        let mut header = [0u8; 512];
        header.copy_from_slice(block);
        let stored = parse_octal(&header[148..156]).unwrap_or(0) as u32;
        if tar_checksum(&header) != stored {
            return error("invalid replication tar archive", 65);
        }
        let size = parse_octal(&header[124..136]).unwrap_or(0) as usize;
        let typeflag = header[156];
        let mut name = header_str(&header[0..100]);
        let prefix = header_str(&header[345..500]);
        if !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        offset += 512;
        if offset + size > tar.len() {
            return error("invalid replication tar archive", 65);
        }
        let data = tar[offset..offset + size].to_vec();
        let pad = (512 - (size % 512)) % 512;
        offset += size + pad;
        match typeflag {
            b'x' => {
                pending_pax = parse_pax(&data);
                continue;
            }
            b'g' => {
                global_pax.extend(parse_pax(&data));
                continue;
            }
            b'L' => {
                let text = String::from_utf8_lossy(&data);
                long_name = Some(text.trim_end_matches('\0').to_string());
                continue;
            }
            b'K' => continue,
            _ => {}
        }
        if let Some(path) = pending_pax
            .get("path")
            .cloned()
            .or_else(|| global_pax.get("path").cloned())
        {
            name = path;
        }
        if let Some(value) = long_name.take() {
            name = value;
        }
        let size = pending_pax
            .get("size")
            .and_then(|text| text.parse::<usize>().ok())
            .unwrap_or(size);
        pending_pax.clear();
        let regular = matches!(typeflag, b'0' | 0 | b'7');
        let link = matches!(typeflag, b'1' | b'2');
        members.push(TarMember {
            name,
            data: if size <= data.len() {
                data[..size].to_vec()
            } else {
                data
            },
            regular: regular && !link,
        });
    }
    Ok(members)
}

fn write_archive(
    output: &Path,
    manifest: &Json,
    payload: &BTreeMap<String, Vec<u8>>,
) -> R<(PathBuf, Vec<u8>)> {
    let output = resolve_path(output);
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| Fail::Io(e.to_string()))?;
    }
    let manifest_bytes = canonical_json(manifest);
    let tar = build_tar(&manifest_bytes, payload);
    let gz = gzip_compress(&tar)?;
    let pid = std::process::id();
    let temporary = output.with_file_name(format!(
        ".{}.tmp.{pid}",
        output
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("archive")
    ));
    let write_result = (|| -> R<()> {
        fs::write(&temporary, &gz).map_err(|e| Fail::Io(e.to_string()))?;
        fs::rename(&temporary, &output).map_err(|e| Fail::Io(e.to_string()))?;
        Ok(())
    })();
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    write_result?;
    let manifest_sidecar = output.with_file_name(format!(
        "{}.manifest.json",
        output
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("archive")
    ));
    fs::write(&manifest_sidecar, &manifest_bytes).map_err(|e| Fail::Io(e.to_string()))?;
    let hash_sidecar = output.with_file_name(format!(
        "{}.sha256",
        output
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("archive")
    ));
    let digest = sha256_file(&output)?;
    let name = output
        .file_name()
        .and_then(|item| item.to_str())
        .unwrap_or("archive");
    fs::write(&hash_sidecar, format!("{digest}  {name}\n")).map_err(|e| Fail::Io(e.to_string()))?;
    Ok((output, manifest_bytes))
}

fn py_repr_str(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_repr_list(items: &[String]) -> String {
    let inner = items
        .iter()
        .map(|item| py_repr_str(item))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

fn validate_manifest(manifest: &Json) -> R<Vec<Json>> {
    if manifest.as_map().is_none() {
        return error("replication manifest is not an object", 65);
    }
    for key in [
        "format",
        "manifest_version",
        "schema_version",
        "okf_version",
        "project_id",
        "scope",
        "referenced_custody_only",
        "external_observation",
        "canonical_write",
        "reciprocal_write",
        "entries",
    ] {
        if manifest.get(key).is_none() {
            return error(format!("replication manifest missing {key}"), 65);
        }
    }
    if manifest.get("format").and_then(Json::as_str) != Some(REPLICATION_FORMAT)
        || manifest.get("manifest_version").and_then(Json::as_int) != Some(1)
    {
        return error("unsupported replication manifest format", 65);
    }
    if manifest.get("schema_version").and_then(Json::as_int) != Some(SCHEMA_VERSION) {
        return error("replication schema/OKF version mismatch", 65);
    }
    let manifest_okf = manifest.get("okf_version");
    let okf_text = manifest_okf.and_then(Json::as_str);
    if !okf_text
        .map(|value| SUPPORTED_OKF_VERSIONS.contains(&value))
        .unwrap_or(false)
    {
        let shown = match manifest_okf {
            Some(Json::String(text)) => format!("'{text}'"),
            Some(Json::Null) | None => "None".into(),
            Some(other) => json_str_fallback(other),
        };
        return error(
            format!(
                "replication schema/OKF version mismatch: got okf_version={shown}, supported={}",
                SUPPORTED_OKF_VERSIONS.join(",")
            ),
            65,
        );
    }
    if okf_text != Some(OKF_VERSION) {
        eprintln!(
            "memthena: replication mixed OKF version: manifest={} local={OKF_VERSION} (accepted via v0.2 fallback)",
            okf_text.unwrap_or("")
        );
    }
    validate_read_only_policy(manifest, "replication manifest", true)?;
    if manifest.get("referenced_custody_only").and_then(Json::as_bool) != Some(true) {
        return error(
            "replication manifest has invalid referenced_custody_only policy flag",
            73,
        );
    }
    let project_id = manifest.get("project_id").and_then(Json::as_str).unwrap_or("");
    if manifest.get("project_id").and_then(Json::as_str).is_none() || !valid_project_id(project_id) {
        return error("invalid replication project id", 65);
    }
    let scope = match manifest.get("scope").and_then(Json::as_str) {
        Some(value) if value == "project" || value == "principal" => value,
        _ => return error("invalid replication scope", 65),
    };
    let principal = manifest.get("principal");
    if scope == "principal" {
        match principal.and_then(Json::as_str) {
            Some(value) if !value.is_empty() => {}
            _ => return error("principal replication manifest lacks exact principal", 73),
        }
    }
    if scope == "project" {
        match principal {
            None | Some(Json::Null) => {}
            Some(Json::String(text)) if text.is_empty() => {}
            _ => return error("project replication manifest has an unexpected principal", 73),
        }
    }
    let review_ref = manifest.get("review_ref");
    let review_hash = manifest.get("review_hash_sha256");
    if !matches!(review_ref, None | Some(Json::Null)) {
        let Some(reference) = review_ref.and_then(Json::as_str) else {
            return error("replication manifest has invalid review binding", 73);
        };
        if !safe_relative(reference) || !reference.starts_with("review/") || !reference.ends_with(".md")
        {
            return error("replication manifest has invalid review binding", 73);
        }
        match review_hash.and_then(Json::as_str) {
            Some(digest) if hex64_re().is_match(digest) => {}
            _ => return error("replication manifest lacks exact review hash", 73),
        }
    } else if !matches!(review_hash, None | Some(Json::Null)) {
        return error("replication manifest has an orphan review hash", 73);
    }
    if scope == "principal" && matches!(review_ref, None | Some(Json::Null)) {
        return error("principal replication manifest lacks exact review binding", 73);
    }
    let Some(entries) = manifest.get("entries").and_then(Json::as_list) else {
        return error("replication entries are not a list", 65);
    };
    let mut seen = HashSet::new();
    let mut normal = Vec::new();
    for item in entries {
        if item.as_map().is_none() {
            return error("replication entry is not an object", 65);
        }
        let path = item.get("path").and_then(Json::as_str).unwrap_or("");
        let path_ok = item.get("path").and_then(Json::as_str).is_some()
            && safe_archive_path(path)
            && !seen.contains(path);
        if !path_ok {
            let shown = match item.get("path") {
                Some(Json::String(text)) => text.clone(),
                Some(other) => json_str_fallback(other),
                None => "None".into(),
            };
            return error(format!("invalid or duplicate replication path: {shown}"), 65);
        }
        let digest = item.get("sha256").and_then(Json::as_str).unwrap_or("");
        if item.get("sha256").and_then(Json::as_str).is_none() || !hex64_re().is_match(digest) {
            return error(format!("invalid replication hash: {path}"), 65);
        }
        let size_ok = match item.get("bytes").and_then(Json::as_int) {
            Some(size) if size >= 0 && size as usize <= MAX_FILE_BYTES => true,
            _ => false,
        };
        if !size_ok {
            return error(format!("invalid replication byte count: {path}"), 65);
        }
        let kind = item.get("kind").and_then(Json::as_str).unwrap_or("");
        if item.get("kind").and_then(Json::as_str).is_none()
            || !matches!(
                kind,
                "canonical" | "episode" | "review" | "tombstone" | "custody" | "custody-sidecar"
            )
        {
            return error(format!("invalid replication entry kind: {path}"), 65);
        }
        seen.insert(path.to_string());
        normal.push(item.clone());
    }
    let paths: Vec<String> = normal
        .iter()
        .map(|item| item.get("path").and_then(Json::as_str).unwrap_or("").to_string())
        .collect();
    let mut sorted = paths.clone();
    sorted.sort();
    if paths != sorted {
        return error("replication entries are not deterministically ordered", 65);
    }
    Ok(normal)
}

fn archive_kind_for_path(path: &str) -> Option<&'static str> {
    if path.starts_with("okf/retractions/") {
        Some("tombstone")
    } else if path.starts_with("okf/") {
        Some("canonical")
    } else if path.starts_with("episodes/") {
        Some("episode")
    } else if path.starts_with("review/") {
        Some("review")
    } else if path.starts_with("sources/") && path.ends_with(".md.sha256") {
        Some("custody-sidecar")
    } else if path.starts_with("sources/") && path.ends_with(".md") {
        Some("custody")
    } else {
        None
    }
}

fn validate_archive_scope(manifest: &Json, entries: &[Json], raw: &HashMap<String, Vec<u8>>) -> R<()> {
    let project_id = manifest
        .get("project_id")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    let scope = manifest
        .get("scope")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    let principal = manifest
        .get("principal")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    let mut by_path: HashMap<String, &Json> = HashMap::new();
    for item in entries {
        if let Some(path) = item.get("path").and_then(Json::as_str) {
            by_path.insert(path.to_string(), item);
        }
    }
    for item in entries {
        let path = item.get("path").and_then(Json::as_str).unwrap_or("");
        let expected_kind = archive_kind_for_path(path);
        if expected_kind != item.get("kind").and_then(Json::as_str) {
            return error(
                format!("replication entry kind does not match path: {path}"),
                65,
            );
        }
        if let Some(sensitivity_value) = item.get("sensitivity") {
            if !matches!(sensitivity_value, Json::Null) && sensitivity_value.as_str().is_none() {
                return error(
                    format!("replication entry sensitivity is not text: {path}"),
                    65,
                );
            }
        }
        if item.get("kind").and_then(Json::as_str) == Some("custody-sidecar") {
            let parent = item.get("parent").and_then(Json::as_str);
            let parent_ok = parent
                .and_then(|name| by_path.get(name).copied())
                .and_then(|parent_item| parent_item.get("kind").and_then(Json::as_str))
                == Some("custody");
            if !parent_ok {
                return error(format!("custody sidecar parent is invalid: {path}"), 65);
            }
            let parent = parent.unwrap();
            if !parent.starts_with("sources/") || !parent.ends_with(".md") {
                return error(
                    format!("custody sidecar parent is not source custody: {path}"),
                    65,
                );
            }
            if item.get("sensitivity").and_then(Json::as_str) != Some("internal") {
                return error(format!("custody sidecar sensitivity is invalid: {path}"), 65);
            }
            continue;
        }
        let data = raw.get(path).cloned().unwrap_or_default();
        let meta = if path.ends_with(".md") {
            frontmatter(&data, path)?
        } else {
            HashMap::new()
        };
        if !project_matches(&meta, &project_id) {
            return error(
                format!("replication payload belongs to another project: {path}"),
                73,
            );
        }
        if !visible_for_scope(&meta, &scope, &principal)? {
            return error(
                format!("replication payload is outside manifest scope: {path}"),
                73,
            );
        }
        if item.get("sensitivity").and_then(Json::as_str) != Some(sensitivity(&meta).as_str()) {
            return error(format!("replication entry sensitivity mismatch: {path}"), 73);
        }
    }
    for item in entries {
        if item.get("kind").and_then(Json::as_str) == Some("custody") {
            let sidecar = item.get("sidecar").and_then(Json::as_str);
            let ok = sidecar
                .and_then(|name| by_path.get(name).copied())
                .and_then(|side| side.get("kind").and_then(Json::as_str))
                == Some("custody-sidecar");
            if !ok {
                return error(
                    format!(
                        "custody sidecar is missing: {}",
                        item.get("path").and_then(Json::as_str).unwrap_or("")
                    ),
                    65,
                );
            }
            let sidecar = sidecar.unwrap();
            if by_path
                .get(sidecar)
                .and_then(|side| side.get("parent").and_then(Json::as_str))
                != item.get("path").and_then(Json::as_str)
            {
                return error(
                    format!(
                        "custody sidecar parent mismatch: {}",
                        item.get("path").and_then(Json::as_str).unwrap_or("")
                    ),
                    73,
                );
            }
        }
    }
    if let Some(review_ref) = manifest.get("review_ref").and_then(Json::as_str) {
        let review_item = by_path.get(review_ref);
        if review_item
            .and_then(|item| item.get("kind").and_then(Json::as_str))
            != Some("review")
        {
            return error(
                format!("replication review entry is missing: {review_ref}"),
                73,
            );
        }
        let data = raw.get(review_ref).cloned().unwrap_or_default();
        if Some(sha256_bytes(&data).as_str())
            != manifest.get("review_hash_sha256").and_then(Json::as_str)
        {
            return error(format!("replication review hash mismatch: {review_ref}"), 73);
        }
    }
    Ok(())
}

fn validate_archive_sidecar(archive_path: &Path) -> R<()> {
    let sidecar = archive_path.with_file_name(format!(
        "{}.sha256",
        archive_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("archive")
    ));
    if !sidecar.is_file() || is_symlink(&sidecar) {
        return error(
            format!(
                "replication archive custody sidecar is missing: {}",
                sidecar.display()
            ),
            65,
        );
    }
    let name = archive_path
        .file_name()
        .and_then(|item| item.to_str())
        .unwrap_or("archive");
    validate_sidecar(&read_bounded(&sidecar)?, &sha256_file(archive_path)?, name)
}

fn validate_stage_tree(output: &Path, expected_paths: &HashSet<String>, context: &str) -> R<()> {
    let allowed: HashSet<&str> = ["manifest.json", "stage.json", "observations"]
        .into_iter()
        .collect();
    let children = match fs::read_dir(output) {
        Ok(entries) => entries,
        Err(_) => {
            return error(
                format!("{context} output cannot be listed: {}", output.display()),
                73,
            )
        }
    };
    let mut names = HashSet::new();
    for child in children.flatten() {
        names.insert(child.file_name().to_string_lossy().into_owned());
    }
    let allowed_owned: HashSet<String> = allowed.iter().map(|item| item.to_string()).collect();
    if names != allowed_owned {
        return error(
            format!(
                "{context} output contains unmanifested artefacts: {}",
                output.display()
            ),
            73,
        );
    }
    for name in ["manifest.json", "stage.json"] {
        let path = output.join(name);
        if is_symlink(&path) || !path.is_file() {
            return error(format!("{context} metadata is not a regular file: {name}"), 73);
        }
    }
    let observations = output.join("observations");
    if is_symlink(&observations) || !observations.is_dir() {
        return error(format!("{context} observations directory is invalid"), 73);
    }
    let mut actual = HashSet::new();
    collect_stage_files(context, &observations, &observations, &mut actual)?;
    if actual != *expected_paths {
        let mut extra: Vec<String> = actual.difference(expected_paths).cloned().collect();
        extra.sort();
        let mut missing: Vec<String> = expected_paths.difference(&actual).cloned().collect();
        missing.sort();
        return error(
            format!(
                "{context} observation tree conflict extra={} missing={}",
                py_repr_list(&extra),
                py_repr_list(&missing)
            ),
            73,
        );
    }
    Ok(())
}

fn collect_stage_files(
    context: &str,
    root: &Path,
    dir: &Path,
    actual: &mut HashSet<String>,
) -> R<()> {
    let entries = fs::read_dir(dir).map_err(|_| {
        Fail::lane(
            format!("{context} observations directory is invalid"),
            73,
        )
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if is_symlink(&path) {
            return error(format!("{context} contains a symlink: {}", path.display()), 73);
        }
        if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map(|item| item.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if !safe_relative(&rel) {
                return error(format!("{context} contains an unsafe path: {rel}"), 73);
            }
            actual.insert(rel);
        } else if path.is_dir() {
            collect_stage_files(context, root, &path, actual)?;
        } else {
            return error(
                format!(
                    "{context} contains a non-regular observation: {}",
                    path.display()
                ),
                73,
            );
        }
    }
    Ok(())
}

fn validate_stage_metadata(path: &Path, expected: &Json, context: &str) -> R<Json> {
    if !path.is_file() || is_symlink(path) {
        return error(format!("{context} metadata is missing"), 73);
    }
    let data = read_bounded(path)?;
    let text = match std::str::from_utf8(&data) {
        Ok(text) => text,
        Err(_) => return error(format!("{context} metadata is not valid JSON"), 73),
    };
    let value = match parse_json(text) {
        Ok(value) => value,
        Err(_) => return error(format!("{context} metadata is not valid JSON"), 73),
    };
    if value.as_map().is_none() || canonical_json(&value) != data {
        return error(format!("{context} metadata is not deterministic JSON"), 73);
    }
    if let Some(fields) = expected.as_map() {
        for (key, expected_value) in fields {
            let actual = value.get(key).cloned().unwrap_or(Json::Null);
            if !actual.py_eq(expected_value) {
                return error(format!("{context} metadata has invalid {key}"), 73);
            }
        }
    }
    validate_read_only_policy(&value, context, true)?;
    Ok(value)
}

struct ArchiveRead {
    manifest: Json,
    raw: HashMap<String, Vec<u8>>,
    manifest_bytes: Vec<u8>,
}

fn read_archive(archive_path: &Path) -> R<ArchiveRead> {
    if !archive_path.is_file() || is_symlink(archive_path) {
        return error(
            format!("replication archive is missing: {}", archive_path.display()),
            66,
        );
    }
    let tar = gzip_decompress_file(archive_path)?;
    let members = match read_tar_members(&tar) {
        Ok(members) => members,
        Err(Fail::Lane { .. }) => return error("invalid replication tar archive", 65),
        Err(other) => return Err(other),
    };
    let mut names = HashSet::new();
    let mut raw = HashMap::new();
    for member in members {
        if !safe_relative(&member.name) || names.contains(&member.name) {
            return error(
                format!("unsafe or duplicate replication archive path: {}", member.name),
                65,
            );
        }
        names.insert(member.name.clone());
        if !member.regular {
            return error(
                format!(
                    "replication archive contains non-regular member: {}",
                    member.name
                ),
                65,
            );
        }
        if member.data.len() > MAX_FILE_BYTES {
            return error(
                format!("archive member exceeds 10 MiB bound: {}", member.name),
                65,
            );
        }
        raw.insert(member.name, member.data);
    }
    let Some(manifest_bytes) = raw.remove("manifest.json") else {
        return error("replication archive lacks manifest.json", 65);
    };
    let text = match std::str::from_utf8(&manifest_bytes) {
        Ok(text) => text,
        Err(_) => return error("replication manifest is not valid UTF-8 JSON", 65),
    };
    let manifest = match parse_json(text) {
        Ok(value) => value,
        Err(_) => return error("replication manifest is not valid UTF-8 JSON", 65),
    };
    if canonical_json(&manifest) != manifest_bytes {
        return error("replication manifest is not deterministic JSON", 65);
    }
    let entries = validate_manifest(&manifest)?;
    let expected: HashSet<String> = entries
        .iter()
        .filter_map(|item| item.get("path").and_then(Json::as_str).map(str::to_string))
        .collect();
    let actual: HashSet<String> = raw.keys().cloned().collect();
    if actual != expected {
        let mut extra: Vec<String> = actual.difference(&expected).cloned().collect();
        extra.sort();
        let mut missing: Vec<String> = expected.difference(&actual).cloned().collect();
        missing.sort();
        return error(
            format!(
                "replication payload mismatch extra={} missing={}",
                py_repr_list(&extra),
                py_repr_list(&missing)
            ),
            65,
        );
    }
    for item in &entries {
        let path = item.get("path").and_then(Json::as_str).unwrap_or("");
        let data = raw.get(path).cloned().unwrap_or_default();
        let size = item.get("bytes").and_then(Json::as_int).unwrap_or(-1);
        let digest = item.get("sha256").and_then(Json::as_str).unwrap_or("");
        if data.len() as i64 != size || sha256_bytes(&data) != digest {
            return error(format!("replication path/hash mismatch: {path}"), 65);
        }
        let meta = if path.ends_with(".md") {
            frontmatter(&data, path)?
        } else {
            HashMap::new()
        };
        if let Some(reason) = protected(&meta, &data, path) {
            return error(
                format!("replication payload is protected: {path} ({reason})"),
                65,
            );
        }
        if item.get("kind").and_then(Json::as_str) == Some("custody-sidecar") {
            let parent = item.get("parent").and_then(Json::as_str);
            if parent.map(|name| raw.contains_key(name)).unwrap_or(false) == false {
                return error(format!("custody sidecar parent is missing: {path}"), 65);
            }
        }
    }
    validate_archive_scope(&manifest, &entries, &raw)?;
    for item in &entries {
        if item.get("kind").and_then(Json::as_str) == Some("custody") {
            let sidecar = item.get("sidecar").and_then(Json::as_str).unwrap_or("");
            let path = item.get("path").and_then(Json::as_str).unwrap_or("");
            let digest = item.get("sha256").and_then(Json::as_str).unwrap_or("");
            validate_sidecar(raw.get(sidecar).map(Vec::as_slice).unwrap_or(&[]), digest, path)?;
        }
    }
    validate_archive_sidecar(archive_path)?;
    Ok(ArchiveRead {
        manifest,
        raw,
        manifest_bytes,
    })
}

fn output_is_canonical(output: &Path, project_dir: Option<&Path>) -> R<()> {
    let Some(project_dir) = project_dir else {
        return Ok(());
    };
    let output = resolve_path(output);
    let okf = resolve_path(&project_dir.join("okf"));
    if output == okf || output.starts_with(&okf) {
        return error("staging output may not be inside canonical okf/", 73);
    }
    Ok(())
}

fn unique_temp_dir(prefix: &str, parent: &Path) -> R<PathBuf> {
    for attempt in 0..1000 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|item| item.as_nanos())
            .unwrap_or(0);
        let path = parent.join(format!("{prefix}{}.{nanos}.{attempt}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(_) => continue,
        }
    }
    Err(Fail::Io("unable to create temporary directory".into()))
}

fn stage_replication(
    archive_path: &Path,
    project_id: Option<&str>,
    output: &Path,
    dry_run: bool,
    project_dir: Option<&Path>,
) -> R<Json> {
    let ArchiveRead {
        manifest,
        raw,
        manifest_bytes,
    } = read_archive(archive_path)?;
    let archive_project = manifest
        .get("project_id")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(project_id) = project_id {
        if project_id != archive_project {
            return error("replication project identity mismatch", 73);
        }
    }
    let actual_project = project_id.unwrap_or(&archive_project).to_string();
    let output_expanded = expand_user(output);
    if is_symlink(&output_expanded) {
        return error(
            format!(
                "replication stage output is symlinked: {}",
                output_expanded.display()
            ),
            73,
        );
    }
    let output = resolve_path(&output_expanded);
    if !dry_run && project_dir.is_none() {
        return error(
            "replication stage requires project context for canonical protection",
            64,
        );
    }
    if !dry_run {
        output_is_canonical(&output, project_dir)?;
    }
    let scope = manifest
        .get("scope")
        .cloned()
        .unwrap_or(Json::String("project".into()));
    let entries_len = manifest
        .get("entries")
        .and_then(Json::as_list)
        .map(|items| items.len() as i64)
        .unwrap_or(0);
    if dry_run {
        return Ok(Json::Map(vec![
            ("status".into(), Json::String("dry-run".into())),
            ("project_id".into(), Json::String(actual_project)),
            ("scope".into(), scope),
            ("entries".into(), Json::Int(entries_len)),
            ("canonical_write".into(), Json::Bool(false)),
            ("external_observation".into(), Json::Bool(true)),
        ]));
    }
    if output.exists() {
        if is_symlink(&output) || !output.is_dir() {
            return error(
                format!(
                    "replication stage output is not a directory: {}",
                    output.display()
                ),
                73,
            );
        }
        let existing_manifest = output.join("manifest.json");
        if is_symlink(&existing_manifest)
            || !existing_manifest.is_file()
            || read_bounded(&existing_manifest)? != manifest_bytes
        {
            return error(format!("replication stage conflict: {}", output.display()), 73);
        }
        validate_stage_metadata(
            &output.join("stage.json"),
            &Json::Map(vec![
                (
                    "format".into(),
                    Json::String("llm-brain-external-observation-stage.v1".into()),
                ),
                ("schema_version".into(), Json::Int(SCHEMA_VERSION)),
                ("project_id".into(), Json::String(actual_project.clone())),
                (
                    "manifest_sha256".into(),
                    Json::String(sha256_bytes(&manifest_bytes)),
                ),
            ]),
            "replication stage",
        )?;
        let stage_value = parse_json(
            std::str::from_utf8(&read_bounded(&output.join("stage.json"))?).unwrap_or(""),
        )
        .unwrap_or(Json::Null);
        let staged_version = stage_value.get("okf_version").and_then(Json::as_str);
        let manifest_version = manifest
            .get("okf_version")
            .and_then(Json::as_str)
            .unwrap_or(OKF_VERSION);
        if staged_version != Some(manifest_version) && staged_version != Some(OKF_VERSION) {
            return error("replication stage metadata has invalid okf_version", 73);
        }
        let expected_paths: HashSet<String> = manifest
            .get("entries")
            .and_then(Json::as_list)
            .unwrap_or(&[])
            .iter()
            .filter_map(|item| item.get("path").and_then(Json::as_str).map(str::to_string))
            .collect();
        validate_stage_tree(&output, &expected_paths, "replication stage")?;
        for item in manifest.get("entries").and_then(Json::as_list).unwrap_or(&[]) {
            let path = item.get("path").and_then(Json::as_str).unwrap_or("");
            let staged = output.join("observations").join(path);
            let digest = item.get("sha256").and_then(Json::as_str).unwrap_or("");
            if is_symlink(&staged) || !staged.is_file() || sha256_file(&staged)? != digest {
                return error(format!("replication stage file conflict: {path}"), 73);
            }
        }
        return Ok(Json::Map(vec![
            ("status".into(), Json::String("idempotent".into())),
            ("project_id".into(), Json::String(actual_project)),
            ("scope".into(), scope),
            ("entries".into(), Json::Int(entries_len)),
            (
                "output".into(),
                Json::String(output.to_string_lossy().into_owned()),
            ),
            ("canonical_write".into(), Json::Bool(false)),
            ("external_observation".into(), Json::Bool(true)),
        ]));
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| Fail::Io(e.to_string()))?;
    }
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let temporary = unique_temp_dir(".replication-stage.", parent)?;
    let stage_result = (|| -> R<()> {
        fs::create_dir(temporary.join("observations")).map_err(|e| Fail::Io(e.to_string()))?;
        fs::write(temporary.join("manifest.json"), &manifest_bytes)
            .map_err(|e| Fail::Io(e.to_string()))?;
        let stage_meta = Json::Map(vec![
            (
                "format".into(),
                Json::String("llm-brain-external-observation-stage.v1".into()),
            ),
            ("schema_version".into(), Json::Int(SCHEMA_VERSION)),
            (
                "okf_version".into(),
                Json::String(
                    manifest
                        .get("okf_version")
                        .and_then(Json::as_str)
                        .unwrap_or(OKF_VERSION)
                        .to_string(),
                ),
            ),
            ("project_id".into(), Json::String(actual_project.clone())),
            (
                "manifest_sha256".into(),
                Json::String(sha256_bytes(&manifest_bytes)),
            ),
            ("canonical_write".into(), Json::Bool(false)),
            ("reciprocal_write".into(), Json::Bool(false)),
            ("external_observation".into(), Json::Bool(true)),
        ]);
        fs::write(temporary.join("stage.json"), canonical_json(&stage_meta))
            .map_err(|e| Fail::Io(e.to_string()))?;
        for item in manifest.get("entries").and_then(Json::as_list).unwrap_or(&[]) {
            let path = item.get("path").and_then(Json::as_str).unwrap_or("");
            let target = temporary.join("observations").join(path);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir).map_err(|e| Fail::Io(e.to_string()))?;
            }
            fs::write(&target, raw.get(path).cloned().unwrap_or_default())
                .map_err(|e| Fail::Io(e.to_string()))?;
        }
        fs::rename(&temporary, &output).map_err(|e| Fail::Io(e.to_string()))?;
        Ok(())
    })();
    if temporary.exists() {
        let _ = fs::remove_dir_all(&temporary);
    }
    stage_result?;
    Ok(Json::Map(vec![
        ("status".into(), Json::String("staged".into())),
        ("project_id".into(), Json::String(actual_project)),
        ("scope".into(), scope),
        ("entries".into(), Json::Int(entries_len)),
        (
            "output".into(),
            Json::String(output.to_string_lossy().into_owned()),
        ),
        ("canonical_write".into(), Json::Bool(false)),
        ("external_observation".into(), Json::Bool(true)),
    ]))
}

struct Flags {
    values: HashMap<String, String>,
    switches: HashSet<String>,
    positionals: Vec<String>,
}

fn parse_flags(args: &[String], value_flags: &[&str], switch_flags: &[&str]) -> R<Flags> {
    let mut values = HashMap::new();
    let mut switches = HashSet::new();
    let mut positionals = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            positionals.extend(args[index + 1..].iter().cloned());
            break;
        }
        if let Some(name) = arg.strip_prefix("--") {
            if switch_flags.contains(&name) {
                switches.insert(name.to_string());
                index += 1;
                continue;
            }
            if value_flags.contains(&name) {
                index += 1;
                let Some(value) = args.get(index) else {
                    return error(format!("replication option --{name} requires a value"), 64);
                };
                values.insert(name.to_string(), value.clone());
                index += 1;
                continue;
            }
            return error(format!("unknown replication option: {arg}"), 64);
        }
        positionals.push(arg.clone());
        index += 1;
    }
    Ok(Flags {
        values,
        switches,
        positionals,
    })
}

fn do_replication_export(args: &[String]) -> R<Json> {
    let flags = parse_flags(
        args,
        &[
            "project-dir",
            "project-id",
            "scope",
            "principal",
            "review",
            "output",
        ],
        &[],
    )?;
    let project_dir = flags
        .values
        .get("project-dir")
        .ok_or_else(|| Fail::lane("export requires --project-dir", 64))?;
    let project_id = flags
        .values
        .get("project-id")
        .ok_or_else(|| Fail::lane("export requires --project-id", 64))?;
    let scope = flags
        .values
        .get("scope")
        .cloned()
        .unwrap_or_else(|| "project".into());
    let principal = flags.values.get("principal").cloned().unwrap_or_default();
    let review = flags.values.get("review").cloned().unwrap_or_default();
    let collected = collect_replication(Path::new(project_dir), project_id, &scope, &principal, &review)?;
    let output = if let Some(path) = flags.values.get("output") {
        PathBuf::from(path)
    } else {
        Path::new(project_dir)
            .join("exports")
            .join(format!("{project_id}-replication.tar.gz"))
    };
    output_is_canonical(&resolve_path(&expand_user(&output)), Some(Path::new(project_dir)))?;
    let (archive, manifest_bytes) = write_archive(&output, &collected.manifest, &collected.payload)?;
    let excluded = collected
        .manifest
        .get("excluded")
        .and_then(Json::as_list)
        .map(|items| items.len() as i64)
        .unwrap_or(0);
    let entries = collected
        .manifest
        .get("entries")
        .and_then(Json::as_list)
        .map(|items| items.len() as i64)
        .unwrap_or(0);
    let warnings = collected
        .manifest
        .get("warnings")
        .cloned()
        .unwrap_or(Json::List(Vec::new()));
    Ok(Json::Map(vec![
        ("status".into(), Json::String("ok".into())),
        ("operation".into(), Json::String("export".into())),
        ("project_id".into(), Json::String(project_id.clone())),
        ("scope".into(), Json::String(scope)),
        ("entries".into(), Json::Int(entries)),
        ("excluded".into(), Json::Int(excluded)),
        ("warnings".into(), warnings),
        (
            "archive".into(),
            Json::String(archive.to_string_lossy().into_owned()),
        ),
        (
            "manifest_sha256".into(),
            Json::String(sha256_bytes(&manifest_bytes)),
        ),
        ("canonical_write".into(), Json::Bool(false)),
    ]))
}

fn do_replication_import(args: &[String]) -> R<Json> {
    let flags = parse_flags(
        args,
        &["archive", "project-id", "project-dir", "output"],
        &["dry-run", "stage"],
    )?;
    let dry_run = flags.switches.contains("dry-run");
    let stage = flags.switches.contains("stage");
    if dry_run == stage {
        return error("replication import requires exactly one of --dry-run or --stage", 64);
    }
    let archive = flags
        .values
        .get("archive")
        .ok_or_else(|| Fail::lane("import requires --archive", 64))?;
    let output = if let Some(path) = flags.values.get("output") {
        PathBuf::from(path)
    } else {
        PathBuf::from(format!("{archive}.stage"))
    };
    let project_dir = flags.values.get("project-dir").map(PathBuf::from);
    stage_replication(
        Path::new(archive),
        flags.values.get("project-id").map(String::as_str),
        &output,
        dry_run,
        project_dir.as_deref(),
    )
}

fn valid_openclaw_path(value: &str) -> bool {
    if !safe_relative(value) {
        return false;
    }
    if value == "MEMORY.md" || value == "USER.md" {
        return true;
    }
    value.starts_with("memory/") && (value.ends_with(".md") || value.ends_with(".json"))
}

fn openclaw_profile_source(input_path: &Path) -> R<(Json, PathBuf)> {
    let input_path = expand_user(input_path);
    if is_symlink(&input_path) {
        return error(
            format!(
                "OpenClaw profile is missing or symlinked: {}",
                input_path.display()
            ),
            66,
        );
    }
    let input_path = resolve_path(&input_path);
    if !input_path.exists() {
        return error(
            format!(
                "OpenClaw profile is missing or symlinked: {}",
                input_path.display()
            ),
            66,
        );
    }
    if input_path.is_file() {
        let suffix = input_path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_lowercase();
        if suffix != "json" {
            return error("OpenClaw profile must be JSON or a profile directory", 65);
        }
        let data = read_bounded(&input_path)?;
        let text = std::str::from_utf8(&data).map_err(|_| Fail::lane("OpenClaw profile is not valid JSON", 65))?;
        let obj = parse_json(text).map_err(|_| Fail::lane("OpenClaw profile is not valid JSON", 65))?;
        if obj.as_map().is_none() {
            return error("OpenClaw profile is not an object", 65);
        }
        let parent = input_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return Ok((obj, parent));
    }
    let candidates = [
        input_path.join("profile.json"),
        input_path.join("openclaw-profile.json"),
        input_path.join(".openclaw").join("profile.json"),
        input_path.join("manifest.json"),
    ];
    for candidate in candidates {
        if candidate.is_file() && !is_symlink(&candidate) {
            let data = read_bounded(&candidate)?;
            let text = std::str::from_utf8(&data).map_err(|_| {
                Fail::lane(
                    format!("OpenClaw profile is not valid JSON: {}", candidate.display()),
                    65,
                )
            })?;
            let obj = parse_json(text).map_err(|_| {
                Fail::lane(
                    format!("OpenClaw profile is not valid JSON: {}", candidate.display()),
                    65,
                )
            })?;
            if obj.as_map().is_none() {
                return error("OpenClaw profile is not an object", 65);
            }
            let parent = candidate
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            return Ok((obj, parent));
        }
    }
    error("OpenClaw profile manifest is missing", 66)
}

fn profile_alias(profile: &Json, keys: &[&str], label: &str) -> R<Option<Json>> {
    let mut values = Vec::new();
    for key in keys {
        if let Some(value) = profile.get(key) {
            if matches!(value, Json::Null) {
                continue;
            }
            if let Json::String(text) = value {
                if text.is_empty() {
                    continue;
                }
            }
            values.push(value.clone());
        }
    }
    if values.iter().skip(1).any(|value| !value.py_eq(&values[0])) {
        return error(format!("OpenClaw profile {label} aliases are inconsistent"), 65);
    }
    Ok(values.into_iter().next())
}

fn json_meta_from_frontmatter(meta: &HashMap<String, String>) -> HashMap<String, Json> {
    str_meta_to_json(meta)
}

struct OpenClawEntry {
    path: String,
    sha256: String,
    bytes: i64,
    source_type: String,
    observed_at: String,
    resource: String,
    scope: String,
    principal: Json,
    content: Vec<u8>,
}

struct OpenClawNormal {
    profile_id: String,
    version: String,
    scope: String,
    principal: Json,
    entries: Vec<OpenClawEntry>,
}

fn normalise_openclaw(
    profile: &Json,
    base: &Path,
    requested_scope: Option<&str>,
    requested_principal: Option<&str>,
) -> R<OpenClawNormal> {
    let version_value = profile_alias(profile, &["version", "openclaw_version", "profile_version"], "version")?;
    let version = version_value.as_ref().and_then(Json::as_str).unwrap_or("");
    if version_value.as_ref().and_then(Json::as_str).is_none() || !OPENCLAW_VERSIONS.contains(&version)
    {
        let mut versions = OPENCLAW_VERSIONS.to_vec();
        versions.sort();
        return error(
            format!(
                "unsupported OpenClaw version; expected one of {}",
                versions.join(", ")
            ),
            65,
        );
    }
    let profile_id = profile.get("profile_id").and_then(Json::as_str).unwrap_or("");
    let expected_profile = format!("openclaw-memory-core-{version}");
    if profile_id != expected_profile {
        return error(format!("unsupported OpenClaw profile for version {version}"), 65);
    }
    validate_read_only_policy(profile, "OpenClaw profile", true)?;
    let scope_value = profile_alias(profile, &["scope", "visibility"], "scope")?;
    let scope = scope_value
        .as_ref()
        .and_then(Json::as_str)
        .unwrap_or("project")
        .to_string();
    if scope != "project" && scope != "principal" {
        return error("OpenClaw profile scope must be project or principal", 65);
    }
    if let Some(requested) = requested_scope {
        if requested != scope {
            return error("OpenClaw scope does not match requested scope", 73);
        }
    }
    let principal_value = profile_alias(profile, &["principal", "agent_id", "owner"], "principal")?;
    let principal = principal_value
        .as_ref()
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    if scope == "principal" && (principal_value.as_ref().and_then(Json::as_str).is_none() || principal.is_empty())
    {
        return error("OpenClaw principal scope is not exact", 65);
    }
    if let Some(requested) = requested_principal {
        if requested != principal {
            return error("OpenClaw principal does not match requested principal", 73);
        }
    }
    let representations = ["entries", "memories", "records"]
        .iter()
        .filter(|key| profile.get(key).map(Json::truthy).unwrap_or(false))
        .count();
    if representations > 1 {
        return error("duplicate OpenClaw entry representations", 65);
    }
    let raw_entries = ["entries", "memories", "records"]
        .iter()
        .find_map(|key| profile.get(key).filter(|value| value.truthy()).cloned())
        .unwrap_or(Json::List(Vec::new()));
    let Some(raw_list) = raw_entries.as_list() else {
        return error("OpenClaw profile entries are not a list", 65);
    };
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_sessions = HashSet::new();
    let protected_scopes = ["private", "restricted", "secret", "quarantine"];
    for raw in raw_list {
        let owned;
        let raw = if let Some(path) = raw.as_str() {
            owned = Json::Map(vec![("path".into(), Json::String(path.to_string()))]);
            &owned
        } else {
            raw
        };
        if raw.as_map().is_none() {
            return error("OpenClaw entry is not an object", 65);
        }
        let entry_scope = raw
            .get("scope")
            .filter(|value| value.truthy())
            .and_then(Json::as_str)
            .unwrap_or(&scope);
        let valid_scope = entry_scope == "project"
            || entry_scope == "principal"
            || protected_scopes.contains(&entry_scope);
        if raw.get("scope").filter(|value| value.truthy()).is_some()
            && raw.get("scope").and_then(Json::as_str).is_none()
        {
            return error("OpenClaw entry has invalid scope", 65);
        }
        if !valid_scope {
            return error("OpenClaw entry has invalid scope", 65);
        }
        if protected_scopes.contains(&entry_scope) || entry_scope != scope {
            continue;
        }
        let raw_meta = json_to_meta_map(raw);
        let (entry_identity, entry_audience) = visibility_identities(&raw_meta, "entry")?;
        if scope == "project" && (!entry_identity.is_empty() || !entry_audience.is_empty()) {
            continue;
        }
        if scope == "principal"
            && (!entry_identity.is_empty() || !entry_audience.is_empty())
            && !principal_matches_json(&raw_meta, &principal)?
        {
            continue;
        }
        let entry_principal = raw
            .get("principal")
            .filter(|value| value.truthy())
            .cloned()
            .or_else(|| raw.get("agent_id").filter(|value| value.truthy()).cloned())
            .unwrap_or(Json::String(principal.clone()));
        if scope == "principal" {
            match entry_principal.as_str() {
                Some(value) if value == principal => {}
                _ => continue,
            }
        }
        if scope == "project"
            && ["principal", "agent_id", "owner"]
                .iter()
                .any(|key| raw.get(key).map(Json::truthy).unwrap_or(false))
        {
            continue;
        }
        let sensitivity_value = metadata_text(
            raw.get("sensitivity")
                .filter(|value| value.truthy())
                .or_else(|| raw.get("brain_sensitivity").filter(|value| value.truthy())),
            "internal",
            "sensitivity",
        )?
        .to_lowercase();
        if protected_scopes.contains(&sensitivity_value.as_str()) {
            continue;
        }
        let path = raw
            .get("path")
            .filter(|value| value.truthy())
            .or_else(|| raw.get("source_path").filter(|value| value.truthy()))
            .and_then(Json::as_str)
            .unwrap_or("");
        if path.is_empty() || !valid_openclaw_path(path) || seen.contains(path) {
            return error("invalid or duplicate OpenClaw path", 65);
        }
        let data = match raw.get("content") {
            None | Some(Json::Null) => {
                let source = resolve_path(&base.join(path));
                let base_resolved = resolve_path(base);
                if source != base_resolved && !source.starts_with(&base_resolved) {
                    return error(format!("OpenClaw entry escapes profile root: {path}"), 65);
                }
                if is_symlink(&base.join(path)) || !source.is_file() {
                    return error(format!("OpenClaw entry is missing: {path}"), 66);
                }
                read_bounded(&source)?
            }
            Some(Json::String(text)) => {
                let data = text.as_bytes().to_vec();
                if data.len() > MAX_FILE_BYTES {
                    return error("OpenClaw entry content exceeds 10 MiB bound", 65);
                }
                data
            }
            Some(_) => return error("OpenClaw entry content must be text", 65),
        };
        let content_meta = if path.ends_with(".md") {
            frontmatter(&data, path)?
        } else {
            HashMap::new()
        };
        let content_scope = content_meta
            .get("scope")
            .filter(|value| !value.is_empty())
            .or_else(|| content_meta.get("visibility").filter(|value| !value.is_empty()))
            .or_else(|| content_meta.get("brain_scope").filter(|value| !value.is_empty()))
            .or_else(|| {
                content_meta
                    .get("brain_visibility")
                    .filter(|value| !value.is_empty())
            })
            .cloned()
            .unwrap_or_else(|| scope.clone());
        if protected_scopes.contains(&content_scope.as_str()) || content_scope != scope {
            continue;
        }
        let content_principal = content_meta
            .get("brain_principal")
            .filter(|value| !value.is_empty())
            .or_else(|| content_meta.get("principal").filter(|value| !value.is_empty()))
            .cloned()
            .unwrap_or_default();
        if scope == "principal" && !content_principal.is_empty() && content_principal != principal {
            continue;
        }
        let content_json = json_meta_from_frontmatter(&content_meta);
        if scope == "project"
            && (!content_principal.is_empty() || has_visibility_metadata_json(&content_json)?)
        {
            continue;
        }
        if scope == "principal"
            && has_visibility_metadata_json(&content_json)?
            && !principal_matches_json(&content_json, &principal)?
        {
            continue;
        }
        if let Some(reason) = protected(&content_meta, &data, path) {
            if reason.starts_with("sensitivity-")
                || reason == "quarantine-path"
                || reason == "quarantine-state"
            {
                continue;
            }
            return error("OpenClaw entry is protected or secret", 65);
        }
        let source_type = metadata_text(
            raw.get("source_type")
                .filter(|value| value.truthy())
                .or_else(|| raw.get("type").filter(|value| value.truthy())),
            "markdown",
            "source_type",
        )?;
        if matches!(
            source_type.to_lowercase().as_str(),
            "session" | "transcript" | "session-transcript"
        ) {
            return error("OpenClaw session transcripts are not staged as memory", 65);
        }
        let session_id = raw
            .get("session_id")
            .filter(|value| value.truthy())
            .cloned()
            .or_else(|| {
                content_meta
                    .get("brain_session_id")
                    .filter(|value| !value.is_empty())
                    .map(|value| Json::String(value.clone()))
            });
        if let Some(session_id) = session_id {
            let Some(session) = session_id.as_str() else {
                return error("duplicate OpenClaw session-note representation", 65);
            };
            if !seen_sessions.insert(session.to_string()) {
                return error("duplicate OpenClaw session-note representation", 65);
            }
        }
        let observed_at = metadata_text(
            raw.get("observed_at")
                .filter(|value| value.truthy())
                .or_else(|| raw.get("timestamp").filter(|value| value.truthy()))
                .or_else(|| raw.get("created_at").filter(|value| value.truthy())),
            "unknown",
            "observed_at",
        )?;
        let resource = metadata_text(
            raw.get("resource")
                .filter(|value| value.truthy())
                .or_else(|| raw.get("origin").filter(|value| value.truthy())),
            "openclaw",
            "resource",
        )?;
        seen.insert(path.to_string());
        entries.push(OpenClawEntry {
            path: path.to_string(),
            sha256: sha256_bytes(&data),
            bytes: data.len() as i64,
            source_type,
            observed_at,
            resource,
            scope: scope.clone(),
            principal: if scope == "principal" {
                Json::String(principal.clone())
            } else {
                Json::Null
            },
            content: data,
        });
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(OpenClawNormal {
        profile_id: profile_id.to_string(),
        version: version.to_string(),
        scope: scope.clone(),
        principal: if scope == "principal" {
            Json::String(principal)
        } else {
            Json::Null
        },
        entries,
    })
}

fn openclaw_manifest(normal: &OpenClawNormal, project_id: Option<&str>) -> R<(Json, BTreeMap<String, Vec<u8>>)> {
    if !OPENCLAW_VERSIONS.contains(&normal.version.as_str())
        || normal.profile_id != format!("openclaw-memory-core-{}", normal.version)
    {
        return error(
            "OpenClaw normalisation is not pinned to the supported profile",
            73,
        );
    }
    let mut payload = BTreeMap::new();
    let mut entries = Vec::new();
    for item in &normal.entries {
        payload.insert(item.path.clone(), item.content.clone());
        entries.push(Json::Map(vec![
            ("path".into(), Json::String(item.path.clone())),
            ("sha256".into(), Json::String(item.sha256.clone())),
            ("bytes".into(), Json::Int(item.bytes)),
            ("source_type".into(), Json::String(item.source_type.clone())),
            ("observed_at".into(), Json::String(item.observed_at.clone())),
            ("resource".into(), Json::String(item.resource.clone())),
            ("scope".into(), Json::String(item.scope.clone())),
            ("principal".into(), item.principal.clone()),
        ]));
    }
    let manifest = Json::Map(vec![
        (
            "format".into(),
            Json::String("llm-brain-openclaw-stage.v1".into()),
        ),
        ("adapter".into(), Json::String("openclaw".into())),
        ("profile_id".into(), Json::String(normal.profile_id.clone())),
        (
            "openclaw_version".into(),
            Json::String(normal.version.clone()),
        ),
        ("schema_version".into(), Json::Int(SCHEMA_VERSION)),
        ("okf_version".into(), Json::String(OKF_VERSION.into())),
        (
            "project_id".into(),
            project_id
                .map(|value| Json::String(value.to_string()))
                .unwrap_or(Json::Null),
        ),
        ("scope".into(), Json::String(normal.scope.clone())),
        ("principal".into(), normal.principal.clone()),
        ("entries".into(), Json::List(entries)),
        ("external_observation".into(), Json::Bool(true)),
        ("canonical_write".into(), Json::Bool(false)),
        ("reciprocal_write".into(), Json::Bool(false)),
    ]);
    Ok((manifest, payload))
}

fn do_openclaw(args: &[String]) -> R<Json> {
    let flags = parse_flags(
        args,
        &[
            "input",
            "project-id",
            "scope",
            "principal",
            "output",
            "project-dir",
        ],
        &[],
    )?;
    let action = flags
        .positionals
        .first()
        .ok_or_else(|| Fail::lane("openclaw requires inspect or stage", 64))?;
    if action != "inspect" && action != "stage" {
        return error("openclaw requires inspect or stage", 64);
    }
    let input = flags
        .values
        .get("input")
        .ok_or_else(|| Fail::lane("openclaw requires --input", 64))?;
    let (profile, base) = openclaw_profile_source(Path::new(input))?;
    let normal = normalise_openclaw(
        &profile,
        &base,
        flags.values.get("scope").map(String::as_str),
        flags.values.get("principal").map(String::as_str),
    )?;
    let (manifest, payload) = openclaw_manifest(&normal, flags.values.get("project-id").map(String::as_str))?;
    let project_dir = flags.values.get("project-dir").map(PathBuf::from);
    if action == "inspect" {
        let mut result = manifest.clone();
        if let Some(fields) = result.as_map_mut() {
            fields.push(("status".into(), Json::String("ok".into())));
        }
        if let Some(output) = flags.values.get("output") {
            let out = resolve_path(&expand_user(Path::new(output)));
            output_is_canonical(&out, project_dir.as_deref())?;
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| Fail::Io(e.to_string()))?;
            }
            fs::write(&out, canonical_json(&result)).map_err(|e| Fail::Io(e.to_string()))?;
        }
        return Ok(result);
    }
    let Some(output_arg) = flags.values.get("output") else {
        return error("OpenClaw stage requires --output DIR", 64);
    };
    if project_dir.is_none() {
        return error(
            "OpenClaw stage requires project context for canonical protection",
            64,
        );
    }
    let output_expanded = expand_user(Path::new(output_arg));
    if is_symlink(&output_expanded) {
        return error(
            format!(
                "OpenClaw stage output is symlinked: {}",
                output_expanded.display()
            ),
            73,
        );
    }
    let output = resolve_path(&output_expanded);
    output_is_canonical(&output, project_dir.as_deref())?;
    if output.exists() {
        let manifest_bytes = canonical_json(&manifest);
        if is_symlink(&output)
            || !output.is_dir()
            || is_symlink(&output.join("manifest.json"))
            || !output.join("manifest.json").is_file()
            || read_bounded(&output.join("manifest.json"))? != manifest_bytes
        {
            return error(format!("OpenClaw stage conflict: {}", output.display()), 73);
        }
        validate_stage_metadata(
            &output.join("stage.json"),
            &Json::Map(vec![
                (
                    "format".into(),
                    Json::String("llm-brain-external-observation-stage.v1".into()),
                ),
                ("adapter".into(), Json::String("openclaw".into())),
                (
                    "manifest_sha256".into(),
                    Json::String(sha256_bytes(&manifest_bytes)),
                ),
            ]),
            "OpenClaw stage",
        )?;
        let expected: HashSet<String> = payload.keys().cloned().collect();
        validate_stage_tree(&output, &expected, "OpenClaw stage")?;
        for (rel, data) in &payload {
            let target = output.join("observations").join(rel);
            if is_symlink(&target) || !target.is_file() || sha256_file(&target)? != sha256_bytes(data)
            {
                return error(format!("OpenClaw stage file conflict: {rel}"), 73);
            }
        }
        return Ok(Json::Map(vec![
            ("status".into(), Json::String("idempotent".into())),
            ("adapter".into(), Json::String("openclaw".into())),
            ("profile_id".into(), Json::String(normal.profile_id)),
            ("openclaw_version".into(), Json::String(normal.version)),
            ("entries".into(), Json::Int(payload.len() as i64)),
            (
                "output".into(),
                Json::String(output.to_string_lossy().into_owned()),
            ),
            ("canonical_write".into(), Json::Bool(false)),
            ("reciprocal_write".into(), Json::Bool(false)),
            ("external_observation".into(), Json::Bool(true)),
        ]));
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| Fail::Io(e.to_string()))?;
    }
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let temporary = unique_temp_dir(".openclaw-stage.", parent)?;
    let manifest_bytes = canonical_json(&manifest);
    let stage_result = (|| -> R<()> {
        fs::create_dir(temporary.join("observations")).map_err(|e| Fail::Io(e.to_string()))?;
        fs::write(temporary.join("manifest.json"), &manifest_bytes)
            .map_err(|e| Fail::Io(e.to_string()))?;
        let stage_meta = Json::Map(vec![
            (
                "format".into(),
                Json::String("llm-brain-external-observation-stage.v1".into()),
            ),
            ("adapter".into(), Json::String("openclaw".into())),
            ("canonical_write".into(), Json::Bool(false)),
            ("reciprocal_write".into(), Json::Bool(false)),
            ("external_observation".into(), Json::Bool(true)),
            (
                "manifest_sha256".into(),
                Json::String(sha256_bytes(&manifest_bytes)),
            ),
        ]);
        fs::write(temporary.join("stage.json"), canonical_json(&stage_meta))
            .map_err(|e| Fail::Io(e.to_string()))?;
        for (rel, data) in &payload {
            let target = temporary.join("observations").join(rel);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir).map_err(|e| Fail::Io(e.to_string()))?;
            }
            fs::write(&target, data).map_err(|e| Fail::Io(e.to_string()))?;
        }
        fs::rename(&temporary, &output).map_err(|e| Fail::Io(e.to_string()))?;
        Ok(())
    })();
    if temporary.exists() {
        let _ = fs::remove_dir_all(&temporary);
    }
    stage_result?;
    Ok(Json::Map(vec![
        ("status".into(), Json::String("staged".into())),
        ("adapter".into(), Json::String("openclaw".into())),
        ("profile_id".into(), Json::String(normal.profile_id)),
        ("openclaw_version".into(), Json::String(normal.version)),
        ("entries".into(), Json::Int(payload.len() as i64)),
        (
            "output".into(),
            Json::String(output.to_string_lossy().into_owned()),
        ),
        ("canonical_write".into(), Json::Bool(false)),
        ("reciprocal_write".into(), Json::Bool(false)),
        ("external_observation".into(), Json::Bool(true)),
    ]))
}
