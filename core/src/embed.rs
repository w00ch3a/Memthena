use crate::embed_unicode::{CC_CF, MN, PUNCT, ZS};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

struct Model {
    hdr_model: String,
    dim: usize,
    vocab: HashMap<String, usize>,
    scale: Vec<f64>,
    quant: String,
    rows: Vec<u8>,
    row_bytes: usize,
    unk: usize,
    maxtok: usize,
}

fn in_ranges(cp: u32, ranges: &[(u32, u32)]) -> bool {
    ranges.binary_search_by(|&(lo, hi)| {
        if cp < lo {
            std::cmp::Ordering::Greater
        } else if cp > hi {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    }).is_ok()
}

fn f16(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let frac = (bits & 0x3ff) as u32;
    let out = if exp == 0 {
        if frac == 0 {
            sign << 31
        } else {
            let mut mant = frac;
            let mut e = 127 - 15 + 1;
            while mant & 0x400 == 0 {
                mant <<= 1;
                e -= 1;
            }
            mant &= 0x3ff;
            (sign << 31) | ((e as u32) << 23) | (mant << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xff << 23) | (frac << 13)
    } else {
        (sign << 31) | ((exp + 127 - 15) << 23) | (frac << 13)
    };
    f32::from_bits(out)
}

fn load(path: &Path) -> Result<Model, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    if !data.starts_with(b"LBEMB1\n") {
        return Err("not an lbembed file".into());
    }
    if data.len() < 15 {
        return Err("not an lbembed file".into());
    }
    let hl = u32::from_le_bytes(data[7..11].try_into().unwrap()) as usize;
    let vl = u32::from_le_bytes(data[11..15].try_into().unwrap()) as usize;
    let mut p = 15;
    let header = std::str::from_utf8(data.get(p..p + hl).ok_or("truncated model")?).map_err(|e| e.to_string())?;
    p += hl;
    let vocab_text = std::str::from_utf8(data.get(p..p + vl).ok_or("truncated model")?).map_err(|e| e.to_string())?;
    p += vl;
    let hdr = serde_json_lite::parse(header)?;
    let vocab_size = hdr.get("vocab_size").and_then(|v| v.as_usize()).ok_or("vocab_size")?;
    let dim = hdr.get("dim").and_then(|v| v.as_usize()).ok_or("dim")?;
    let vocab_list: Vec<&str> = vocab_text.split('\n').collect();
    let mut vocab = HashMap::new();
    for (i, token) in vocab_list.iter().enumerate() {
        vocab.insert((*token).to_string(), i);
    }
    let scale_bytes = vocab_size * 2;
    let scale_raw = data.get(p..p + scale_bytes).ok_or("truncated scales")?;
    p += scale_bytes;
    let mut scale = Vec::with_capacity(vocab_size);
    for chunk in scale_raw.chunks_exact(2) {
        scale.push(f16(u16::from_le_bytes([chunk[0], chunk[1]])) as f64);
    }
    let quant = hdr.get("quant").and_then(|v| v.as_str()).unwrap_or("int8").to_string();
    let row_bytes = if quant == "int8" {
        dim
    } else if quant == "int4" {
        (dim + 1) / 2
    } else {
        return Err(format!("unsupported lbembed quantisation: {quant}"));
    };
    let rows = data.get(p..p + vocab_size * row_bytes).ok_or("truncated rows")?.to_vec();
    let unk_name = hdr.get("unk").and_then(|v| v.as_str()).unwrap_or("[UNK]");
    let unk = *vocab.get(unk_name).unwrap_or(&1);
    let maxtok = hdr.get("max_tokens").and_then(|v| v.as_usize()).unwrap_or(512);
    let hdr_model = hdr.get("model").and_then(|v| v.as_str()).unwrap_or("lbembed-v1").to_string();
    Ok(Model { hdr_model, dim, vocab, scale, quant, rows, row_bytes, unk, maxtok })
}

fn is_punct(ch: char) -> bool {
    let cp = ch as u32;
    if (33..=47).contains(&cp) || (58..=64).contains(&cp) || (91..=96).contains(&cp) || (123..=126).contains(&cp) {
        return true;
    }
    in_ranges(cp, PUNCT)
}

fn is_cjk(cp: u32) -> bool {
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2A6DF).contains(&cp)
        || (0x2A700..=0x2B73F).contains(&cp)
        || (0x2B740..=0x2B81F).contains(&cp)
        || (0x2B820..=0x2CEAF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0x2F800..=0x2FA1F).contains(&cp)
}

