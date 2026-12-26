use crate::bpe::Tokenizer;
use crate::onnx::{self, Session};
use crate::signals::py_round;
use regex::Regex;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

const HEADS: [&str; 5] = ["keep", "kind", "dup", "rel", "triage"];
const TRIAGE: [&str; 5] = ["answer", "procedure", "reference", "current_state", "other"];

fn redacted() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[redacted sha256:[0-9a-f]{12}\]").unwrap())
}
fn personal() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"health|clinical|medical|medication|privacy|private life|legal|lawyer|finance|financial|payment|tax\b|bank").unwrap())
}
fn hold_any() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"security|authenticat|credential|secret|password|private key|\bssh\b").unwrap())
}
fn sens_block() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?m)^(brain_)?sensitivity:\s*"?(restricted|private|owner-only|secret)"#).unwrap())
}
fn secret_meta() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)secret|credential|token|password|passwd|api[ _-]?key|apikey|private[ _-]?key|ssh|oauth|vault[ _-]?key").unwrap())
}
fn meta_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^(title|tags|brain_tags|brain_labels|brain_topic|brain_topic_labels):(.*)$").unwrap())
}
fn redaction_kind() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^brain_review_kind:\s*redaction").unwrap())
}

fn secret_any(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    contains_private_key(&lower)
        || find_pat(bytes, b"sk-")
        || find_aws(text)
        || find_github(&lower)
        || find_slack(&lower)
        || assignment_secret(&lower)
}

fn contains_private_key(lower: &str) -> bool {
    let Some(start) = lower.find("-----begin ") else { return false };
    let rest = &lower[start..];
    rest.contains("private key") && rest.contains("-----")
}

