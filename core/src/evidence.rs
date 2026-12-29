//! Rebuild evidence-vectors.tsv in one pass.

use crate::claim;
use crate::frontmatter;
use crate::vault;
use regex::Regex;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn slug(value: &str) -> String {
    let lowered: String = value
        .chars()
        .map(|ch| if ch.is_ascii_uppercase() { ch.to_ascii_lowercase() } else { ch })
        .collect();
    let mut text = String::new();
    let mut dash = false;
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            text.push(ch);
            dash = false;
        } else if !dash {
            text.push('-');
            dash = true;
        }
    }
    let text = text.trim_matches('-').to_string();
    if text.is_empty() {
        "item".to_string()
    } else {
        text
    }
}

fn valid_embedding(text: &str) -> bool {
    static MODEL: OnceLock<Regex> = OnceLock::new();
    static DIMENSIONS: OnceLock<Regex> = OnceLock::new();
    static VECTOR: OnceLock<Regex> = OnceLock::new();
    static CHUNK: OnceLock<Regex> = OnceLock::new();
    static NUMBER: OnceLock<Regex> = OnceLock::new();
    let model = MODEL.get_or_init(|| Regex::new(r"^model:[ \t\r\n\x0b\x0c]+[^ \t\r\n\x0b\x0c].*$").unwrap());
    let dimensions = DIMENSIONS.get_or_init(|| Regex::new(r"^dimensions:[ \t\r\n\x0b\x0c]+[1-9][0-9]*$").unwrap());
    let vector = VECTOR.get_or_init(|| Regex::new(r"^vector:[ \t\r\n\x0b\x0c]+").unwrap());
    let chunk = CHUNK.get_or_init(|| Regex::new(r"^chunk:[ \t\r\n\x0b\x0c]+").unwrap());
    let number = NUMBER.get_or_init(|| Regex::new(r"^-?[0-9]+([.][0-9]+)?([eE][+-]?[0-9]+)?$").unwrap());
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 3 || !model.is_match(lines[0]) || !dimensions.is_match(lines[1]) || !vector.is_match(lines[2]) {
        return false;
    }
    let dim: usize = lines[1]
        .trim_start_matches("dimensions:")
        .trim()
        .parse()
        .unwrap_or(0);
    let vector_body = vector.replace(lines[2], "");
    let values: Vec<&str> = vector_body.split_whitespace().collect();
    if values.len() != dim || values.iter().any(|token| !number.is_match(token)) {
        return false;
    }
    for line in &lines[3..] {
        if !chunk.is_match(line) {
            return false;
        }
        let chunk_body = chunk.replace(line, "");
        let parts: Vec<&str> = chunk_body.split_whitespace().collect();
        if parts.len() != dim || parts.iter().any(|token| !number.is_match(token)) {
            return false;
        }
    }
    true
}

fn embedding_field(text: &str, field: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let index = match field {
        "model" => 0,
        "dimensions" => 1,
        "vector" => 2,
        _ => return String::new(),
    };
    let Some(line) = lines.get(index) else {
        return String::new();
    };
    let prefix = format!("{field}:");
    if !line.starts_with(&prefix) {
        return String::new();
    }
    line[prefix.len()..].trim_start_matches([' ', '\t', '\r', '\n', '\u{000b}', '\u{000c}']).to_string()
}

fn source_files(project: &Path) -> Vec<PathBuf> {
    let directory = project.join("sources");
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(&directory) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && !path.is_symlink() && path.extension().and_then(|s| s.to_str()) == Some("md") {
            found.push(path);
        }
    }
    found.sort_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
    found
}

fn user_content(raw: &str) -> Option<String> {
    static USER: OnceLock<Regex> = OnceLock::new();
    static ASSISTANT: OnceLock<Regex> = OnceLock::new();
    let user = USER.get_or_init(|| Regex::new(r"^## User content[ \t\r\n\x0b\x0c]*$").unwrap());
    let assistant = ASSISTANT.get_or_init(|| Regex::new(r"^## Assistant content[ \t\r\n\x0b\x0c]*$").unwrap());
    let lines: Vec<&str> = raw.lines().collect();
    if !lines.iter().any(|line| user.is_match(line)) {
        return None;
    }
    let mut out = String::new();
    let mut in_user = false;
    for line in lines {
        if user.is_match(line) {
            in_user = true;
            continue;
        }
        if assistant.is_match(line) {
            break;
        }
        if in_user {
            out.push_str(line);
            out.push('\n');
        }
    }
    Some(out)
}