fn basic(text: &str) -> Vec<String> {
    let mut out = String::new();
    for ch in text.chars() {
        let cp = ch as u32;
        if cp == 0 || cp == 0xFFFD || (in_ranges(cp, CC_CF) && ch != '\t' && ch != '\n' && ch != '\r') {
            continue;
        }
        if ch == '\t' || ch == '\n' || ch == '\r' || in_ranges(cp, ZS) {
            out.push(' ');
            continue;
        }
        if is_cjk(cp) {
            out.push(' ');
            out.push(ch);
            out.push(' ');
            continue;
        }
        out.push(ch);
    }
    let lowered = out.to_lowercase();
    let stripped: String = lowered.nfd().filter(|ch| !in_ranges(*ch as u32, MN)).collect();
    let mut toks = Vec::new();
    for word in stripped.split_whitespace() {
        let mut cur = String::new();
        for ch in word.chars() {
            if is_punct(ch) {
                if !cur.is_empty() {
                    toks.push(std::mem::take(&mut cur));
                }
                toks.push(ch.to_string());
            } else {
                cur.push(ch);
            }
        }
        if !cur.is_empty() {
            toks.push(cur);
        }
    }
    toks
}

impl Model {
    fn wordpiece(&self, word: &str) -> Vec<usize> {
        let chars: Vec<char> = word.chars().collect();
        if chars.len() > 100 {
            return vec![self.unk];
        }
        let mut ids = Vec::new();
        let mut start = 0;
        while start < chars.len() {
            let mut end = chars.len();
            let mut cur = None;
            while start < end {
                let piece: String = chars[start..end].iter().collect();
                let sub = if start == 0 { piece } else { format!("##{piece}") };
                if let Some(&id) = self.vocab.get(&sub) {
                    cur = Some(id);
                    break;
                }
                end -= 1;
            }
            let Some(id) = cur else { return vec![self.unk] };
            ids.push(id);
            start = end;
        }
        ids
    }

    fn token_ids(&self, text: &str, limit: usize) -> Vec<usize> {
        let mut ids = Vec::new();
        for word in basic(text) {
            ids.extend(self.wordpiece(&word));
            if ids.len() >= limit {
                break;
            }
        }
        ids.into_iter().take(limit).filter(|&id| id > 4).collect()
    }

    fn row(&self, i: usize) -> Vec<f64> {
        let s = self.scale[i];
        if self.quant == "int8" {
            let base = i * self.dim;
            return self.rows[base..base + self.dim].iter().map(|&b| (b as i8) as f64 * s).collect();
        }
        let base = i * self.row_bytes;
        let mut out = Vec::with_capacity(self.dim + 1);
        for &b in &self.rows[base..base + self.row_bytes] {
            out.push(((b & 15) as i32 - 8) as f64 * s);
            out.push(((b >> 4) as i32 - 8) as f64 * s);
        }
        out.truncate(self.dim);
        out
    }

    fn embed_ids(&self, ids: &[usize]) -> Vec<f64> {
        let mut acc = vec![0.0f64; self.dim];
        if self.quant != "int8" {
            for &i in ids {
                for (k, x) in self.row(i).into_iter().enumerate() {
                    acc[k] += x;
                }
            }
        } else {
            for &i in ids {
                let s = self.scale[i];
                let base = i * self.dim;
                for k in 0..self.dim {
                    acc[k] += (self.rows[base + k] as i8) as f64 * s;
                }
            }
        }
        let n = acc.iter().map(|x| x * x).sum::<f64>().sqrt();
        let n = if n == 0.0 { 1.0 } else { n };
        acc.into_iter().map(|x| x / n).collect()
    }

