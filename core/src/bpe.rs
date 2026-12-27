use std::collections::HashMap;
use std::fs;
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

pub struct Tokenizer {
    vocab: HashMap<String, i64>,
    ranks: HashMap<(String, String), usize>,
    added: Vec<Added>,
    byte_char: [char; 256],
    pub cls: i64,
    pub sep: i64,
    pub pad: i64,
}

struct Added {
    content: String,
    id: i64,
    lstrip: bool,
    rstrip: bool,
}

impl Tokenizer {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let json = parse_json(&text).ok_or("tokenizer.json is not valid JSON")?;
        let model = json.get("model").ok_or("tokenizer model missing")?;
        let mut vocab = HashMap::new();
        if let Some(Json::Obj(items)) = model.get("vocab") {
            for (k, v) in items {
                if let Some(id) = v.as_i64() {
                    vocab.insert(k.clone(), id);
                }
            }
        }
        let mut ranks = HashMap::new();
        if let Some(Json::Arr(merges)) = model.get("merges") {
            for (i, merge) in merges.iter().enumerate() {
                let pair = match merge {
                    Json::Str(s) => s.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())),
                    Json::Arr(parts) if parts.len() == 2 => Some((parts[0].as_str().unwrap_or("").to_string(), parts[1].as_str().unwrap_or("").to_string())),
                    _ => None,
                };
                if let Some(pair) = pair {
                    ranks.insert(pair, i);
                }
            }
        }
        let mut added = Vec::new();
        if let Some(Json::Arr(items)) = json.get("added_tokens") {
            for item in items {
                let content = item.get("content").and_then(Json::as_str).unwrap_or("").to_string();
                let id = item.get("id").and_then(Json::as_i64).unwrap_or(-1);
                if !content.is_empty() && id >= 0 {
                    added.push(Added {
                        content,
                        id,
                        lstrip: matches!(item.get("lstrip"), Some(Json::Bool(true))),
                        rstrip: matches!(item.get("rstrip"), Some(Json::Bool(true))),
                    });
                }
            }
        }
        added.sort_by(|a, b| b.content.len().cmp(&a.content.len()).then(a.id.cmp(&b.id)));
        let mut byte_char = ['\0'; 256];
        for (b, ch) in bytes_to_unicode() {
            byte_char[b as usize] = ch;
        }
        let special = |name: &str, fallback: i64| -> i64 {
            json.get("post_processor")
                .and_then(|p| p.get("special_tokens"))
                .and_then(|s| s.get(name))
                .and_then(|t| t.get("ids"))
                .and_then(|ids| match ids {
                    Json::Arr(v) => v.first().and_then(Json::as_i64),
                    _ => None,
                })
                .unwrap_or(fallback)
        };
        Ok(Self {
            cls: special("[CLS]", 50281),
            sep: special("[SEP]", 50282),
            pad: special("[PAD]", 50283),
            vocab,
            ranks,
            added,
            byte_char,
        })
    }

    pub fn encode_pair(&self, a: &str, b: Option<&str>, max_len: usize, only_second: bool) -> Vec<i64> {
        let mut left = self.encode_raw(a);
        let mut right = b.map(|text| self.encode_raw(text)).unwrap_or_default();
        let specials = if b.is_some() { 3 } else { 2 };
        if only_second {
            let budget = max_len.saturating_sub(specials + left.len());
            if right.len() > budget {
                right.truncate(budget);
            }
            if left.len() + right.len() + specials > max_len {
                left.truncate(max_len.saturating_sub(specials + right.len()));
            }
        } else {
            while left.len() + right.len() + specials > max_len {
                if left.len() >= right.len() && !left.is_empty() {
                    left.pop();
                } else if !right.is_empty() {
                    right.pop();
                } else {
                    break;
                }
            }
        }
        let mut ids = Vec::with_capacity(left.len() + right.len() + specials);
        ids.push(self.cls);
        ids.extend(left);
        ids.push(self.sep);
        if b.is_some() {
            ids.extend(right);
            ids.push(self.sep);
        }
        ids
    }

    fn encode_raw(&self, text: &str) -> Vec<i64> {
        let text: String = text.nfc().collect();
        let mut ids = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if let Some((added, width)) = self.match_added(&chars, i) {
                ids.push(added);
                i += width;
                continue;
            }
            let mut j = i + 1;
            while j < chars.len() && self.match_added(&chars, j).is_none() {
                j += 1;
            }
            let piece: String = chars[i..j].iter().collect();
            ids.extend(self.encode_plain(&piece));
            i = j;
        }
        ids
    }

    fn match_added(&self, chars: &[char], at: usize) -> Option<(i64, usize)> {
        let rest: String = chars[at..].iter().collect();
        for added in &self.added {
            if rest.starts_with(&added.content) {
                let mut start = at;
                let mut width = added.content.chars().count();
                if added.lstrip {
                    while start > 0 && chars[start - 1].is_whitespace() {
                        start -= 1;
                        width += 1;
                    }
                    if start != at {
                        return None;
                    }
                }
                if added.rstrip {
                    let end = at + added.content.chars().count();
                    let mut extra = 0;
                    while end + extra < chars.len() && chars[end + extra].is_whitespace() {
                        extra += 1;
                    }
                    width += extra;
                }
                return Some((added.id, width));
            }
        }
        None
    }

    fn encode_plain(&self, text: &str) -> Vec<i64> {
        let mut ids = Vec::new();
        for piece in pretokenize(text) {
            let mut mapped = String::new();
            for b in piece.as_bytes() {
                mapped.push(self.byte_char[*b as usize]);
            }
            for token in self.bpe(&mapped) {
                if let Some(id) = self.vocab.get(&token) {
                    ids.push(*id);
                }
            }
        }
        ids
    }

    fn bpe(&self, piece: &str) -> Vec<String> {
        let mut symbols: Vec<String> = piece.chars().map(|c| c.to_string()).collect();
        while symbols.len() > 1 {
            let mut best = None;
            let mut best_i = 0;
            for i in 0..symbols.len() - 1 {
                if let Some(rank) = self.ranks.get(&(symbols[i].clone(), symbols[i + 1].clone())) {
                    if best.map(|b| *rank < b).unwrap_or(true) {
                        best = Some(*rank);
                        best_i = i;
                    }
                }
            }
            if best.is_none() {
                break;
            }
            let merged = format!("{}{}", symbols[best_i], symbols[best_i + 1]);
            symbols.splice(best_i..best_i + 2, [merged]);
        }
        symbols
    }
}