fn find_pat(bytes: &[u8], prefix: &[u8]) -> bool {
    let mut i = 0;
    while i + prefix.len() < bytes.len() {
        if bytes[i..].starts_with(prefix) {
            let mut n = 0;
            let mut j = i + prefix.len();
            if bytes[j..].starts_with(b"proj-") {
                j += 5;
            }
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-') {
                n += 1;
                j += 1;
            }
            if n >= 16 {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn find_aws(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 20 <= bytes.len() {
        if bytes[i..].starts_with(b"AKIA") && bytes[i + 4..i + 20].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return true;
        }
        i += 1;
    }
    false
}

fn find_github(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == b'g' && bytes[i + 1] == b'h' && matches!(bytes[i + 2], b'p' | b'o' | b'u' | b's' | b'r') && bytes[i + 3] == b'_' {
            let mut n = 0;
            let mut j = i + 4;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                n += 1;
                j += 1;
            }
            if n >= 20 {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn find_slack(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 6 < bytes.len() {
        if bytes[i..].starts_with(b"xox") && matches!(bytes[i + 3], b'b' | b'a' | b'p' | b'r' | b's') && bytes[i + 4] == b'-' {
            let mut n = 0;
            let mut j = i + 5;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-') {
                n += 1;
                j += 1;
            }
            if n >= 10 {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn assignment_secret(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let keys: [&[u8]; 8] = [b"api_key", b"api-key", b"apikey", b"secret", b"password", b"token", b"api key", b"api_key"];
    for key in keys {
        let mut start = 0;
        while let Some(rel) = lower[start..].find(std::str::from_utf8(key).unwrap()) {
            let at = start + rel;
            let mut j = at + key.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b':' || bytes[j] == b'=') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    j += 1;
                }
                let mut n = 0;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'.' | b'/' | b'+' | b'=' | b'-')) {
                    n += 1;
                    j += 1;
                }
                if n >= 16 {
                    return true;
                }
            }
            start = at + 1;
        }
    }
    false
}

fn malformed(text: &str) -> bool {
    if !text.starts_with("---") {
        return false;
    }
    let Some(rest) = text.strip_prefix("---\n") else { return true };
    let Some(end) = rest.find("\n---") else { return true };
    let after = &rest[end + 4..];
    if !(after.is_empty() || after.starts_with('\n')) {
        return true;
    }
    let body = &rest[..end];
    let key_re = Regex::new(r"(?m)^([A-Za-z_][A-Za-z0-9_]*):").unwrap();
    let keys: Vec<_> = key_re.captures_iter(body).map(|c| c[1].to_string()).collect();
    let mut seen = keys.clone();
    seen.sort();
    seen.dedup();
    keys.len() != seen.len()
}

pub fn model_ready() -> bool {
    load_bundled().is_ok()
}

pub fn onnx_active() -> bool {
    load_bundled().map(|model| model.onnx()).unwrap_or(false)
}

pub fn active_tag() -> String {
    load_bundled().map(|model| model.tag().to_string()).unwrap_or_else(|_| "none".into())
}

pub fn prob_pairs(head: &str, pairs: &[(String, Option<String>)]) -> Result<Vec<f64>, String> {
    let model = load_bundled()?;
    probs(&model, head, pairs)
}

pub fn protected(text: &str) -> bool {
    let low = text.to_lowercase();
    secret_any(text)
        || redacted().is_match(text)
        || sens_block().is_match(text)
        || personal().is_match(&low)
        || hold_any().is_match(&low)
        || redaction_kind().is_match(text)
        || meta_line().captures_iter(text).any(|c| secret_meta().is_match(&c[2]))
        || malformed(text)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn lin_features(a: &str, b: Option<&str>, dim: usize) -> Vec<usize> {
    let tok = Regex::new(r"[a-z0-9]+").unwrap();
    let ta: Vec<String> = tok.find_iter(&a.to_lowercase()).map(|m| m.as_str().to_string()).collect();
    let mut feats = Vec::new();
    for t in &ta {
        feats.push(format!("a:{t}"));
    }
    for pair in ta.windows(2) {
        feats.push(format!("a2:{}_{}", pair[0], pair[1]));
    }
    feats.push("bias".into());
    if let Some(b) = b {
        let tb: Vec<String> = tok.find_iter(&b.to_lowercase()).map(|m| m.as_str().to_string()).collect();
        let sa: std::collections::BTreeSet<_> = ta.iter().cloned().collect();
        let sb: std::collections::BTreeSet<_> = tb.iter().cloned().collect();
        for t in &tb {
            feats.push(format!("b:{t}"));
        }
        for t in sa.intersection(&sb) {
            feats.push(format!("s:{t}"));
        }
        let union = sa.union(&sb).count().max(1);
        let jac = sa.intersection(&sb).count() as f64 / union as f64;
        feats.push(format!("jac:{}", (jac * 10.0) as i32));
        let num = Regex::new(r"\d+").unwrap();
        let na: std::collections::BTreeSet<_> = num.find_iter(a).map(|m| m.as_str().to_string()).collect();
        let nb: std::collections::BTreeSet<_> = num.find_iter(b).map(|m| m.as_str().to_string()).collect();
        feats.push(if na == nb { "numeq".into() } else { "numdiff".into() });
    }
    let mut ids: Vec<usize> = feats.iter().map(|f| (crc32(f.as_bytes()) as usize) % dim).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

struct Lin {
    tag: String,
    dim: usize,
    cols: HashMap<String, usize>,
    temps: HashMap<String, f64>,
    scale: Vec<f64>,
    bias: Vec<f64>,
    weights: Vec<i8>,
    off: HashMap<String, usize>,
}

impl Lin {
    fn load(tag: &str, path: &Path) -> Result<Self, String> {
        let data = fs::read(path).map_err(|e| e.to_string())?;
        if data.len() < 10 || !data.starts_with(b"S1LIN\n") {
            return Err("not an s1lin file".into());
        }
        let hl = u32::from_le_bytes(data[6..10].try_into().unwrap()) as usize;
        let hdr = std::str::from_utf8(data.get(10..10 + hl).ok_or("truncated")?).map_err(|e| e.to_string())?;
        let dim = json_usize(hdr, "dim").ok_or("dim")?;
        let mut cols = HashMap::new();
        let mut temps = HashMap::new();
        for head in HEADS {
            cols.insert(head.to_string(), json_nested_usize(hdr, "cols", head).unwrap_or(0));
            temps.insert(head.to_string(), json_nested_f64(hdr, "temps", head).unwrap_or(1.0));
        }
        let count: usize = HEADS.iter().map(|h| cols[*h]).sum();
        let mut p = 10 + hl;
        let scale = read_f32s(&data, &mut p, count)?;
        let bias = read_f32s(&data, &mut p, count)?;
        let weights = data.get(p..p + count * dim).ok_or("truncated weights")?.iter().map(|b| *b as i8).collect();
        let mut off = HashMap::new();
        let mut o = 0;
        for head in HEADS {
            off.insert(head.to_string(), o);
            o += cols[head];
        }
        Ok(Self { tag: tag.to_string(), dim, cols, temps, scale, bias, weights, off })
    }

    fn logits(&self, head: &str, pairs: &[(String, Option<String>)]) -> Vec<Vec<f64>> {
        let o = self.off[head];
        let k = self.cols[head];
        let mut out = Vec::new();
        for (a, b) in pairs {
            let mut z: Vec<f64> = (0..k).map(|c| self.bias[o + c]).collect();
            for idx in lin_features(a, b.as_deref(), self.dim) {
                for c in 0..k {
                    z[c] += self.weights[(o + c) * self.dim + idx] as f64 * self.scale[o + c];
                }
            }
            out.push(z);
        }
        out
    }
}

fn read_f32s(data: &[u8], p: &mut usize, n: usize) -> Result<Vec<f64>, String> {
    let raw = data.get(*p..*p + 4 * n).ok_or("truncated floats")?;
    *p += 4 * n;
    Ok(raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64).collect())
}

fn json_usize(text: &str, key: &str) -> Option<usize> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)?;
    let rest = text[at + pat.len()..].trim_start().strip_prefix(':')?.trim_start();
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    num.parse().ok()
}

fn json_nested_usize(text: &str, obj: &str, key: &str) -> Option<usize> {
    let body = json_object(text, obj)?;
    json_usize(&body, key)
}

fn json_nested_f64(text: &str, obj: &str, key: &str) -> Option<f64> {
    let body = json_object(text, obj)?;
    let pat = format!("\"{key}\"");
    let at = body.find(&pat)?;
    let rest = body[at + pat.len()..].trim_start().strip_prefix(':')?.trim_start();
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == 'e' || *c == 'E' || *c == '+').collect();
    num.parse().ok()
}