    fn chunks(&self, text: &str, size: usize, overlap: usize, max_chunks: usize) -> Vec<Vec<usize>> {
        let size = size.max(1).min(self.maxtok);
        let overlap = overlap.min(size - 1);
        let step = size - overlap;
        let ids = self.token_ids(text, size + step * (max_chunks.saturating_sub(1)));
        if ids.len() <= size {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut start = 0;
        while start < ids.len() && out.len() < max_chunks {
            let end = (start + size).min(ids.len());
            out.push(ids[start..end].to_vec());
            if start + size >= ids.len() {
                break;
            }
            start += step;
        }
        out
    }
}

fn strip_frontmatter(text: &str) -> &str {
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let after = &rest[end + 4..];
            if let Some(nl) = after.find('\n') {
                return &after[nl + 1..];
            }
            return "";
        }
    }
    text
}

fn env_int(name: &str, default: usize) -> Result<usize, String> {
    let raw = env::var(name).unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(default);
    }
    if !raw.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("lbembed: {name} must be a whole number, got {raw:?}"));
    }
    raw.parse::<usize>().map_err(|_| format!("lbembed: {name} must be a whole number, got {raw:?}"))
}

fn fmt_vec(vec: &[f64]) -> String {
    vec.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(" ")
}

fn embed_file(model: &Model, path: &str) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let text = strip_frontmatter(&text);
    let vector = model.embed_ids(&model.token_ids(text, model.maxtok));
    let mut out = vec![
        format!("model: {}", model.hdr_model),
        format!("dimensions: {}", model.dim),
        format!("vector: {}", fmt_vec(&vector)),
    ];
    let size = env_int("LBEMBED_CHUNK_TOKENS", 0)?;
    if size > 0 {
        let overlap = env_int("LBEMBED_CHUNK_OVERLAP", size.min(model.maxtok) / 4)?;
        let max_chunks = env_int("LBEMBED_CHUNK_MAX", 64)?.max(1);
        for ids in model.chunks(text, size, overlap, max_chunks) {
            out.push(format!("chunk: {}", fmt_vec(&model.embed_ids(&ids))));
        }
    }
    Ok(out.join("\n") + "\n")
}

fn default_model() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("lbembed-v2-int4.bin");
            if beside.is_file() {
                return beside;
            }
            let models = dir.join("../models/lbembed-v2-int4.bin");
            if models.is_file() {
                return models;
            }
        }
    }
    PathBuf::from("lbembed-v2-int4.bin")
}

fn model_path() -> PathBuf {
    match env::var("LBEMBED_MODEL") {
        Ok(value) if !value.is_empty() => PathBuf::from(value),
        _ => default_model(),
    }
}

pub fn run(args: &[String]) -> i32 {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        eprintln!("usage: lbembed FILE | lbembed --batch PATHS");
        return 64;
    }
    let model = match load(&model_path()) {
        Ok(model) => model,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    if args[0] == "--stdin" {
        if args.len() != 1 {
            eprintln!("usage: lbembed FILE | lbembed --batch PATHS");
            return 64;
        }
        let mut text = String::new();
        if io::Read::read_to_string(&mut io::stdin(), &mut text).is_err() {
            return 1;
        }
        let vector = model.embed_ids(&model.token_ids(&text, model.maxtok));
        let line = vector.iter().map(|x| format!("{x:.17}")).collect::<Vec<_>>().join(" ");
        println!("{line}");
        return 0;
    }
    if args[0] == "--batch" {
        if args.len() != 2 {
            eprintln!("usage: lbembed --batch PATHS");
            return 64;
        }
        let file = match fs::File::open(&args[1]) {
            Ok(file) => file,
            Err(err) => {
                eprintln!("{err}");
                return 1;
            }
        };
        let mut stdout = io::stdout();
        for line in io::BufReader::new(file).lines() {
            let path = match line {
                Ok(path) => path,
                Err(err) => {
                    eprintln!("{err}");
                    return 1;
                }
            };
            if path.is_empty() {
                continue;
            }
            let body = match embed_file(&model, &path) {
                Ok(body) => body,
                Err(err) => {
                    eprintln!("{err}");
                    return 1;
                }
            };
            let _ = write!(stdout, "path: {path}\n{body}end:\n");
        }
        return 0;
    }
    if args.len() != 1 {
        eprintln!("usage: lbembed FILE | lbembed --batch PATHS");
        return 64;
    }
    match embed_file(&model, &args[0]) {
        Ok(body) => {
            print!("{body}");
            0
        }
        Err(err) => {
            if err.starts_with("lbembed:") {
                eprintln!("{err}");
                // Python SystemExit with a string exits 1.
                1
            } else {
                eprintln!("{err}");
                1
            }
        }
    }
}

