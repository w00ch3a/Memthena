//! Remaining OKF helper commands that do not write canonical records,
//! except facts-batch which snapshots the bytes it hashed.

use crate::facts;
use crate::frontmatter;
use crate::vault;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub fn audit_verify(path: &Path) -> Result<i32, String> {
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let mut lines: Vec<&[u8]> = raw.split(|b| *b == b'\n').collect();
    if lines.len() < 2 {
        return Ok(0);
    }
    // Header, and the unterminated tail `read` never sees.
    lines.remove(0);
    lines.pop();
    let mut expected_prev: &[u8] = b"";
    let mut findings = Vec::new();
    for line in lines {
        if line.contains(&0) || line.contains(&0x1c) {
            return Ok(3);
        }
        let fields: Vec<&[u8]> = line.split(|b| *b == b'\t').collect();
        if fields.len() != 11 || line.is_empty() {
            findings.push("truncated");
            continue;
        }
        if fields[9] != expected_prev {
            findings.push("discontinuity");
        }
        let mut payload = Vec::new();
        for (index, field) in fields[..10].iter().enumerate() {
            if index > 0 {
                payload.push(b'|');
            }
            payload.extend_from_slice(field);
        }
        if vault::hex_sha256(&payload).as_bytes() != fields[10] {
            findings.push("mismatch");
        }
        expected_prev = fields[10];
    }
    for finding in findings {
        println!("{finding}");
    }
    Ok(0)
}

pub fn bundle_hash(root: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files);
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest;
    for (rel, path) in files {
        hasher.update(rel.as_bytes());
        hasher.update([0]);
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        hasher.update(&bytes);
        hasher.update([0]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            if path.is_file() {
                if let Ok(rel) = path.strip_prefix(root) {
                    out.push((rel.to_string_lossy().replace('\\', "/"), path));
                }
            }
            continue;
        }
        if meta.is_dir() {
            collect_files(root, &path, out);
        } else if meta.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('\\', "/"), path));
            }
        }
    }
}

pub fn facts_batch(paths_file: &Path, project_root: &Path, snapshot_root: &Path) -> Result<(), String> {
    let raw_paths = fs::read(paths_file).map_err(|e| e.to_string())?;
    if !raw_paths.is_empty() && !raw_paths.ends_with(b"\n") {
        return Err("facts path list is not newline-terminated".into());
    }
    let project_root = absolute(project_root);
    let snapshot_root = absolute(snapshot_root);
    let mut rows = Vec::new();
    for line in raw_paths.split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let source = absolute(Path::new(std::ffi::OsStr::from_bytes(line)));
        let relative = source
            .strip_prefix(&project_root)
            .map_err(|_| "facts path is outside project root".to_string())?;
        let raw = read_nofollow(&source)?;
        let text = std::str::from_utf8(&raw).map_err(|_| "not valid UTF-8".to_string())?;
        let doc = frontmatter::parse_bytes(text.as_bytes()).map_err(|e| e.to_string())?;
        let snapshot = snapshot_root.join(relative);
        if let Some(parent) = snapshot.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&snapshot)
            .map_err(|e| e.to_string())?;
        file.write_all(&raw).map_err(|e| e.to_string())?;
        rows.push(format!("{}\t{}", vault::hex_sha256(&raw), facts::facts_doc(&doc)));
    }
    for row in rows {
        println!("{row}");
    }
    Ok(())
}

fn read_nofollow(path: &Path) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("facts source is not a regular file".into());
    }
    let mut raw = Vec::new();
    use std::io::Read;
    let mut file = file;
    file.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    Ok(raw)
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    })
}

pub fn plugin_info(json_file: &Path, name: &str) -> Result<i32, String> {
    let text = fs::read_to_string(json_file).map_err(|e| format!("invalid plugin inventory: {e}"))?;
    let payload = parse_json(&text).map_err(|e| format!("invalid plugin inventory: {e}"))?;
    let installed = match &payload {
        Json::List(items) => items.as_slice(),
        Json::Map(fields) => ["installed", "plugins", "installedPlugins"]
            .iter()
            .find_map(|key| match map_get(fields, key) {
                Some(Json::List(items)) => Some(items.as_slice()),
                _ => None,
            })
            .unwrap_or(&[]),
        _ => &[],
    };
    for plugin in installed {
        let Json::Map(fields) = plugin else {
            continue;
        };
        let identity = first_text(fields, &["name", "id"]);
        if identity.split('@').next().unwrap_or("") != name {
            continue;
        }
        let source = map_get(fields, "source");
        let mut source_path = match source {
            Some(Json::Map(source_fields)) => scalar_text(map_get(source_fields, "path")),
            _ => String::new(),
        };
        if source_path.is_empty() {
            source_path = first_text(fields, &["installPath", "path", "cachePath"]);
        }
        let mut source_type = String::new();
        if let Some(Json::Map(source_fields)) = source {
            source_type = first_text(source_fields, &["sourceType", "source", "type"]);
        }
        if source_type.is_empty() {
            if let Some(Json::Map(market)) = map_get(fields, "marketplaceSource") {
                source_type = first_text(market, &["sourceType", "source", "type"]);
            }
        }
        if source_type.is_empty() && !source_path.is_empty() {
            source_type = "local".into();
        }
        let mut marketplace = first_text(fields, &["marketplaceName", "marketplace"]);
        if marketplace.is_empty() {
            if let Some((_, rest)) = identity.split_once('@') {
                marketplace = rest.to_string();
            }
        }
        println!(
            "{}\t{}\t{}\t{}",
            if marketplace.is_empty() { "none" } else { &marketplace },
            {
                let version = scalar_text(map_get(fields, "version"));
                if version.is_empty() {
                    "unknown".to_string()
                } else {
                    version
                }
            },
            if source_path.is_empty() { "none" } else { &source_path },
            if source_type.is_empty() { "unknown" } else { &source_type },
        );
        return Ok(0);
    }
    Ok(1)
}