fn json_object(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)?;
    let rest = &text[at + pat.len()..];
    let start = rest.find('{')?;
    let mut depth = 0;
    for (i, ch) in rest[start..].char_indices() {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Some(rest[start..start + i + 1].to_string());
            }
        }
    }
    None
}

fn models_dir() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("../models");
            if beside.is_dir() {
                return beside;
            }
        }
    }
    PathBuf::from("models")
}

fn user_models_dir() -> PathBuf {
    if let Ok(value) = env::var("MEMTHENA_S1_MODELS_DIR") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    let base = env::var("XDG_DATA_HOME").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| {
        let home = env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/.local/share")
    });
    PathBuf::from(base).join("llm-brain/models")
}

fn installed_32m() -> Option<PathBuf> {
    let mut dirs = vec![user_models_dir(), models_dir()];
    if let Ok(extra) = env::var("MEMTHENA_S1_MODELS_DIR") {
        if !extra.is_empty() {
            dirs.insert(0, PathBuf::from(extra));
        }
    }
    for dir in dirs {
        let cand = dir.join("memthena-s1-32m-int8");
        if cand.join("memthena-s1-32m.int8.onnx").is_file() && cand.join("meta.json").is_file() && cand.join("tokenizer/tokenizer.json").is_file() {
            return Some(cand);
        }
    }
    None
}

fn lin_path() -> Option<PathBuf> {
    let path = models_dir().join("memthena-s1-lin/memthena-s1-lin.s1lin");
    path.is_file().then_some(path)
}

struct Onnx {
    tag: String,
    session: Session,
    tok: Tokenizer,
    temps: HashMap<String, f64>,
    maxlen: usize,
}

enum Pred {
    Lin(Lin),
    Onnx(Onnx),
}