// Minimal JSON reader for the model header. The header is a small object of
// strings and integers written by the model builder.
mod serde_json_lite {
    use std::collections::HashMap;

    pub enum Value {
        Str(String),
        Num(usize),
        Other,
    }

    impl Value {
        pub fn as_str(&self) -> Option<&str> {
            match self {
                Value::Str(s) => Some(s),
                _ => None,
            }
        }
        pub fn as_usize(&self) -> Option<usize> {
            match self {
                Value::Num(n) => Some(*n),
                _ => None,
            }
        }
    }

    pub struct Object(HashMap<String, Value>);
    impl Object {
        pub fn get(&self, key: &str) -> Option<&Value> {
            self.0.get(key)
        }
    }

    pub fn parse(text: &str) -> Result<Object, String> {
        let bytes = text.as_bytes();
        let mut i = 0;
        skip(bytes, &mut i);
        if bytes.get(i) != Some(&b'{') {
            return Err("model header is not an object".into());
        }
        i += 1;
        let mut map = HashMap::new();
        loop {
            skip(bytes, &mut i);
            if bytes.get(i) == Some(&b'}') {
                break;
            }
            let key = parse_string(bytes, &mut i)?;
            skip(bytes, &mut i);
            if bytes.get(i) != Some(&b':') {
                return Err("model header is missing a colon".into());
            }
            i += 1;
            skip(bytes, &mut i);
            let value = parse_value(bytes, &mut i)?;
            map.insert(key, value);
            skip(bytes, &mut i);
            match bytes.get(i) {
                Some(&b',') => i += 1,
                Some(&b'}') => break,
                _ => return Err("model header is truncated".into()),
            }
        }
        Ok(Object(map))
    }

    fn skip(bytes: &[u8], i: &mut usize) {
        while matches!(bytes.get(*i), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            *i += 1;
        }
    }

    fn parse_string(bytes: &[u8], i: &mut usize) -> Result<String, String> {
        if bytes.get(*i) != Some(&b'"') {
            return Err("model header string expected".into());
        }
        *i += 1;
        let mut out = String::new();
        while let Some(&b) = bytes.get(*i) {
            *i += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *bytes.get(*i).ok_or("truncated escape")?;
                    *i += 1;
                    out.push(match esc {
                        b'"' | b'\\' | b'/' => esc as char,
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        _ => return Err("unsupported escape".into()),
                    });
                }
                _ => out.push(b as char),
            }
        }
        Err("unterminated string".into())
    }

    fn parse_value(bytes: &[u8], i: &mut usize) -> Result<Value, String> {
        match bytes.get(*i) {
            Some(&b'"') => Ok(Value::Str(parse_string(bytes, i)?)),
            Some(b) if b.is_ascii_digit() => {
                let start = *i;
                while bytes.get(*i).is_some_and(|b| b.is_ascii_digit()) {
                    *i += 1;
                }
                let n = std::str::from_utf8(&bytes[start..*i]).unwrap().parse().unwrap_or(0);
                Ok(Value::Num(n))
            }
            Some(&b't') | Some(&b'f') | Some(&b'n') | Some(&b'[') | Some(&b'{') | Some(&b'-') => {
                // Skip values the embedder does not read.
                let mut depth = 0i32;
                let mut in_str = false;
                while let Some(&b) = bytes.get(*i) {
                    *i += 1;
                    if in_str {
                        if b == b'\\' {
                            *i += 1;
                        } else if b == b'"' {
                            in_str = false;
                        }
                        continue;
                    }
                    match b {
                        b'"' => in_str = true,
                        b'[' | b'{' => depth += 1,
                        b']' | b'}' => {
                            if depth == 0 {
                                *i -= 1;
                                break;
                            }
                            depth -= 1;
                        }
                        b',' if depth == 0 => {
                            *i -= 1;
                            break;
                        }
                        _ => {}
                    }
                }
                Ok(Value::Other)
            }
            _ => Err("model header value expected".into()),
        }
    }
}
