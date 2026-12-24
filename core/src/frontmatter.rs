//! One YAML frontmatter reader for Memthena.
//! Fail closed on ambiguous headers: duplicate keys, bad merges, custom tags,
//! non-string keys, and unterminated fences.

use yaml_rust2::{Yaml, YamlLoader};

#[derive(Debug, Clone)]
pub struct Document {
    pub fields: Vec<(String, FieldValue)>,
    pub body: String,
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum FieldValue {
    Null,
    Bool(bool),
    Int(i64),
    Real(String),
    Text(String),
    List(Vec<FieldValue>),
    Map(Vec<(String, FieldValue)>),
}

impl FieldValue {
    pub fn as_text(&self) -> String {
        match self {
            FieldValue::Null => String::new(),
            FieldValue::Bool(true) => "true".to_string(),
            FieldValue::Bool(false) => "false".to_string(),
            FieldValue::Int(n) => n.to_string(),
            FieldValue::Real(s) | FieldValue::Text(s) => s.clone(),
            FieldValue::List(items) => items
                .iter()
                .map(FieldValue::as_text)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            FieldValue::Map(_) => String::new(),
        }
    }
}

#[derive(Debug)]
pub enum ParseError {
    Utf8,
    MissingFence,
    Yaml(String),
    NotMapping,
    Ambiguous(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Utf8 => write!(f, "not valid UTF-8"),
            ParseError::MissingFence => write!(f, "missing or unterminated YAML frontmatter"),
            ParseError::Yaml(msg) => write!(f, "malformed YAML: {msg}"),
            ParseError::NotMapping => write!(f, "frontmatter must be a YAML mapping"),
            ParseError::Ambiguous(msg) => write!(f, "ambiguous frontmatter: {msg}"),
        }
    }
}

/// Field lines for the CLI cache. Fenced records use the YAML reader.
/// Derived files without a fence keep the leading `key: value` lines.
pub fn field_lines(raw: &[u8]) -> Result<Vec<(String, String)>, ParseError> {
    let text = std::str::from_utf8(raw).map_err(|_| ParseError::Utf8)?;
    if opens_fence(text) {
        // Validate with the YAML reader, then emit the same single-line
        // values the CLI field reader already returns. Lists and maps stay
        // in their source text; callers parse that text themselves.
        parse_bytes(raw)?;
        return Ok(raw_header_fields(text));
    }
    Ok(derived_fields(text))
}

pub fn body_text(raw: &[u8]) -> Result<String, ParseError> {
    let text = std::str::from_utf8(raw).map_err(|_| ParseError::Utf8)?;
    if !opens_fence(text) {
        return Ok(text.to_string());
    }
    // Body extraction is the fence, not the YAML verdict. A closed fence still
    // yields the body when the header is ambiguous; an unterminated fence
    // yields an empty body, matching the previous reader.
    match split_fence(strip_bom(text)) {
        Ok((_, body)) => Ok(body.to_string()),
        Err(_) => Ok(String::new()),
    }
}

fn clean_field(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

fn opens_fence(text: &str) -> bool {
    let stripped = strip_bom(text);
    for line in stripped.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "..." || trimmed.starts_with('%') {
            continue;
        }
        return trimmed == "---";
    }
    false
}

fn raw_header_fields(text: &str) -> Vec<(String, String)> {
    let stripped = strip_bom(text);
    let Ok((header, _)) = split_fence(stripped) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in header.lines() {
        let Some(colon) = line.find(':') else {
            continue;
        };
        if colon == 0 {
            continue;
        }
        let key = line[..colon].to_string();
        let mut value = line[colon + 1..].trim().to_string();
        if value.starts_with('"') {
            value.remove(0);
        }
        if value.ends_with('"') {
            value.pop();
        }
        out.push((key, value));
    }
    out
}

fn derived_fields(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut started = false;
    for line in strip_bom(text).lines() {
        let trimmed = line.trim();
        if !started {
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "..." || trimmed.starts_with('%') {
                continue;
            }
            started = true;
        }
        if trimmed.is_empty() {
            break;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            break;
        };
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            break;
        }
        let mut value = value.trim().to_string();
        if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
            value = value[1..value.len() - 1].to_string();
        }
        out.push((key.to_string(), clean_field(&value)));
    }
    out
}

pub fn parse_bytes(raw: &[u8]) -> Result<Document, ParseError> {
    let text = std::str::from_utf8(raw).map_err(|_| ParseError::Utf8)?;
    parse_text(text, raw.to_vec())
}

/// Visibility reads a fenced record, and a derived file that has no fence.
/// An unfenced file keeps the leading YAML mapping. Body text after that
/// mapping is not part of the header.
pub fn parse_for_visibility(raw: &[u8]) -> Result<Document, ParseError> {
    let text = std::str::from_utf8(raw).map_err(|_| ParseError::Utf8)?;
    if opens_fence(text) || fence_after_preamble(text) {
        return parse_text(text, raw.to_vec());
    }
    let stripped = strip_bom(text);
    if unfenced_key_has_format_char(stripped) {
        return Err(ParseError::Ambiguous("format character in key".into()));
    }
    let header = unfenced_header(stripped);
    if unfenced_tail_has_disclosure(stripped, &header) {
        return Err(ParseError::Ambiguous("disclosure key after the header".into()));
    }
    if header.trim().is_empty() {
        return Ok(Document {
            fields: Vec::new(),
            body: text.to_string(),
            raw: raw.to_vec(),
        });
    }
    let doc = parse_header(&header, "", raw.to_vec())?;
    if null_disclosure_with_sequence(stripped, &doc) {
        return Err(ParseError::Ambiguous("null disclosure key followed by a sequence".into()));
    }
    Ok(doc)
}