impl Onnx {
    fn open(tag: &str, dir: &Path, file: &str) -> Result<Self, String> {
        let threads = env::var("MEMTHENA_S1_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let session = Session::open(&dir.join(file), threads)?;
        let meta = fs::read_to_string(dir.join("meta.json")).map_err(|e| e.to_string())?;
        let mut temps = HashMap::new();
        for head in HEADS {
            temps.insert(head.to_string(), json_nested_f64(&meta, "temps", head).unwrap_or(1.0));
        }
        let tok = Tokenizer::load(&dir.join("tokenizer/tokenizer.json"))?;
        Ok(Self {
            tag: tag.to_string(),
            session,
            tok,
            temps,
            maxlen: json_usize(&meta, "maxlen").unwrap_or(256),
        })
    }

    fn logits(&self, head: &str, pairs: &[(String, Option<String>)]) -> Result<Vec<Vec<f64>>, String> {
        let width = match head {
            "kind" => 4,
            "triage" => 5,
            _ => 1,
        };
        let mut out = Vec::new();
        for chunk in pairs.chunks(32) {
            let encs: Vec<Vec<i64>> = chunk.iter().map(|(a, b)| self.tok.encode_pair(a, b.as_deref(), self.maxlen, false)).collect();
            let cols = encs.iter().map(Vec::len).max().unwrap_or(1);
            let mut ids = vec![0i64; encs.len() * cols];
            let mut mask = vec![0i64; encs.len() * cols];
            for (j, enc) in encs.iter().enumerate() {
                for (k, id) in enc.iter().enumerate() {
                    ids[j * cols + k] = *id;
                    mask[j * cols + k] = 1;
                }
            }
            let raw = self.session.run(&ids, &mask, encs.len(), cols, &[(head, width)])?;
            for j in 0..encs.len() {
                out.push((0..width).map(|n| raw[0][j * width + n] as f64).collect());
            }
        }
        Ok(out)
    }
}

impl Pred {
    fn onnx(&self) -> bool {
        matches!(self, Pred::Onnx(_))
    }
    fn tag(&self) -> &str {
        match self {
            Pred::Lin(model) => &model.tag,
            Pred::Onnx(model) => &model.tag,
        }
    }
    fn temp(&self, head: &str) -> f64 {
        match self {
            Pred::Lin(model) => *model.temps.get(head).unwrap_or(&1.0),
            Pred::Onnx(model) => *model.temps.get(head).unwrap_or(&1.0),
        }
    }
    fn logits(&self, head: &str, pairs: &[(String, Option<String>)]) -> Result<Vec<Vec<f64>>, String> {
        match self {
            Pred::Lin(model) => Ok(model.logits(head, pairs)),
            Pred::Onnx(model) => model.logits(head, pairs),
        }
    }
}

fn onnx_wanted() -> Option<PathBuf> {
    if env::var("MEMTHENA_S1_BACKEND").ok().as_deref() == Some("lin") {
        return None;
    }
    let dir = installed_32m()?;
    if onnx::s1_runtime_ready() {
        Some(dir)
    } else {
        None
    }
}

fn load_linear() -> Result<Pred, String> {
    let path = lin_path().ok_or("no bundled System One model")?;
    Ok(Pred::Lin(Lin::load("memthena-s1-lin", &path)?))
}

fn load_bundled() -> Result<Pred, String> {
    if let Some(dir) = onnx_wanted() {
        if let Ok(model) = Onnx::open("memthena-s1-32m-int8", &dir, "memthena-s1-32m.int8.onnx") {
            return Ok(Pred::Onnx(model));
        }
    }
    load_linear()
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x.max(-60.0).min(60.0)).exp())
}

fn softmax(z: &[f64]) -> Vec<f64> {
    let m = z.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let e: Vec<f64> = z.iter().map(|v| (v - m).exp()).collect();
    let s: f64 = e.iter().sum();
    e.into_iter().map(|v| v / s).collect()
}

fn probs(model: &Pred, head: &str, pairs: &[(String, Option<String>)]) -> Result<Vec<f64>, String> {
    let z = model.logits(head, pairs)?;
    let t = model.temp(head);
    if matches!(head, "keep" | "dup" | "rel") {
        Ok(z.into_iter().map(|v| sigmoid(v[0] / t)).collect())
    } else {
        Ok(z.into_iter().flat_map(|v| softmax(&v.iter().map(|x| x / t).collect::<Vec<_>>())).collect())
    }
}

pub fn review_adjust(payload: &str) -> String {
    let spec = env::var("MEMTHENA_S1_MODEL").unwrap_or_default();
    let enabled = !spec.is_empty() || env::var("MEMTHENA_S1").ok().as_deref() == Some("1");
    if !enabled {
        return String::new();
    }
    let model = match load_spec(&spec) {
        Ok(model) => model,
        Err(_) => return String::new(),
    };
    let threshold = env::var("MEMTHENA_S1_THRESHOLD").ok().and_then(|v| v.parse().ok()).unwrap_or(0.95);
    let project = json_string_field(payload, "project").unwrap_or_default();
    let records = if !project.is_empty() { review_neighbours(Path::new(&project)) } else { Vec::new() };
    let mut out = String::new();
    for item in json_items(payload) {
        if !item.tier.starts_with("AUTO") {
            continue;
        }
        let local = if records.is_empty() { Vec::new() } else { nearest(&item.body, &records) };
        let Some(verdict) = review_hook(&item.text, &model, threshold, &local) else { continue };
        if verdict.acts && verdict.keep.is_some_and(|k| k < 0.5) {
            out.push_str(&format!("{}\tWAIT\ts1-not-durable\n", item.id));
        } else if verdict.dup_acts {
            out.push_str(&format!("{}\tWAIT\ts1-possible-duplicate\n", item.id));
        }
    }
    out
}