fn bytes_to_unicode() -> Vec<(u8, char)> {
    let mut bs: Vec<u32> = (b'!' as u32..=b'~' as u32)
        .chain(0xA1..=0xAC)
        .chain(0xAE..=0xFF)
        .collect();
    let mut cs = bs.clone();
    let mut n = 0;
    for b in 0..256u32 {
        if !bs.contains(&b) {
            bs.push(b);
            cs.push(256 + n);
            n += 1;
        }
    }
    bs.into_iter().zip(cs).map(|(b, c)| (b as u8, char::from_u32(c).unwrap())).collect()
}

fn pretokenize(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(width) = contraction(&chars, i) {
            out.push(chars[i..i + width].iter().collect());
            i += width;
            continue;
        }
        let start = i;
        let mut j = i;
        if chars[j] == ' ' && j + 1 < chars.len() && !chars[j + 1].is_whitespace() {
            j += 1;
        }
        if j < chars.len() && is_letter(chars[j]) {
            j += 1;
            while j < chars.len() && is_letter(chars[j]) {
                j += 1;
            }
            out.push(chars[start..j].iter().collect());
            i = j;
            continue;
        }
        j = i;
        if chars[j] == ' ' && j + 1 < chars.len() && chars[j + 1].is_numeric() {
            j += 1;
        }
        if j < chars.len() && chars[j].is_numeric() {
            j += 1;
            while j < chars.len() && chars[j].is_numeric() {
                j += 1;
            }
            out.push(chars[start..j].iter().collect());
            i = j;
            continue;
        }
        j = i;
        if chars[j] == ' ' && j + 1 < chars.len() && is_other(chars[j + 1]) {
            j += 1;
        }
        if j < chars.len() && is_other(chars[j]) {
            j += 1;
            while j < chars.len() && is_other(chars[j]) {
                j += 1;
            }
            out.push(chars[start..j].iter().collect());
            i = j;
            continue;
        }
        if chars[i].is_whitespace() {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && j - i > 1 {
                // \s+(?!\S): leave the last whitespace for the next token when a non-space follows.
                out.push(chars[i..j - 1].iter().collect());
                i = j - 1;
            } else {
                out.push(chars[i..j].iter().collect());
                i = j;
            }
            continue;
        }
        out.push(chars[i].to_string());
        i += 1;
    }
    out
}