fn load_fields(paths: &[PathBuf]) -> Result<HashMap<String, HashMap<String, String>>, String> {
    let mut fields = HashMap::new();
    for path in paths {
        let raw = fs::read(path).map_err(|_| "unreadable source".to_string())?;
        let lines = frontmatter::field_lines(&raw).map_err(|_| "unreadable source".to_string())?;
        let mut bucket = HashMap::new();
        for (key, value) in lines {
            bucket.entry(key).or_insert(value);
        }
        fields.insert(path.to_string_lossy().into_owned(), bucket);
    }
    Ok(fields)
}

fn vault_real(path: &Path) -> String {
    vault::vault_real(path)
}

pub fn rebuild(
    project: &Path,
    ix: &Path,
    embedder: &str,
    version: &str,
    view_version: &str,
    claims_version: &str,
    header: &str,
    out: &Path,
) -> Result<(), String> {
    let sources = source_files(project);
    let fields = load_fields(&sources)?;
    let view_dir = ix.join("indexes").join("evidence-text");
    let claims_dir = ix.join("indexes").join("evidence-claims");
    let embed_dir = ix.join("indexes").join("embeddings");
    fs::create_dir_all(&view_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&claims_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&embed_dir).map_err(|e| e.to_string())?;
    for source in &sources {
        let kind = fields
            .get(&source.to_string_lossy().into_owned())
            .and_then(|info| info.get("type"))
            .cloned()
            .unwrap_or_default();
        let raw = fs::read_to_string(source).map_err(|e| e.to_string())?;
        if kind == "HermesTurn" && user_content(&raw).is_some() {
            continue;
        }
        let hash = source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .split_once('-')
            .map(|(h, _)| h)
            .unwrap_or("");
        let view = view_dir.join(format!("{hash}-{view_version}.txt"));
        if !view.is_file() {
            let extracted = if kind == "HermesTurn" { user_content(&raw) } else { None };
            let tmp = view.with_file_name(format!(
                "{}.tmp.{}",
                view.file_name().and_then(|n| n.to_str()).unwrap_or("view"),
                std::process::id()
            ));
            if let Some(text) = extracted {
                fs::write(&tmp, text).map_err(|e| e.to_string())?;
            } else {
                let body = frontmatter::body_text(raw.as_bytes()).map_err(|e| e.to_string())?;
                fs::write(&tmp, body).map_err(|e| e.to_string())?;
            }
            fs::rename(&tmp, &view).map_err(|e| e.to_string())?;
        }
    }
    let mut prepared = Vec::new();
    let mut pending = Vec::new();
    for source in &sources {
        let source_hash = source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .split_once('-')
            .map(|(h, _)| h.to_string())
            .unwrap_or_default();
        let view = view_dir.join(format!("{source_hash}-{view_version}.txt"));
        if !view.is_file() {
            let kind = fields
                .get(&source.to_string_lossy().into_owned())
                .and_then(|info| info.get("type"))
                .cloned()
                .unwrap_or_default();
            let raw = fs::read_to_string(source).map_err(|e| e.to_string())?;
            let extracted = if kind == "HermesTurn" { user_content(&raw) } else { None };
            let tmp = view.with_file_name(format!(
                "{}.tmp.{}",
                view.file_name().and_then(|n| n.to_str()).unwrap_or("view"),
                std::process::id()
            ));
            if let Some(text) = extracted {
                fs::write(&tmp, text).map_err(|e| e.to_string())?;
            } else {
                let body = frontmatter::body_text(raw.as_bytes()).map_err(|e| e.to_string())?;
                fs::write(&tmp, body).map_err(|e| e.to_string())?;
            }
            fs::rename(&tmp, &view).map_err(|e| e.to_string())?;
        }
        let claims = claims_dir.join(format!("{source_hash}-{claims_version}.txt"));
        if !claims.is_file() {
            let tmp = claims.with_file_name(format!(
                "{}.tmp.{}",
                claims.file_name().and_then(|n| n.to_str()).unwrap_or("claims"),
                std::process::id()
            ));
            claim::project_file(&view, &tmp)?;
            fs::rename(&tmp, &claims).map_err(|e| e.to_string())?;
        }
        let view_hash = vault::hex_sha256(&fs::read(&view).map_err(|e| e.to_string())?);
        let vector = embed_dir.join(format!(
            "{source_hash}-{view_version}-{view_hash}-{}.txt",
            slug(version)
        ));
        let current = fs::read_to_string(&vector).unwrap_or_default();
        if !vector.is_file() || !valid_embedding(&current) {
            pending.push(vector.clone());
        }
        prepared.push((source.clone(), source_hash, view, view_hash, vector));
    }
    if !pending.is_empty() {
        let need: Vec<PathBuf> = prepared
            .iter()
            .filter(|(_, _, _, _, vector)| pending.iter().any(|item| item == vector))
            .map(|(_, _, view, _, _)| view.clone())
            .collect();
        let core_embed = env::var("MEMTHENA_CORE_EMBED_CMD").unwrap_or_else(|_| "lbembed".into());
        if (embedder.ends_with("memthena-core") || embedder.contains("memthena-core-")) && core_embed == "lbembed" {
            let listing = out.parent().unwrap_or(Path::new(".")).join("evidence-embed-paths.txt");
            let mut body = String::new();
            for path in &need {
                body.push_str(&path.to_string_lossy());
                body.push('\n');
            }
            fs::write(&listing, body).map_err(|e| e.to_string())?;
            let proc = Command::new(embedder)
                .arg("lbembed")
                .arg("--batch")
                .arg(&listing)
                .output()
                .map_err(|e| e.to_string())?;
            if !proc.status.success() {
                return Err("embedder batch failed".into());
            }
            let stdout = String::from_utf8_lossy(&proc.stdout);
            let mut blocks = HashMap::new();
            let mut current: Option<String> = None;
            let mut buf: Vec<String> = Vec::new();
            for line in stdout.lines() {
                if let Some(path) = line.strip_prefix("path: ") {
                    current = Some(vault_real(Path::new(path)));
                    buf.clear();
                } else if line == "end:" {
                    if let Some(key) = current.take() {
                        blocks.insert(key, format!("{}\n", buf.join("\n")));
                    }
                } else if current.is_some() {
                    buf.push(line.to_string());
                }
            }
            for (_, _, view, _, vector) in &prepared {
                if !pending.iter().any(|item| item == vector) {
                    continue;
                }
                let text = blocks.get(&vault_real(view)).cloned().unwrap_or_default();
                if !valid_embedding(&text) {
                    return Err("invalid embedding".into());
                }
                let tmp = vector.with_file_name(format!(
                    "{}.tmp.{}",
                    vector.file_name().and_then(|n| n.to_str()).unwrap_or("vector"),
                    std::process::id()
                ));
                fs::write(&tmp, text).map_err(|e| e.to_string())?;
                fs::rename(&tmp, vector).map_err(|e| e.to_string())?;
            }
        } else {
            for (_, _, view, _, vector) in &prepared {
                if !pending.iter().any(|item| item == vector) {
                    continue;
                }
                let mut cmd = Command::new(embedder);
                if embedder.ends_with("memthena-core") || embedder.contains("memthena-core-") {
                    let cmd_name = env::var("MEMTHENA_CORE_EMBED_CMD").unwrap_or_else(|_| "lbembed".into());
                    cmd.arg(cmd_name);
                }
                let proc = cmd.arg(view).output().map_err(|e| e.to_string())?;
                let text = String::from_utf8_lossy(&proc.stdout).into_owned();
                if !proc.status.success() || !valid_embedding(&text) {
                    return Err("invalid embedding".into());
                }
                let tmp = vector.with_file_name(format!(
                    "{}.tmp.{}",
                    vector.file_name().and_then(|n| n.to_str()).unwrap_or("vector"),
                    std::process::id()
                ));
                fs::write(&tmp, text).map_err(|e| e.to_string())?;
                fs::rename(&tmp, vector).map_err(|e| e.to_string())?;
            }
        }
    }
    let mut rows = Vec::new();
    for (source, source_hash, view, view_hash, vector) in &prepared {
        let text = fs::read_to_string(vector).map_err(|e| e.to_string())?;
        if !valid_embedding(&text) {
            return Err("invalid embedding".into());
        }
        let info = fields.get(&source.to_string_lossy().into_owned());
        let rel = vault::vault_rel(project, source).ok_or_else(|| "source outside project".to_string())?;
        let view_rel = vault::vault_rel(ix, view).ok_or_else(|| "view outside index".to_string())?;
        rows.push(
            [
                rel,
                source_hash.clone(),
                view_version.to_string(),
                view_hash.clone(),
                view_rel,
                embedding_field(&text, "model"),
                embedding_field(&text, "dimensions"),
                info.and_then(|m| m.get("brain_principal")).cloned().unwrap_or_default(),
                info.and_then(|m| m.get("brain_observed_at")).cloned().unwrap_or_default(),
                info.and_then(|m| m.get("title")).cloned().unwrap_or_default(),
                embedding_field(&text, "vector"),
                claims_version.to_string(),
            ]
            .join("\t"),
        );
    }
    rows.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    rows.dedup();
    let mut file = fs::File::create(out).map_err(|e| e.to_string())?;
    writeln!(file, "{header}").map_err(|e| e.to_string())?;
    for row in rows {
        writeln!(file, "{row}").map_err(|e| e.to_string())?;
    }
    Ok(())
}