fn load_spec(spec: &str) -> Result<Pred, String> {
    if spec.is_empty() || spec == "bundled" || spec == "1" {
        return load_bundled();
    }
    if let Some(rest) = spec.strip_prefix("lin:") {
        let mut parts = rest.splitn(2, ':');
        let tag = parts.next().unwrap_or("lin");
        let path = parts.next().ok_or("bad spec")?;
        return Ok(Pred::Lin(Lin::load(tag, Path::new(path))?));
    }
    if let Some(rest) = spec.strip_prefix("onnx:") {
        let mut parts = rest.splitn(3, ':');
        let tag = parts.next().unwrap_or("onnx");
        let dir = parts.next().ok_or("bad spec")?;
        let file = parts.next().ok_or("bad spec")?;
        return Ok(Pred::Onnx(Onnx::open(tag, Path::new(dir), file)?));
    }
    load_bundled()
}

struct Verdict {
    keep: Option<f64>,
    acts: bool,
    dup_acts: bool,
}

fn review_hook(raw: &str, model: &Pred, threshold: f64, neighbours: &[(String, String, String)]) -> Option<Verdict> {
    if protected(raw) {
        return None;
    }
    let lines: Vec<&str> = raw.split('\n').collect();
    if lines.first().copied() != Some("---") || !lines[1..].contains(&"---") {
        return None;
    }
    let end = lines[1..].iter().position(|l| *l == "---")? + 1;
    let mut seen = std::collections::HashSet::new();
    for line in &lines[1..end] {
        let Some(c) = line.find(':') else { continue };
        if c == 0 {
            continue;
        }
        let key = &line[..c];
        if !seen.insert(key.to_string()) && (key.starts_with("brain_") || key == "type" || key == "title") {
            return None;
        }
    }
    let meta_re = Regex::new(r#"(?m)^([a-z_]+):\s*"?(.*?)"?\s*$"#).unwrap();
    let mut meta = HashMap::new();
    if let Some(caps) = Regex::new(r"(?s)---\n(.*?)\n---\n?(.*)").unwrap().captures(raw) {
        for c in meta_re.captures_iter(&caps[1]) {
            meta.insert(c[1].to_string(), c[2].to_string());
        }
        let body = Regex::new(r"(?m)^#.*$").unwrap().replace(&caps[2], "").trim().to_string();
        let title = meta.get("title").cloned().unwrap_or_default();
        let typ = meta.get("type").cloned().unwrap_or_default();
        let mut verdict = Verdict { keep: None, acts: false, dup_acts: false };
        if model.onnx() {
            let text = format!(
                "[TYPE] {typ} [TITLE] {title} [META] review={} sens={} auth={} [BODY] {}",
                meta.get("brain_review_state").cloned().unwrap_or_default(),
                meta.get("brain_sensitivity").cloned().unwrap_or_default(),
                meta.get("brain_source_authority").cloned().unwrap_or_default(),
                body.chars().take(600).collect::<String>()
            );
            let p = probs(model, "keep", &[(text, None)]).ok()?.into_iter().next()?;
            verdict.keep = Some(p);
            verdict.acts = p.max(1.0 - p) >= threshold;
        }
        if !neighbours.is_empty() {
            let rt = format!("[TYPE] {typ} [TITLE] {title} [BODY] {}", body.chars().take(600).collect::<String>());
            let pairs: Vec<_> = neighbours.iter().map(|(_, t, b)| (rt.clone(), Some(format!("[TITLE] {t} [BODY] {}", b.chars().take(400).collect::<String>())))).collect();
            let ps = probs(model, "dup", &pairs).ok()?;
            if let Some(p) = ps.iter().copied().max_by(|a, b| a.partial_cmp(b).unwrap()) {
                verdict.dup_acts = p >= threshold;
            }
        }
        return Some(verdict);
    }
    None
}

fn review_neighbours(project: &Path) -> Vec<(String, String, String)> {
    let mut records = Vec::new();
    for sub in ["claims", "procedures", "references"] {
        let base = project.join("okf").join(sub);
        let Ok(entries) = fs::read_dir(&base) else { continue };
        let mut names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for name in names {
            let name = name.to_string_lossy();
            if !name.ends_with(".md") {
                continue;
            }
            let path = base.join(name.as_ref());
            if path.is_symlink() || !path.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            if protected(&text) {
                continue;
            }
            let mut title = String::new();
            let mut body = text.clone();
            if text.starts_with("---") {
                let lines: Vec<&str> = text.split('\n').collect();
                if let Some(end) = lines.iter().skip(1).position(|l| *l == "---") {
                    let end = end + 1;
                    for line in &lines[1..end] {
                        if let Some(rest) = line.strip_prefix("title:") {
                            title = rest.trim().trim_matches('"').to_string();
                        }
                    }
                    body = lines[end + 1..].join("\n");
                }
            }
            let body = Regex::new(r"(?m)^#.*$").unwrap().replace(&body, "").trim().to_string();
            records.push((name.trim_end_matches(".md").to_string(), title, body));
        }
    }
    records
}

fn nearest(text: &str, records: &[(String, String, String)]) -> Vec<(String, String, String)> {
    let word = Regex::new(r"[a-z0-9]{3,}").unwrap();
    let a: std::collections::BTreeSet<_> = word.find_iter(&text.to_lowercase()).map(|m| m.as_str().to_string()).collect();
    if a.is_empty() {
        return Vec::new();
    }
    let mut scored = Vec::new();
    for (rid, title, body) in records {
        let b: std::collections::BTreeSet<_> = word.find_iter(&format!("{title} {body}").to_lowercase()).map(|m| m.as_str().to_string()).collect();
        let j = a.intersection(&b).count() as f64 / a.union(&b).count().max(1) as f64;
        if j >= 0.2 {
            scored.push((j, rid.clone(), title.clone(), body.clone()));
        }
    }
    scored.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap().then(x.1.cmp(&y.1)));
    scored.into_iter().take(4).map(|(_, id, t, b)| (id, t, b)).collect()
}