fn contraction(chars: &[char], i: usize) -> Option<usize> {
    const FORMS: [&str; 7] = ["'s", "'t", "'re", "'ve", "'m", "'ll", "'d"];
    let rest: String = chars[i..].iter().collect();
    FORMS.iter().find(|form| rest.starts_with(*form)).map(|form| form.chars().count())
}

fn is_letter(ch: char) -> bool {
    ch.is_alphabetic()
}
fn is_other(ch: char) -> bool {
    !ch.is_whitespace() && !is_letter(ch) && !ch.is_numeric()
}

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
            Json::Num(n) => Some(*n as i64),
            _ => None,
        }
    }
}

fn parse_json(text: &str) -> Option<Json> {
    let mut p = Parser { b: text.as_bytes(), i: 0 };
    let value = p.value()?;
    p.skip();
    if p.i == p.b.len() { Some(value) } else { None }
}
struct Parser<'a> { b: &'a [u8], i: usize }
impl Parser<'_> {
    fn skip(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\n' | b'\r' | b'\t')) { self.i += 1; }
    }
    fn value(&mut self) -> Option<Json> {
        self.skip();
        match self.b.get(self.i)? {
            b'n' => self.lit(b"null", Json::Null),
            b't' => self.lit(b"true", Json::Bool(true)),
            b'f' => self.lit(b"false", Json::Bool(false)),
            b'"' => Some(Json::Str(self.string()?)),
            b'[' => self.array(),
            b'{' => self.object(),
            _ => self.number(),
        }
    }
    fn lit(&mut self, lit: &[u8], value: Json) -> Option<Json> {
        if self.b.get(self.i..self.i + lit.len()) == Some(lit) { self.i += lit.len(); Some(value) } else { None }
    }
    fn string(&mut self) -> Option<String> {
        self.i += 1;
        let mut out = String::new();
        while let Some(&b) = self.b.get(self.i) {
            self.i += 1;
            match b {
                b'"' => return Some(out),
                b'\\' => {
                    let esc = *self.b.get(self.i)?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
                            self.i += 4;
                            out.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
                        }
                        _ => return None,
                    }
                }
                _ => {
                    let start = self.i - 1;
                    let width = if b < 0x80 { 1 } else if b < 0xe0 { 2 } else if b < 0xf0 { 3 } else { 4 };
                    out.push_str(std::str::from_utf8(self.b.get(start..start + width)?).ok()?);
                    self.i = start + width;
                }
            }
        }
        None
    }
    fn number(&mut self) -> Option<Json> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') { self.i += 1; }
        while matches!(self.b.get(self.i), Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')) { self.i += 1; }
        let text = std::str::from_utf8(&self.b[start..self.i]).ok()?;
        Some(Json::Num(text.parse().ok()?))
    }
    fn array(&mut self) -> Option<Json> {
        self.i += 1;
        let mut items = Vec::new();
        self.skip();
        if self.b.get(self.i) == Some(&b']') { self.i += 1; return Some(Json::Arr(items)); }
        loop {
            items.push(self.value()?);
            self.skip();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => { self.i += 1; return Some(Json::Arr(items)); }
                _ => return None,
            }
        }
    }
    fn object(&mut self) -> Option<Json> {
        self.i += 1;
        let mut items = Vec::new();
        self.skip();
        if self.b.get(self.i) == Some(&b'}') { self.i += 1; return Some(Json::Obj(items)); }
        loop {
            self.skip();
            if self.b.get(self.i) != Some(&b'"') { return None; }
            let key = self.string()?;
            self.skip();
            if self.b.get(self.i) != Some(&b':') { return None; }
            self.i += 1;
            items.push((key, self.value()?));
            self.skip();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => { self.i += 1; return Some(Json::Obj(items)); }
                _ => return None,
            }
        }
    }
}