fn null_disclosure_with_sequence(header: &str, doc: &Document) -> bool {
    let nulls: Vec<&str> = ["brain_principal", "brain_audience"]
        .into_iter()
        .filter(|key| matches!(doc.get(key), Some(FieldValue::Null)))
        .collect();
    if nulls.is_empty() {
        return false;
    }
    let mut seen = false;
    for line in header.lines() {
        if seen && (line.starts_with(' ') || line.starts_with('\t') || line.trim_start().starts_with('-')) {
            return true;
        }
        let probe = line.trim();
        let Some((key, value)) = probe.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches(|c| c == '"' || c == '\'');
        if nulls.contains(&key) && value.trim().is_empty() {
            seen = true;
        }
    }
    false
}

pub fn parse_text(text: &str, raw: Vec<u8>) -> Result<Document, ParseError> {
    let stripped = strip_bom(text);
    let (header, body) = split_fence(stripped)?;
    parse_header(header, body, raw)
}

fn parse_header(header: &str, body: &str, raw: Vec<u8>) -> Result<Document, ParseError> {
    if header_has_custom_tag(header) {
        return Err(ParseError::Ambiguous("custom YAML tag".into()));
    }
    let docs = YamlLoader::load_from_str(header).map_err(|err| ParseError::Yaml(err.to_string()))?;
    if docs.len() != 1 {
        return Err(ParseError::Ambiguous("multiple YAML documents".into()));
    }
    let yaml = expand_merges(&docs[0])?;
    let hash = yaml.as_hash().ok_or(ParseError::NotMapping)?;
    let mut fields = Vec::new();
    for (key, value) in hash {
        let name = key_name(key)?;
        if key_has_format_char(&name) {
            return Err(ParseError::Ambiguous("format character in key".into()));
        }
        fields.push((name, yaml_to_value(value)?));
    }
    Ok(Document {
        fields,
        body: body.to_string(),
        raw,
    })
}

fn fence_after_preamble(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('%') || trimmed == "..." {
            continue;
        }
        return trimmed == "---" || trimmed.starts_with("---");
    }
    false
}

fn unfenced_tail_has_disclosure(text: &str, header: &str) -> bool {
    let rest = text.get(header.len()..).unwrap_or("");
    rest.lines().any(|line| {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        trimmed.starts_with("brain_principal:")
            || trimmed.starts_with("brain_audience:")
            || trimmed.starts_with("\"brain_principal\"")
            || trimmed.starts_with("\"brain_audience\"")
    })
}

fn unfenced_header(text: &str) -> String {
    let mut block = Vec::new();
    let mut started = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !started {
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('%') || trimmed == "..." {
                continue;
            }
            started = true;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            block.push(line);
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented && !unfenced_header_line(trimmed) {
            break;
        }
        block.push(line);
    }
    block.join("\n")
}

fn unfenced_key_has_format_char(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some((key, _)) = trimmed.split_once(':') else {
            continue;
        };
        if key_has_format_char(key) {
            return true;
        }
    }
    false
}

fn unfenced_header_line(trimmed: &str) -> bool {
    if trimmed.starts_with('-') || trimmed.starts_with('?') || trimmed.starts_with(':') || trimmed.starts_with('{') || trimmed.starts_with('[') {
        return true;
    }
    let key = trimmed.split_once(':').map(|(key, _)| key.trim()).unwrap_or("");
    let key = key.trim_matches(|c| c == '"' || c == '\'');
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl Document {
    pub fn get(&self, name: &str) -> Option<&FieldValue> {
        self.fields.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    pub fn text(&self, name: &str) -> String {
        self.get(name).map(FieldValue::as_text).unwrap_or_default()
    }

    pub fn nested<'a>(&'a self, name: &str) -> Option<&'a FieldValue> {
        self.get(name)
    }

    pub fn text_alias(&self, name: &str, alias: &str) -> String {
        let primary = self.text(name);
        if !primary.is_empty() {
            primary
        } else if !alias.is_empty() {
            self.text(alias)
        } else {
            String::new()
        }
    }
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn split_fence(text: &str) -> Result<(&str, &str), ParseError> {
    let mut offset = 0usize;
    let mut opened = false;
    let mut header_start = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        if !opened {
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "..." || trimmed.starts_with('%') {
                offset += line.len();
                continue;
            }
            if trimmed != "---" {
                return Err(ParseError::MissingFence);
            }
            opened = true;
            offset += line.len();
            header_start = offset;
            continue;
        }
        if trimmed == "---" {
            let header = &text[header_start..offset];
            let body = &text[offset + line.len()..];
            return Ok((header, body));
        }
        offset += line.len();
    }
    let _ = header_start;
    Err(ParseError::MissingFence)
}

