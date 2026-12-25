//! One YAML frontmatter reader for Memthena.
//! Fail closed on ambiguous headers: duplicate keys, bad merges, custom tags,
//! non-string keys, and unterminated fences.

use crate::vis_unicode::is_ignorable_key_char;
use std::collections::HashMap;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser, Tag};
use yaml_rust2::scanner::Marker;
use yaml_rust2::{Yaml, YamlLoader};

#[derive(Debug, Clone)]
pub struct Document {
    pub fields: Vec<(String, FieldValue)>,
    pub body: String,
    #[allow(dead_code)]
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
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
    if raw.contains(&0) {
        return Err(ParseError::Ambiguous("NUL byte in frontmatter".into()));
    }
    if opens_fence(text) {
        let doc = parse_bytes(raw)?;
        return document_field_lines(&doc);
    }
    reject_controls(raw)?;
    Ok(derived_fields(text))
}

fn document_field_lines(doc: &Document) -> Result<Vec<(String, String)>, ParseError> {
    let mut out = Vec::with_capacity(doc.fields.len());
    for (key, value) in &doc.fields {
        out.push((clean_field(key), field_line_value(value)?));
    }
    Ok(out)
}

fn field_line_value(value: &FieldValue) -> Result<String, ParseError> {
    match value {
        FieldValue::Null => Ok(String::new()),
        FieldValue::Bool(_) | FieldValue::Int(_) | FieldValue::Real(_) | FieldValue::Text(_) => {
            Ok(clean_field(&value.as_text()))
        }
        FieldValue::List(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    FieldValue::List(_) | FieldValue::Map(_) => parts.push(render_nested(item)),
                    _ => parts.push(clean_field(&item.as_text())),
                }
            }
            Ok(format!("[{}]", parts.join(", ")))
        }
        FieldValue::Map(_) => Ok(clean_field(&render_nested(value))),
    }
}

/// One line for a nested value, built only from the parsed document.
fn render_nested(value: &FieldValue) -> String {
    match value {
        FieldValue::List(items) => {
            let parts: Vec<String> = items.iter().map(render_nested).collect();
            format!("[{}]", parts.join(", "))
        }
        FieldValue::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(key, item)| format!("{}: {}", clean_field(key), render_nested(item)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        _ => clean_field(&value.as_text()),
    }
}

/// yaml-rust2 treats NUL as end of input, and other C0 bytes make the
/// header ambiguous. Tab, LF, and CR stay allowed.
pub fn reject_controls(raw: &[u8]) -> Result<(), ParseError> {
    for &byte in raw {
        if byte == 0 {
            return Err(ParseError::Ambiguous("NUL byte in frontmatter".into()));
        }
        if byte < 0x20 && byte != b'\t' && byte != b'\n' && byte != b'\r' {
            return Err(ParseError::Ambiguous("control character in frontmatter".into()));
        }
    }
    Ok(())
}

pub fn header_controls_ok(header: &str) -> bool {
    reject_controls(header.as_bytes()).is_ok()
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
        out.push((clean_field(key), clean_field(&value)));
    }
    out
}

pub fn parse_bytes(raw: &[u8]) -> Result<Document, ParseError> {
    if raw.contains(&0) {
        return Err(ParseError::Ambiguous("NUL byte in frontmatter".into()));
    }
    let text = std::str::from_utf8(raw).map_err(|_| ParseError::Utf8)?;
    parse_text(text, raw.to_vec())
}

pub fn parse_text(text: &str, raw: Vec<u8>) -> Result<Document, ParseError> {
    let stripped = strip_bom(text);
    let (header, body) = split_fence(stripped)?;
    parse_header(header, body, raw)
}

