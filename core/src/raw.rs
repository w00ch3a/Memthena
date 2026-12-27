//! Raw-history baseline ranking for eval: plain BM25 or one embedding per file.

use crate::vault;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const K1: f64 = 1.2;
const B: f64 = 0.75;

pub struct RawOpts<'a> {
    pub project: &'a Path,
    pub query: &'a str,
    pub mode: &'a str,
    pub embedder: &'a str,
    pub cache_dir: &'a str,
    pub limit: usize,
    pub max_docs: usize,
}

pub fn rank(opts: &RawOpts<'_>) -> Result<i32, String> {
    let files = history_files(opts.project, opts.max_docs);
    let mut bodies = Vec::new();
    for path in files {
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        bodies.push((path, raw_body(&raw)));
    }
    let mut scored: Vec<(f64, String)> = Vec::new();
    if opts.mode == "bm25" {
        score_bm25(opts.project, opts.query, &bodies, &mut scored);
    } else {
        let code = score_embed(opts, &bodies, &mut scored)?;
        if code != 0 {
            return Ok(code);
        }
    }
    scored.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.1.cmp(&right.1))
    });
    for (rank, (score, rel)) in scored.into_iter().take(opts.limit).enumerate() {
        println!("{rel}\t{}\t{score:.6}", rank + 1);
    }
    Ok(0)
}

fn history_files(project: &Path, limit: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in [project.join("episodes"), project.join("sources")] {
        walk(&root, &mut found);
    }
    found.sort();
    if limit > 0 && found.len() > limit {
        found.truncate(limit);
    }
    found
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirnames = Vec::new();
    let mut filenames = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            dirnames.push(path);
        } else if meta.is_file() {
            filenames.push(path);
        }
    }
    dirnames.sort();
    filenames.sort();
    for path in filenames {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".md") && name != "index.md" && name != "log.md" {
            found.push(path);
        }
    }
    for path in dirnames {
        walk(&path, found);
    }
}

fn raw_body(raw: &[u8]) -> Vec<u8> {
    if raw.starts_with(b"---\n") {
        if let Some(end) = find_from(raw, b"\n---", 4) {
            if let Some(newline) = find_from(raw, b"\n", end + 4) {
                return raw[newline + 1..].to_vec();
            }
            return Vec::new();
        }
    }
    raw.to_vec()
}

fn find_from(raw: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    raw.get(start..)
        .and_then(|tail| tail.windows(needle.len()).position(|window| window == needle))
        .map(|at| start + at)
}

fn raw_tokens(text: &[u8]) -> Vec<String> {
    static TOKENS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = TOKENS.get_or_init(|| Regex::new(r"[a-z0-9]+").expect("raw token pattern"));
    let lowered = String::from_utf8_lossy(text).to_lowercase();
    re.find_iter(&lowered).map(|m| m.as_str().to_string()).collect()
}

fn score_bm25(project: &Path, query: &str, bodies: &[(PathBuf, Vec<u8>)], scored: &mut Vec<(f64, String)>) {
    let query_terms: BTreeSet<String> = raw_tokens(query.as_bytes()).into_iter().collect();
    let docs: Vec<(PathBuf, Vec<String>)> = bodies
        .iter()
        .map(|(path, body)| (path.clone(), raw_tokens(body)))
        .collect();
    let count = docs.len();
    let average = if count == 0 {
        0.0
    } else {
        docs.iter().map(|(_, tokens)| tokens.len()).sum::<usize>() as f64 / count as f64
    };
    let mut frequency: HashMap<String, usize> = HashMap::new();
    for (_, tokens) in &docs {
        let unique: BTreeSet<&String> = tokens.iter().collect();
        for token in unique {
            *frequency.entry(token.clone()).or_insert(0) += 1;
        }
    }
    for (path, tokens) in &docs {
        if tokens.is_empty() {
            continue;
        }
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for token in tokens {
            *counts.entry(token.as_str()).or_insert(0) += 1;
        }
        let mut score = 0.0;
        for term in &query_terms {
            let tf = *counts.get(term.as_str()).unwrap_or(&0);
            if tf == 0 {
                continue;
            }
            let df = *frequency.get(term).unwrap_or(&0) as f64;
            let idf = (1.0 + (count as f64 - df + 0.5) / (df + 0.5)).ln();
            score += idf * tf as f64 * (K1 + 1.0)
                / (tf as f64 + K1 * (1.0 - B + B * tokens.len() as f64 / if average == 0.0 { 1.0 } else { average }));
        }
        if score > 0.0 {
            scored.push((score, rel_of(project, path)));
        }
    }
}