fn header_has_custom_tag(header: &str) -> bool {
    // Standard YAML tags stay allowed. Anything else is ambiguous.
    for token in header.split_whitespace() {
        if let Some(rest) = token.strip_prefix('!') {
            if rest.starts_with('!') {
                return true;
            }
            let tag = rest.trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            if !matches!(
                tag,
                "" | "str" | "int" | "float" | "bool" | "null" | "map" | "seq" | "binary" | "timestamp"
            ) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn key_name(key: &Yaml) -> Result<String, ParseError> {
    match key {
        Yaml::String(s) => Ok(s.clone()),
        Yaml::Integer(n) => Ok(n.to_string()),
        Yaml::Boolean(b) => Ok(if *b { "true" } else { "false" }.to_string()),
        Yaml::Real(s) => Ok(s.clone()),
        _ => Err(ParseError::Ambiguous("non-scalar mapping key".into())),
    }
}

fn key_has_format_char(name: &str) -> bool {
    name.chars().any(|c| {
        matches!(
            c,
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{00ad}'
        )
    })
}

pub fn fields_json(doc: &Document) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in doc.fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json_string(key, &mut out);
        out.push(':');
        json_value(value, &mut out);
    }
    out.push('}');
    out
}

pub fn document_json(doc: &Document) -> String {
    let mut out = String::from("{\"ok\":true,\"fields\":{");
    for (i, (key, value)) in doc.fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json_string(key, &mut out);
        out.push(':');
        json_value(value, &mut out);
    }
    out.push_str("},\"lines\":{");
    let raw = std::str::from_utf8(&doc.raw).unwrap_or("");
    for (i, (key, value)) in raw_header_fields(raw).into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json_string(&key, &mut out);
        out.push(':');
        json_string(&value, &mut out);
    }
    out.push_str("},\"body\":");
    json_string(&doc.body, &mut out);
    out.push('}');
    out
}

pub fn error_json(err: &ParseError) -> String {
    let mut out = String::from("{\"ok\":false,\"error\":");
    json_string(&err.to_string(), &mut out);
    out.push('}');
    out
}

fn json_value(value: &FieldValue, out: &mut String) {
    match value {
        FieldValue::Null => out.push_str("null"),
        FieldValue::Bool(true) => out.push_str("true"),
        FieldValue::Bool(false) => out.push_str("false"),
        FieldValue::Int(n) => out.push_str(&n.to_string()),
        FieldValue::Real(s) => {
            if json_number(s) {
                out.push_str(s);
            } else {
                json_string(s, out);
            }
        }
        FieldValue::Text(s) => json_string(s, out),
        FieldValue::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_value(item, out);
            }
            out.push(']');
        }
        FieldValue::Map(fields) => {
            out.push('{');
            for (i, (key, item)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_string(key, out);
                out.push(':');
                json_value(item, out);
            }
            out.push('}');
        }
    }
}

fn json_number(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut i = 0;
    if bytes[0] == b'-' {
        i = 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac {
            return false;
        }
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp {
            return false;
        }
    }
    i == bytes.len() && text.parse::<f64>().map(|n| n.is_finite()).unwrap_or(false)
}

fn json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn yaml_to_value(value: &Yaml) -> Result<FieldValue, ParseError> {
    Ok(match value {
        Yaml::Null | Yaml::BadValue => FieldValue::Null,
        Yaml::Boolean(b) => FieldValue::Bool(*b),
        Yaml::Integer(n) => FieldValue::Int(*n),
        Yaml::Real(s) => FieldValue::Real(s.clone()),
        Yaml::String(s) => FieldValue::Text(s.clone()),
        Yaml::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(yaml_to_value(item)?);
            }
            FieldValue::List(out)
        }
        Yaml::Hash(map) => {
            let mut fields = Vec::new();
            for (key, item) in map {
                fields.push((key_name(key)?, yaml_to_value(item)?));
            }
            FieldValue::Map(fields)
        }
        Yaml::Alias(_) => return Err(ParseError::Ambiguous("unresolved alias".into())),
    })
}

fn expand_merges(yaml: &Yaml) -> Result<Yaml, ParseError> {
    match yaml {
        Yaml::Hash(map) => {
            let mut merged = yaml_rust2::yaml::Hash::new();
            let mut explicit = yaml_rust2::yaml::Hash::new();
            for (key, value) in map {
                let key = expand_merges(key)?;
                let value = expand_merges(value)?;
                if matches!(&key, Yaml::String(s) if s == "<<") {
                    return Err(ParseError::Ambiguous("YAML merge key".into()));
                } else if explicit.insert(key, value).is_some() {
                    return Err(ParseError::Ambiguous("duplicate key after merge".into()));
                }
            }
            for (key, value) in explicit {
                merged.insert(key, value);
            }
            Ok(Yaml::Hash(merged))
        }
        Yaml::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(expand_merges(item)?);
            }
            Ok(Yaml::Array(out))
        }
        other => Ok(other.clone()),
    }
}