struct Item {
    id: String,
    text: String,
    body: String,
    tier: String,
}

fn json_string_field(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)?;
    let rest = text[at + pat.len()..].trim_start().strip_prefix(':')?.trim_start();
    parse_json_string(rest)
}

fn parse_json_string(text: &str) -> Option<String> {
    let text = text.trim_start();
    if !text.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = text[1..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            _ => out.push(ch),
        }
    }
    None
}

fn json_items(payload: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let Some(at) = payload.find("\"items\"") else { return items };
    let rest = &payload[at..];
    for chunk in rest.split("{\"id\":").skip(1) {
        let id = parse_json_string(chunk.trim_start()).unwrap_or_default();
        let text = json_string_field(chunk, "text").unwrap_or_default();
        let body = json_string_field(chunk, "body").unwrap_or_default();
        let tier = json_string_field(chunk, "tier").unwrap_or_default();
        items.push(Item { id, text, body, tier });
    }
    items
}

fn decide_json(req: &str, model: &Pred) -> String {
    let started = Instant::now();
    let task = json_string_field(req, "task").unwrap_or_default().chars().take(384).collect::<String>();
    let mut answers = Vec::new();
    // Questions are answered in the order the linear fallback supports.
    if req.contains("\"triage\"") {
        let p = {
            let z = model.logits("triage", &[(format!("[TASK] {task}"), None)]).unwrap_or_default();
            let t = model.temp("triage");
            softmax(&z.first().cloned().unwrap_or_default().iter().map(|x| x / t).collect::<Vec<_>>())
        };
        let mut parts = Vec::new();
        let sum: f64 = p.iter().sum::<f64>().max(1e-12);
        let mut best = TRIAGE[0];
        let mut best_p = -1.0;
        for (i, name) in TRIAGE.iter().enumerate() {
            let v = py_round(p[i] / sum, 4);
            if v > best_p {
                best_p = v;
                best = name;
            }
            parts.push(format!("\"{name}\": {v:.4}"));
        }
        answers.push(format!("\"triage\": {{\"type\": \"choice\", \"choice\": \"{best}\", \"probabilities\": {{{}}}, \"confidence\": {best_p:.4}}}", parts.join(", ")));
    }
    for name in ["relevance_0", "relevance_1", "relevance_2", "relevance_3"] {
        if req.contains(&format!("\"{name}\"")) {
            let p = if model.onnx() { onnx_relevance(req, model, name, &task) } else { 1.0 };
            answers.push(format!("\"{name}\": {{\"type\": \"noul\", \"noul\": {p:.4}, \"probability\": {p:.4}}}"));
        }
    }
    let acting = if model.onnx() { "[\"dup\", \"keep\", \"rel\"]" } else { "[\"dup\"]" };
    let latency = py_round(started.elapsed().as_secs_f64() * 1000.0, 1);
    format!(
        "{{\"answers\": {{{}}}, \"model\": \"{}\", \"acting\": {acting}, \"advisory\": [\"kind\", \"triage\"], \"latency_ms\": {latency}}}",
        answers.join(", "),
        json_string_field(req, "model").unwrap_or_else(|| model.tag().to_string())
    )
}