fn score_embed(opts: &RawOpts<'_>, bodies: &[(PathBuf, Vec<u8>)], scored: &mut Vec<(f64, String)>) -> Result<i32, String> {
    if opts.embedder.is_empty() || !is_executable(opts.embedder) {
        return Ok(69);
    }
    let cache = if opts.cache_dir.is_empty() {
        None
    } else {
        let dir = PathBuf::from(opts.cache_dir);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Some(dir)
    };
    let tmp = cache.clone().unwrap_or_else(|| PathBuf::from(std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into())));
    let query_file = tmp.join(format!(".raw-query.{}.md", std::process::id()));
    fs::write(&query_file, format!("{}\n", opts.query)).map_err(|e| e.to_string())?;
    let query_vector = embed(opts.embedder, &query_file);
    let _ = fs::remove_file(&query_file);
    let Some(query_vector) = query_vector else {
        return Ok(69);
    };
    for (path, body) in bodies {
        let digest = vault::hex_sha256(body);
        let cached = cache.as_ref().map(|dir| dir.join(format!("{digest}.vec")));
        let mut vector = None;
        if let Some(cached) = &cached {
            if cached.is_file() {
                if let Ok(text) = fs::read_to_string(cached) {
                    let parsed: Result<Vec<f64>, _> = text.split_whitespace().map(|v| v.parse::<f64>()).collect();
                    vector = parsed.ok();
                }
            }
        }
        if vector.is_none() {
            let body_file = tmp.join(format!(".raw-body.{}.md", std::process::id()));
            fs::write(&body_file, body).map_err(|e| e.to_string())?;
            let embedded = embed(opts.embedder, &body_file);
            let _ = fs::remove_file(&body_file);
            let Some(embedded) = embedded else {
                return Ok(69);
            };
            if let Some(cached) = &cached {
                let text = embedded.iter().map(|v| python_repr(*v)).collect::<Vec<_>>().join(" ");
                let _ = fs::write(cached, text);
            }
            vector = Some(embedded);
        }
        let score = cosine(&query_vector, vector.as_deref().unwrap_or(&[]));
        if score > 0.0 {
            scored.push((score, rel_of(opts.project, path)));
        }
    }
    Ok(0)
}

fn embed(embedder: &str, path: &Path) -> Option<Vec<f64>> {
    let mut child = Command::new(embedder);
    if embedder.ends_with("memthena-core") || embedder.contains("memthena-core-") {
        let cmd_name = env::var("MEMTHENA_CORE_EMBED_CMD").unwrap_or_else(|_| "lbembed".into());
        child.arg(cmd_name);
    }
    let mut child = child
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= Duration::from_secs(120) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }
    let mut stdout = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        use std::io::Read;
        let _ = pipe.read_to_end(&mut stdout);
    }
    let text = String::from_utf8_lossy(&stdout);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("vector:") {
            let parsed: Result<Vec<f64>, _> = rest.replace(',', " ").split_whitespace().map(|v| v.parse::<f64>()).collect();
            return parsed.ok();
        }
    }
    None
}

fn cosine(left: &[f64], right: &[f64]) -> f64 {
    if left.is_empty() || left.len() != right.len() {
        return 0.0;
    }
    let dot: f64 = left.iter().zip(right).map(|(a, b)| a * b).sum();
    let norm = left.iter().map(|a| a * a).sum::<f64>().sqrt() * right.iter().map(|b| b * b).sum::<f64>().sqrt();
    if norm == 0.0 {
        0.0
    } else {
        dot / norm
    }
}

fn rel_of(project: &Path, path: &Path) -> String {
    path.strip_prefix(project)
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn is_executable(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn python_repr(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e16 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}