fn parse_header(header: &str, body: &str, raw: Vec<u8>) -> Result<Document, ParseError> {
    if !header_controls_ok(header) {
        return Err(ParseError::Ambiguous("control character in frontmatter".into()));
    }
    if header_has_custom_tag(header) {
        return Err(ParseError::Ambiguous("custom YAML tag".into()));
    }
    if alias_expansion_exceeds(header, 4096) {
        return Err(ParseError::Ambiguous("YAML alias expansion exceeds the limit".into()));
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
    let mut parser = Parser::new_from_str(header);
    let mut sink = TagSink { custom: false };
    if parser.load(&mut sink, true).is_err() {
        return false;
    }
    sink.custom
}

struct TagSink {
    custom: bool,
}

impl MarkedEventReceiver for TagSink {
    fn on_event(&mut self, ev: Event, _mark: Marker) {
        let tag = match ev {
            Event::Scalar(_, _, _, tag) | Event::SequenceStart(_, tag) | Event::MappingStart(_, tag) => tag,
            _ => None,
        };
        if tag.as_ref().is_some_and(tag_is_custom) {
            self.custom = true;
        }
    }
}

fn tag_is_custom(tag: &Tag) -> bool {
    let suffix = tag.suffix.as_str();
    let standard = matches!(
        suffix,
        "" | "str" | "int" | "float" | "bool" | "null" | "map" | "seq" | "binary" | "timestamp" | "merge"
    );
    match tag.handle.as_str() {
        "!!" => !standard || suffix.is_empty(),
        "!" => !suffix.is_empty() && !standard,
        _ => true,
    }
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
    name.chars().any(|c| is_ignorable_key_char(c) || (c.is_control() && c != '\t' && c != '\n' && c != '\r'))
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
    let lines = document_field_lines(doc).unwrap_or_default();
    for (i, (key, value)) in lines.into_iter().enumerate() {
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

/// Largest alias nesting or collection nesting the cost walk follows. The walk
/// is iterative, so this only bounds pathological inputs, and passing it fails
/// closed.
const ALIAS_DEPTH_LIMIT: usize = 256;
/// Largest number of YAML events an alias check walks. Far above any real
/// frontmatter; passing it fails closed.
const ALIAS_EVENT_LIMIT: usize = 1_000_000;
/// Wall-clock budget for one alias check. Passing it fails closed.
const ALIAS_TIME_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// True when resolving aliases would expand the header past `limit` nodes,
/// when the header nests deeper than the depth budget, when it holds more
/// events than the event budget, or when the check runs past its time budget.
/// Every budget fails closed. A parse error is left to the YAML loader.
pub(crate) fn alias_expansion_exceeds(header: &str, limit: usize) -> bool {
    let started = std::time::Instant::now();
    let mut parser = Parser::new_from_str(header);
    let mut sink = EventSink { events: Vec::new() };
    if parser.load(&mut sink, true).is_err() {
        return false;
    }
    if sink.events.len() > ALIAS_EVENT_LIMIT {
        return true;
    }
    let nodes = node_spans(&sink.events);
    let mut anchors = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.anchor > 0 {
            anchors.insert(node.anchor, index);
        }
    }
    // Memoised expansion cost per node. Each node is walked once, so a deep
    // alias chain costs O(nodes + edges) instead of expanding as a tree.
    let mut memo: Vec<Option<usize>> = vec![None; nodes.len()];
    let mut expanded = 0usize;
    for (index, node) in nodes.iter().enumerate() {
        if node.parent {
            continue;
        }
        let Some(cost) = expand_cost(index, &nodes, &anchors, &mut memo, limit, started) else {
            return true;
        };
        expanded = expanded.saturating_add(cost);
        if expanded > limit {
            return true;
        }
    }
    false
}

struct EventSink {
    events: Vec<Event>,
}

impl MarkedEventReceiver for EventSink {
    fn on_event(&mut self, ev: Event, _mark: Marker) {
        self.events.push(ev);
    }
}

struct NodeSpan {
    anchor: usize,
    alias: Option<usize>,
    children: Vec<usize>,
    parent: bool,
}

fn node_spans(events: &[Event]) -> Vec<NodeSpan> {
    let mut nodes = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for event in events {
        match event {
            Event::Scalar(_, _, anchor, _) => push_node(&mut nodes, &mut stack, *anchor, None),
            Event::Alias(anchor) => push_node(&mut nodes, &mut stack, 0, Some(*anchor)),
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                let index = nodes.len();
                nodes.push(NodeSpan {
                    anchor: *anchor,
                    alias: None,
                    children: Vec::new(),
                    parent: false,
                });
                if let Some(parent) = stack.last().copied() {
                    nodes[parent].children.push(index);
                    nodes[index].parent = true;
                }
                stack.push(index);
            }
            Event::SequenceEnd | Event::MappingEnd => {
                stack.pop();
            }
            _ => {}
        }
    }
    nodes
}

fn push_node(nodes: &mut Vec<NodeSpan>, stack: &mut [usize], anchor: usize, alias: Option<usize>) {
    let index = nodes.len();
    nodes.push(NodeSpan {
        anchor,
        alias,
        children: Vec::new(),
        parent: false,
    });
    if let Some(parent) = stack.last().copied() {
        nodes[parent].children.push(index);
        nodes[index].parent = true;
    }
}

enum Step {
    Enter(usize),
    Exit(usize),
}

/// Expansion cost of one node, memoised. `None` means fail closed: a missing
/// anchor, an alias cycle, or a depth or time budget exceeded. A cost above
/// `limit` is returned capped at `limit + 1`, which is enough for the caller
/// to reject and keeps the sums from growing without bound.
fn expand_cost(
    root: usize,
    nodes: &[NodeSpan],
    anchors: &HashMap<usize, usize>,
    memo: &mut [Option<usize>],
    limit: usize,
    started: std::time::Instant,
) -> Option<usize> {
    if let Some(cost) = memo.get(root).copied().flatten() {
        return Some(cost);
    }
    let cap = limit.saturating_add(1);
    let mut steps = vec![Step::Enter(root)];
    let mut active: Vec<usize> = Vec::new();
    let mut work = 0usize;
    while let Some(step) = steps.pop() {
        work += 1;
        if work % 4096 == 0 && started.elapsed() > ALIAS_TIME_BUDGET {
            return None;
        }
        match step {
            Step::Enter(index) => {
                if memo.get(index).copied().flatten().is_some() {
                    continue;
                }
                let node = nodes.get(index)?;
                if active.len() >= ALIAS_DEPTH_LIMIT {
                    return None;
                }
                if let Some(anchor) = node.alias {
                    let target = *anchors.get(&anchor)?;
                    if active.contains(&target) || active.contains(&index) {
                        return None;
                    }
                    active.push(index);
                    steps.push(Step::Exit(index));
                    steps.push(Step::Enter(target));
                    continue;
                }
                if active.contains(&index) {
                    return None;
                }
                active.push(index);
                steps.push(Step::Exit(index));
                for child in node.children.iter().rev() {
                    steps.push(Step::Enter(*child));
                }
            }
            Step::Exit(index) => {
                let node = nodes.get(index)?;
                let cost = if let Some(anchor) = node.alias {
                    let target = *anchors.get(&anchor)?;
                    memo.get(target).copied().flatten()?
                } else {
                    let mut cost = 1usize;
                    for child in &node.children {
                        let child_cost = memo.get(*child).copied().flatten()?;
                        cost = cost.saturating_add(child_cost).min(cap);
                    }
                    cost
                };
                memo[index] = Some(cost.min(cap));
                active.pop();
            }
        }
    }
    memo.get(root).copied().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_frontmatter_parses() {
        let raw = b"---\ntitle: NAS\nbrain_principal: alice\n---\nbody\n";
        let doc = parse_bytes(raw).expect("plain header");
        assert_eq!(doc.text("title"), "NAS");
        assert_eq!(doc.text("brain_principal"), "alice");
    }

    #[test]
    fn billion_laughs_fails_closed() {
        let mut header = String::from("a: &a [x, x, x, x, x, x, x, x, x]\n");
        let mut prev = 'a';
        for next in ['b', 'c', 'd', 'e', 'f', 'g'] {
            header.push_str(&format!("{next}: &{next} [*{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}]\n"));
            prev = next;
        }
        let raw = format!("---\n{header}---\nbody\n");
        assert!(parse_bytes(raw.as_bytes()).is_err());
    }

    #[test]
    fn small_alias_still_parses() {
        let raw = b"---\nbase: &b alice\nbrain_principal: *b\n---\nbody\n";
        let doc = parse_bytes(raw).expect("small alias");
        assert_eq!(doc.text("brain_principal"), "alice");
    }

    #[test]
    fn nul_in_frontmatter_fails_closed() {
        let raw = b"---\ntitle: Secret\0\nbrain_principal: alice\n---\nbody\n";
        assert!(parse_bytes(raw).is_err());
        assert!(field_lines(raw).is_err());
    }

    #[test]
    fn quoted_key_comes_from_the_parsed_document() {
        let raw = b"---\ntype: Fact\n\"brain_share_scope\": this-agent\n---\nbody\n";
        let lines = field_lines(raw).expect("quoted key");
        assert!(lines.iter().any(|(key, value)| key == "brain_share_scope" && value == "this-agent"));
        assert!(!lines.iter().any(|(key, _)| key.contains('"')));
    }

    #[test]
    fn field_lines_keep_the_top_level_value() {
        let raw = b"---\nnotes: |\n  brain_owner_only: false\n  brain_sensitivity: internal\nbrain_owner_only: true\nbrain_sensitivity: private\nmeta:\n  brain_owner_only: false\n---\nbody\n";
        let lines = field_lines(raw).expect("shadow header");
        assert!(lines.iter().any(|(key, value)| key == "brain_owner_only" && value == "true"));
        assert!(lines.iter().any(|(key, value)| key == "brain_sensitivity" && value == "private"));
        assert!(!lines.iter().any(|(key, value)| key == "brain_owner_only" && value == "false"));
        let nested = b"---\nsources: [{resource: \"fixture\"}]\ngenerated: {by: \"human:test\", at: \"2026-09-01T00:00:00Z\"}\nbrain_owner_only: true\n---\nbody\n";
        let lines = field_lines(nested).expect("flow collections");
        assert!(lines.iter().any(|(key, value)| key == "brain_owner_only" && value == "true"));
        assert!(lines.iter().any(|(key, _)| key == "sources"));
    }

    #[test]
    fn field_line_keys_cannot_break_framing() {
        let raw = b"---\ntype: Fact\n\"bad\\nkey\\twith\\ttab\": val1\ntitle: real\n---\nbody\n";
        let lines = field_lines(raw).expect("escaped key");
        assert_eq!(lines.len(), 3);
        for (key, value) in &lines {
            assert!(!key.contains(['\t', '\n', '\r']));
            assert!(!value.contains(['\t', '\n', '\r']));
        }
    }

    #[test]
    fn flow_custom_tag_is_ambiguous() {
        let raw = b"---\ntitle: {!custom a: 1}\n---\nbody\n";
        assert!(parse_bytes(raw).is_err());
    }

    fn alias_bomb(levels: usize, width: usize) -> String {
        let mut header = format!("a0: &a0 [{}]\n", vec!["x"; width].join(", "));
        for level in 1..levels {
            let refs = vec![format!("*a{}", level - 1); width].join(", ");
            header.push_str(&format!("a{level}: &a{level} [{refs}]\n"));
        }
        format!("---\n{header}title: bomb\n---\nbody\n")
    }

    #[test]
    fn deep_alias_bombs_fail_closed_quickly() {
        for levels in [10usize, 12, 20, 30, 60] {
            let raw = alias_bomb(levels, 9);
            let started = std::time::Instant::now();
            assert!(parse_bytes(raw.as_bytes()).is_err(), "{levels}-level bomb parsed");
            assert!(field_lines(raw.as_bytes()).is_err(), "{levels}-level bomb emitted fields");
            assert!(started.elapsed() < std::time::Duration::from_secs(2), "{levels}-level bomb was slow");
        }
    }

    #[test]
    fn alias_cycle_and_deep_nesting_fail_closed() {
        let cycle = b"---\na: &a [*a]\n---\nbody\n";
        assert!(alias_expansion_exceeds(std::str::from_utf8(cycle).unwrap(), 4096) || parse_bytes(cycle).is_err());
        let mut deep = String::from("---\nk: ");
        deep.push_str(&"[".repeat(400));
        deep.push_str(&"]".repeat(400));
        deep.push_str("\n---\nbody\n");
        let started = std::time::Instant::now();
        let _ = parse_bytes(deep.as_bytes());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    /// Small deterministic generator (xorshift) so the property test is
    /// reproducible without extra crates.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % bound as u64) as usize
        }
    }

    /// Builds a random alias graph where every anchor only refers to earlier
    /// anchors, plus an independent tree-expansion reference that is only run
    /// on graphs whose expansion stays small.
    fn random_alias_graph(rng: &mut Rng) -> (String, Vec<Vec<usize>>, Vec<usize>) {
        let levels = 1 + rng.next(16);
        let mut lines = Vec::new();
        let mut refs: Vec<Vec<usize>> = Vec::new();
        let mut leaves: Vec<usize> = Vec::new();
        for level in 0..levels {
            let width = 1 + rng.next(9);
            let mut items = Vec::new();
            let mut level_refs = Vec::new();
            let mut level_leaves = 0usize;
            for _ in 0..width {
                if level > 0 && rng.next(4) != 0 {
                    let target = rng.next(level);
                    items.push(format!("*a{target}"));
                    level_refs.push(target);
                } else {
                    items.push("x".to_string());
                    level_leaves += 1;
                }
            }
            lines.push(format!("a{level}: &a{level} [{}]", items.join(", ")));
            refs.push(level_refs);
            leaves.push(level_leaves);
        }
        (format!("---\n{}\n---\nbody\n", lines.join("\n")), refs, leaves)
    }

    /// Reference expansion, walking the alias graph as a tree. Mirrors the
    /// checker's accounting: a sequence costs 1 plus its children, a leaf
    /// scalar costs 1, and an alias costs whatever its target expands to.
    fn tree_cost(level: usize, refs: &[Vec<usize>], leaves: &[usize]) -> u128 {
        let mut cost = 1u128 + leaves[level] as u128;
        for target in &refs[level] {
            cost += tree_cost(*target, refs, leaves);
        }
        cost
    }

    #[test]
    fn alias_cost_matches_tree_expansion_on_generated_graphs() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut rejected = 0;
        let mut accepted = 0;
        for _ in 0..400 {
            let (raw, refs, leaves) = random_alias_graph(&mut rng);
            let header_start = 4;
            let header_end = raw.len() - "---\nbody\n".len();
            let header = &raw[header_start..header_end];
            let started = std::time::Instant::now();
            let exceeds = alias_expansion_exceeds(header, 4096);
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
            // Reference: sum over top-level nodes. Each top-level value is the
            // anchored sequence; the key scalar adds one node per entry.
            // Root mapping, plus for each entry its key scalar and its value.
            let mut total = 1u128;
            for level in 0..refs.len() {
                total += 1 + tree_cost(level, &refs, &leaves);
                if total > 200_000 {
                    break;
                }
            }
            if total > 200_000 {
                // Too large for the tree reference; the checker must still
                // reject it quickly.
                assert!(exceeds, "huge graph accepted: {raw}");
                rejected += 1;
                continue;
            }
            if total <= 4096 {
                assert!(!exceeds, "graph of cost {total} rejected: {raw}");
                assert!(parse_bytes(raw.as_bytes()).is_ok(), "small graph failed to parse: {raw}");
                accepted += 1;
            } else {
                assert!(exceeds, "bomb accepted (cost {total}): {raw}");
                assert!(parse_bytes(raw.as_bytes()).is_err());
                rejected += 1;
            }
        }
        // Explicit deep and wide bombs of 10 or more levels.
        for (levels, width) in [(10usize, 9usize), (12, 9), (16, 4), (24, 3), (11, 2)] {
            let raw = alias_bomb(levels, width);
            let header = &raw[4..raw.len() - "---\nbody\n".len()];
            let started = std::time::Instant::now();
            let exceeds = alias_expansion_exceeds(header, 4096);
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
            if levels >= 10 && width >= 3 {
                assert!(exceeds, "{levels}x{width} bomb accepted");
                rejected += 1;
            }
        }
        assert!(accepted > 20, "accepted {accepted}");
        assert!(rejected > 20, "rejected {rejected}");
    }

    #[test]
    fn rtl_override_in_key_fails_closed() {
        let raw = "---\ntitle: RTL\nbrain_\u{202e}principal: alice\n---\nbody\n";
        assert!(parse_bytes(raw.as_bytes()).is_err());
    }
}