fn onnx_relevance(req: &str, model: &Pred, name: &str, task: &str) -> f64 {
    let index = name.rsplit('_').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    let title = nth_field(req, "title", index).unwrap_or_default();
    let excerpt = nth_field(req, "excerpt", index).unwrap_or_default().chars().take(400).collect::<String>();
    let blob = format!("{title} {excerpt}");
    if protected(&blob) {
        return 0.0;
    }
    let pair = (format!("[TASK] {task}"), Some(format!("[TITLE] {title} [BODY] {excerpt}")));
    probs(model, "rel", &[pair]).ok().and_then(|v| v.first().copied()).map(|p| py_round(p, 4)).unwrap_or(0.0)
}

fn nth_field(text: &str, key: &str, index: usize) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut rest = text;
    for _ in 0..=index {
        let at = rest.find(&pat)?;
        rest = &rest[at + pat.len()..];
    }
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    parse_json_string(rest)
}

fn serve(spec: &str, port: u16) -> i32 {
    let model = match load_spec(spec) {
        Ok(model) => model,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let listener = match TcpListener::bind(("localhost", port)) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let mut buf = vec![0u8; 2 * 1024 * 1024];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
        let (code, payload) = if body.trim().is_empty() {
            (400, "{\"error\": \"bad request\"}".to_string())
        } else {
            (200, decide_json(body, &model))
        };
        let resp = format!("HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", payload.len());
        let _ = stream.write_all(resp.as_bytes());
    }
    0
}

pub fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("status") => {
            let installed = installed_32m().is_some();
            let linear = lin_path().is_some();
            let active = if onnx_wanted().is_some() {
                "memthena-s1-32m-int8"
            } else if linear {
                "memthena-s1-lin"
            } else {
                "none"
            };
            println!(
                "system_one_32m={} system_one_linear={} active={active}",
                if installed { "installed" } else { "absent" },
                if linear { "present" } else { "absent" }
            );
            0
        }
        Some("serve") => {
            let spec = args.get(1).map(String::as_str).filter(|s| !s.starts_with("--")).unwrap_or("bundled");
            let port = args.windows(2).find(|w| w[0] == "--port").and_then(|w| w[1].parse().ok()).unwrap_or(8790);
            serve(spec, port)
        }
        Some("review-adjust") => {
            let mut payload = String::new();
            let _ = std::io::stdin().read_to_string(&mut payload);
            print!("{}", review_adjust(&payload));
            0
        }
        Some("protected") => {
            let mut text = String::new();
            let _ = std::io::stdin().read_to_string(&mut text);
            if protected(&text) { 0 } else { 1 }
        }
        Some("prob") => {
            let head = args.get(1).map(String::as_str).unwrap_or("dup");
            let mut text = String::new();
            let _ = std::io::stdin().read_to_string(&mut text);
            let model = match load_bundled() {
                Ok(model) => model,
                Err(_) => return 1,
            };
            let pairs = parse_pairs(&text);
            let Ok(values) = probs(&model, head, &pairs) else { return 1 };
            for p in values {
                println!("{p}");
            }
            0
        }
        _ => {
            eprintln!("usage: memthena-core s1 status|serve|review-adjust|protected|prob");
            64
        }
    }
}

fn parse_pairs(text: &str) -> Vec<(String, Option<String>)> {
    // One pair per line: left<TAB>right, right empty means no second text.
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once('\t') {
            Some((a, b)) if !b.is_empty() => (a.to_string(), Some(b.to_string())),
            Some((a, _)) => (a.to_string(), None),
            None => (line.to_string(), None),
        })
        .collect()
}