pub fn manifest_info(json_file: &Path) -> Result<(), String> {
    let text = fs::read_to_string(json_file).map_err(|e| format!("invalid package manifest: {e}"))?;
    let payload = parse_json(&text).map_err(|e| format!("invalid package manifest: {e}"))?;
    let Json::Map(fields) = payload else {
        return Err("package manifest must be a JSON object".into());
    };
    let name = scalar_text(map_get(&fields, "name"));
    let version = scalar_text(map_get(&fields, "version"));
    let kind = scalar_text(map_get(&fields, "type"));
    println!(
        "{}\t{}\t{}",
        if name.is_empty() { "none" } else { &name },
        if version.is_empty() { "unknown" } else { &version },
        if kind.is_empty() { "none" } else { &kind },
    );
    Ok(())
}

fn map_get<'a>(fields: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    fields.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

fn first_text(fields: &[(String, Json)], keys: &[&str]) -> String {
    for key in keys {
        let text = scalar_text(map_get(fields, key));
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

fn scalar_text(value: Option<&Json>) -> String {
    match value {
        None | Some(Json::Null) => String::new(),
        Some(Json::Bool(true)) => "true".into(),
        Some(Json::Bool(false)) => "false".into(),
        Some(Json::Number(text)) => text.clone(),
        Some(Json::String(text)) => text.clone(),
        Some(other) => json_dumps(other),
    }
}

fn json_dumps(value: &Json) -> String {
    let mut out = String::new();
    write_json(value, &mut out);
    out
}

fn write_json(value: &Json, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Number(text) => out.push_str(text),
        Json::String(text) => write_json_string(text, out),
        Json::List(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Json::Map(fields) => {
            out.push('{');
            for (index, (key, item)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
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
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let code = c as u32;
                if code > 0xffff {
                    let scalar = code - 0x10000;
                    let high = 0xd800 + (scalar >> 10);
                    let low = 0xdc00 + (scalar & 0x3ff);
                    out.push_str(&format!("\\u{high:04x}\\u{low:04x}"));
                } else {
                    out.push_str(&format!("\\u{code:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Debug)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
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
                    let esc = *self.bytes.get(self.index).ok_or_else(|| "invalid JSON".to_string())?;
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
                                        let scalar = 0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
                                        out.push(char::from_u32(scalar).ok_or_else(|| "invalid JSON".to_string())?);
                                        continue;
                                    }
                                }
                                return Err("invalid JSON".into());
                            }
                            out.push(char::from_u32(code).ok_or_else(|| "invalid JSON".to_string())?);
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
                    let slice = self.bytes.get(start..end).ok_or_else(|| "invalid JSON".to_string())?;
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
        let token = std::str::from_utf8(&self.bytes[start..self.index]).map_err(|_| "invalid JSON".to_string())?;
        if float {
            let value: f64 = token.parse().map_err(|_| "invalid JSON".to_string())?;
            Ok(Json::Number(python_float(value)))
        } else {
            Ok(Json::Number(token.to_string()))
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
                Some(b',') => {
                    self.index += 1;
                }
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
        let mut fields = Vec::new();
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
            fields.push((key, value));
            self.skip_ws();
            match self.bytes.get(self.index) {
                Some(b',') => {
                    self.index += 1;
                }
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

fn python_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() { "-inf".into() } else { "inf".into() };
    }
    let text = format!("{value}");
    if text.contains('.') || text.contains('e') || text.contains('E') {
        text
    } else {
        format!("{text}.0")
    }
}

pub fn emit_error(err: &str) -> i32 {
    let _ = writeln!(io::stderr(), "okf:error {err}");
    65
}
