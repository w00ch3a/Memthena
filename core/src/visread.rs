//! Visibility reader. One decision for every caller.
//! Ambiguous records stay hidden. Merge keys, a disclosure key after prose,
//! an unparsable fence, and a fence hidden behind a BOM all fail closed.

use crate::frontmatter::{key_name, yaml_to_value, Document, FieldValue};
use crate::vis_unicode::{is_cf, is_ignorable_key_char};
use crate::visibility::{self, Caller};
use regex::Regex;
use std::collections::{HashSet, VecDeque};
use std::sync::OnceLock;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser, Tag};
use yaml_rust2::scanner::{Marker, TScalarStyle};
use yaml_rust2::{Yaml, YamlLoader};

const DISCLOSURE_KEYS: [&str; 8] = [
    "brain_principal",
    "brain_audience",
    "brain_sensitivity",
    "sensitivity",
    "brain_owner_only",
    "brain_share_scope",
    "brain_share_owner",
    "brain_share_agent",
];

/// Header fields for sources-meta. Ambiguous headers match no caller.
pub fn sources_header(raw: &[u8]) -> (bool, Document) {
    let empty = Document {
        fields: Vec::new(),
        body: String::new(),
        raw: raw.to_vec(),
    };
    let Ok(text) = std::str::from_utf8(raw) else {
        return (true, empty);
    };
    if hidden_bom_fence(text) || dots_comment_preamble(text) || prefixed_key_line(text) || unfenced_header_merge(text) {
        return (true, empty);
    }
    match visibility_document(text, raw) {
        Some(doc) => (false, doc),
        None => (true, empty),
    }
}

/// Derived-file metadata. Visibility may hide a file whose reference keys
/// still have to be read, so this reader stays more permissive than file_visible.
pub fn derived_meta(raw: &[u8]) -> Document {
    let empty = Document {
        fields: Vec::new(),
        body: String::new(),
        raw: raw.to_vec(),
    };
    let Ok(text) = std::str::from_utf8(raw) else {
        return empty;
    };
    if let Ok(doc) = crate::frontmatter::parse_bytes(raw) {
        return doc;
    }
    if opens_frontmatter_fence(text) {
        let stripped = strip_frontmatter_preamble(text);
        if stripped != text {
            return crate::frontmatter::parse_text(stripped, raw.to_vec()).unwrap_or(empty);
        }
    }
    let (block, _, started) = unfenced_header_block(text, true);
    if started {
        if let Some(yaml) = yaml_mapping_or_none(&block) {
            if let Some(doc) = yaml_document(&yaml, raw) {
                return doc;
            }
        }
    }
    Document {
        fields: derived_ref_lines(text),
        body: String::new(),
        raw: raw.to_vec(),
    }
}

fn yaml_document(yaml: &Yaml, raw: &[u8]) -> Option<Document> {
    let hash = yaml.as_hash()?;
    let mut fields = Vec::new();
    for (key, value) in hash {
        let name = key_name(key).ok()?;
        let field = yaml_to_value(value).unwrap_or(FieldValue::Text(String::new()));
        fields.push((name, field));
    }
    Some(Document {
        fields,
        body: String::new(),
        raw: raw.to_vec(),
    })
}

fn derived_ref_lines(text: &str) -> Vec<(String, FieldValue)> {
    let mut fields = Vec::new();
    let mut started = false;
    for raw in text.lines() {
        let line = normalize_preamble_line(raw);
        if !started && (line.starts_with('%') || dots_line(&line) || line.starts_with('#')) {
            continue;
        }
        if line.is_empty() {
            if started {
                break;
            }
            continue;
        }
        started = true;
        if let Some((key, value)) = derived_ref_line(&line) {
            fields.push((key, FieldValue::Text(value)));
            continue;
        }
        if plain_key_line(&line) {
            continue;
        }
        break;
    }
    fields
}

fn derived_ref_line(line: &str) -> Option<(String, String)> {
    const KEYS: [&str; 5] = [
        "brain_evidence_refs",
        "brain_source_ref",
        "brain_corroborating_sources",
        "brain_association_a",
        "brain_association_b",
    ];
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    if !KEYS.contains(&key) {
        return None;
    }
    let value = value.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    Some((key.to_string(), value))
}

fn plain_key_line(line: &str) -> bool {
    let Some((key, _)) = line.split_once(':') else {
        return false;
    };
    let key = key.trim();
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

pub fn file_visible(raw: &[u8], caller: &Caller<'_>) -> bool {
    visible_history(raw, caller, None)
}

/// The CLI stores "none" for an omitted principal; "" means unattributed.
pub(crate) fn decode_principal(stored: &str) -> &str {
    if stored == "none" { "" } else { stored }
}

/// file_visible, plus an attribution gate for ranking history. An admitted
/// unattributed document is judged by the same rule without the sentinel.
pub(crate) fn visible_history(raw: &[u8], caller: &Caller<'_>, admits: Option<&dyn Fn(&str) -> bool>) -> bool {
    let Ok(text) = std::str::from_utf8(raw) else {
        return false;
    };
    if raw.contains(&0) {
        return false;
    }
    if opens_frontmatter_fence(text) {
        let stripped = strip_frontmatter_preamble(text);
        if let Some((header, _)) = split_fenced(stripped) {
            if !crate::frontmatter::header_controls_ok(header) {
                return false;
            }
        }
    } else if !crate::frontmatter::header_controls_ok(text) {
        return false;
    }
    if hidden_bom_fence(text) || dots_comment_preamble(text) || prefixed_key_line(text) {
        return false;
    }
    let Some(mut doc) = visibility_document(text, raw) else {
        return false;
    };
    if let Some(admits) = admits {
        if visibility::security_shape_ambiguous(&doc) { return false; }
        let stored = decode_principal(&doc.text("brain_principal")).to_string();
        if !admits(&stored) { return false; }
        if stored.is_empty() { doc.fields.retain(|(key, _)| key != "brain_principal"); }
    }
    // A merge key in the leading unfenced header is ambiguous to the Python
    // reader, which hides every named and strict caller. A merge after prose
    // stays visible to the principal it resolves to.
    if unfenced_header_merge(text) && (!caller.principal.is_empty() || caller.strict) {
        return false;
    }
    if (caller.principal.is_empty() && !caller.strict) || has_disclosure_field(&doc) {
        return visibility::disclosed(&doc, raw, caller);
    }
    if unfenced_merge_without_disclosure(text) {
        return false;
    }
    visibility::disclosed(&doc, raw, caller)
}

fn unfenced_header_merge(text: &str) -> bool {
    if opens_frontmatter_fence(text) {
        return false;
    }
    let (block, _, _) = unfenced_header_block(text, false);
    if block.is_empty() {
        return false;
    }
    scan_events(&(block.join("\n") + "\n")).merge
}

fn has_disclosure_field(doc: &Document) -> bool {
    ["brain_principal", "brain_audience", "brain_sensitivity", "sensitivity", "brain_owner_only", "brain_share_scope"]
        .iter()
        .any(|key| doc.get(key).is_some())
}

fn unfenced_merge_without_disclosure(text: &str) -> bool {
    if opens_frontmatter_fence(text) {
        return false;
    }
    let (lines, _, _) = alias_key_lines(text);
    scan_events(&(lines.join("\n") + "\n")).merge
}

fn visibility_document(text: &str, raw: &[u8]) -> Option<Document> {
    if opens_frontmatter_fence(text) {
        let stripped = strip_frontmatter_preamble(text);
        let (header, body) = split_fenced(stripped)?;
        if header_has_merge_key(header) || header_has_custom_tag(header) {
            return None;
        }
        let yaml = load_mapping(header, true)?;
        if meta_key_has_format_char(&yaml) || meta_key_has_padded_disclosure(&yaml) {
            return None;
        }
        return document_from_yaml(&yaml, body, raw);
    }
    let (meta, ambiguous) = unfenced_header(text);
    if ambiguous {
        return None;
    }
    let meta = meta?;
    if fence_after_non_header_lines(text) || later_fence_line(text) {
        return None;
    }
    if meta_key_has_format_char(&meta) || meta_key_has_padded_disclosure(&meta) {
        return None;
    }
    document_from_yaml(&meta, "", raw)
}

fn document_from_yaml(yaml: &Yaml, body: &str, raw: &[u8]) -> Option<Document> {
    let hash = yaml.as_hash()?;
    let mut fields = Vec::new();
    for (key, value) in hash {
        let name = key_name(key).ok()?;
        if key_has_ignorable(&name)
            || name.chars().any(|ch| ch.is_control() && ch != '\t' && ch != '\n' && ch != '\r')
        {
            return None;
        }
        fields.push((name, yaml_to_value(value).ok()?));
    }
    Some(Document {
        fields,
        body: body.to_string(),
        raw: raw.to_vec(),
    })
}

fn key_has_ignorable(name: &str) -> bool {
    name.chars().any(is_ignorable_key_char)
}

fn strip_ignorable(text: &str) -> String {
    text.chars().filter(|ch| !is_ignorable_key_char(*ch)).collect()
}

fn strip_cf(text: &str) -> String {
    text.chars().filter(|ch| !is_cf(*ch)).collect()
}

fn normalize_preamble_line(line: &str) -> String {
    let mut current = line.to_string();
    loop {
        let stripped = current.trim();
        let chars: Vec<char> = stripped.chars().collect();
        let mut start = 0usize;
        let mut end = chars.len();
        while start < end && is_cf(chars[start]) {
            start += 1;
        }
        while end > start && is_cf(chars[end - 1]) {
            end -= 1;
        }
        let next: String = chars[start..end].iter().collect::<String>().trim().to_string();
        if next == current {
            return next;
        }
        current = next;
    }
}

fn preamble_line(norm: &str) -> bool {
    norm.is_empty()
        || norm.starts_with('#')
        || norm.starts_with('%')
        || dots_line(norm)
}

fn prefixed_key_line(text: &str) -> bool {
    if opens_frontmatter_fence(text) {
        return false;
    }
    // A single leading file BOM is a preamble, not a prefixed key. A BOM or
    // other format character immediately before a later key still hides the file.
    let rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in rest.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.chars().next().is_some_and(is_ignorable_key_char) && trimmed.contains(':') {
            return true;
        }
    }
    false
}

fn dots_comment_preamble(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('%') || trimmed == "..." {
            continue;
        }
        return trimmed.starts_with("...");
    }
    false
}

fn dots_line(norm: &str) -> bool {
    norm == "..." || norm.starts_with("... ") || norm.starts_with("...\t") || norm.starts_with("...#")
}

fn frontmatter_preamble_end(text: &str) -> Option<usize> {
    for (index, line) in text.lines().enumerate() {
        let stripped = normalize_preamble_line(line);
        if preamble_line(&stripped) {
            continue;
        }
        return if stripped.starts_with("---") { Some(index) } else { None };
    }
    None
}

fn opens_frontmatter_fence(text: &str) -> bool {
    frontmatter_preamble_end(text).is_some()
}

fn hidden_bom_fence(text: &str) -> bool {
    let mut rest = text;
    let mut leading_bom = false;
    if let Some(stripped) = rest.strip_prefix('\u{feff}') {
        rest = stripped;
        leading_bom = true;
    }
    for (index, line) in rest.lines().enumerate() {
        if line.chars().any(is_cf) {
            return true;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('%') || dots_line(trimmed) {
            continue;
        }
        let _ = (index, leading_bom);
        return false;
    }
    false
}

fn strip_frontmatter_preamble(text: &str) -> &str {
    let Some(index) = frontmatter_preamble_end(text) else {
        return text;
    };
    if index == 0 {
        let first = text.lines().next().unwrap_or("");
        if normalize_preamble_line(first) == first.trim_end_matches(['\r', '\n']) && first.starts_with("---") {
            return text;
        }
    }
    let mut offset = 0usize;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i == index {
            let body = line.trim_end_matches(['\r', '\n']);
            let fence_at = body.find("---").unwrap_or(0);
            return &text[offset + fence_at..];
        }
        offset += line.len();
    }
    text
}

fn split_fenced(text: &str) -> Option<(&str, &str)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end_matches(['\r', '\n']).trim() != "---" {
        return None;
    }
    let header_start = first.len();
    let mut offset = header_start;
    for line in lines {
        if line.trim_end_matches(['\r', '\n']).trim() == "---" {
            return Some((&text[header_start..offset], &text[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn header_has_merge_key(header: &str) -> bool {
    event_flags(header).merge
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
        if let Some(tag) = tag {
            let suffix = tag.suffix.as_str();
            let standard = matches!(
                suffix,
                "" | "str" | "int" | "float" | "bool" | "null" | "map" | "seq" | "binary" | "timestamp" | "merge"
            );
            let custom = match tag.handle.as_str() {
                "!!" => !standard || suffix.is_empty(),
                "!" => !suffix.is_empty() && !standard,
                _ => true,
            };
            if custom {
                self.custom = true;
            }
        }
    }
}

#[derive(Clone)]
struct YamlLoad {
    value: Option<Yaml>,
    duplicate: bool,
    ok: bool,
}

fn rewrite_alias_colons(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '*' && (i == 0 || matches!(chars[i - 1], ' ' | '\t' | '\n' | '[' | '{' | ',' | '?' | '-' | ':')) {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '-') {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && chars[j] == ':' {
                out.extend(chars[i..j].iter());
                out.push(' ');
                out.push(':');
                i = j + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn has_plain_value_scalar(text: &str) -> bool {
    let flags = scan_events(text);
    flags.events.iter().any(|(event, _)| {
        matches!(event, Event::Scalar(value, TScalarStyle::Plain, _, None) if value == "=")
    })
}

fn merge_key_names(text: &str) -> HashSet<String> {
    let flags = scan_events(text);
    let mut names = HashSet::new();
    let mut stack: Vec<(char, bool)> = Vec::new();
    for (event, _) in &flags.events {
        match event {
            Event::DocumentStart => stack = vec![('d', false)],
            Event::Scalar(value, style, _, tag) => {
                if let Some((kind, expecting)) = stack.last() {
                    if *kind == 'm' && *expecting && scalar_is_merge(value, *style, tag) {
                        names.insert(value.clone());
                    }
                }
                node_done(&mut stack);
            }
            Event::Alias(_) => node_done(&mut stack),
            Event::SequenceStart(_, _) => {
                stack.push(('s', false));
            }
            Event::MappingStart(_, _) => {
                stack.push(('m', true));
            }
            Event::SequenceEnd | Event::MappingEnd => {
                stack.pop();
                node_done(&mut stack);
            }
            _ => {}
        }
    }
    names
}

fn load_yaml(text: &str) -> YamlLoad {
    if !crate::frontmatter::header_controls_ok(text) {
        return YamlLoad { value: None, duplicate: false, ok: false };
    }
    let text = rewrite_alias_colons(text);
    if has_plain_value_scalar(&text) || crate::frontmatter::alias_expansion_exceeds(&text, 4096) {
        return YamlLoad { value: None, duplicate: false, ok: false };
    }
    match YamlLoader::load_from_str(&text) {
        Ok(docs) if docs.len() == 1 => YamlLoad {
            value: Some(docs.into_iter().next().unwrap_or(Yaml::Null)),
            duplicate: false,
            ok: true,
        },
        Ok(_) => YamlLoad { value: None, duplicate: false, ok: false },
        Err(err) => {
            let msg = err.to_string();
            YamlLoad {
                value: None,
                duplicate: msg.contains("duplicated key"),
                ok: false,
            }
        }
    }
}

fn load_mapping(header: &str, expand_merge: bool) -> Option<Yaml> {
    let loaded = load_yaml(header);
    if !loaded.ok {
        return None;
    }
    let mut value = loaded.value?;
    if expand_merge {
        value = expand_merges_named(&value, &merge_key_names(header))?;
    } else if yaml_has_merge_key(&value) || !merge_key_names(header).is_empty() {
        return None;
    }
    let hash = value.as_hash()?;
    if !hash.keys().all(|key| matches!(key, Yaml::String(_))) {
        return None;
    }
    Some(value)
}

fn yaml_has_merge_key(value: &Yaml) -> bool {
    match value {
        Yaml::Hash(map) => map.iter().any(|(key, item)| {
            matches!(key, Yaml::String(name) if name == "<<") || yaml_has_merge_key(item)
        }),
        Yaml::Array(items) => items.iter().any(yaml_has_merge_key),
        _ => false,
    }
}

fn expand_merges_named(value: &Yaml, merge_names: &HashSet<String>) -> Option<Yaml> {
    match value {
        Yaml::Hash(map) => {
            let mut merged = yaml_rust2::yaml::Hash::new();
            let mut explicit = yaml_rust2::yaml::Hash::new();
            for (key, item) in map {
                let key = expand_merges_named(key, merge_names)?;
                let item = expand_merges_named(item, merge_names)?;
                let merge = matches!(&key, Yaml::String(name) if merge_names.contains(name));
                if merge {
                    merge_into(&mut merged, &item)?;
                } else if explicit.insert(key, item).is_some() {
                    return None;
                }
            }
            for (key, item) in explicit {
                merged.insert(key, item);
            }
            Some(Yaml::Hash(merged))
        }
        Yaml::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(expand_merges_named(item, merge_names)?);
            }
            Some(Yaml::Array(out))
        }
        other => Some(other.clone()),
    }
}

fn merge_into(target: &mut yaml_rust2::yaml::Hash, value: &Yaml) -> Option<()> {
    match value {
        Yaml::Hash(map) => {
            for (key, item) in map {
                if !target.contains_key(key) {
                    target.insert(key.clone(), item.clone());
                }
            }
            Some(())
        }
        Yaml::Array(items) => {
            for item in items {
                merge_into(target, item)?;
            }
            Some(())
        }
        Yaml::Null => Some(()),
        _ => None,
    }
}

fn unfenced_key_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^(?:[^\s#\-?:,\[\]{}'"!&*|>%@`][^:]*|"[^"\n]*"|'[^'\n]*')\s*:(?:\s|$)"#).unwrap()
    })
}

fn unfenced_cont_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:-(?:\s|$)|[?:](?:\s|$)|[\{\[]|\*[^\s:]+\s*:)").unwrap())
}

fn unfenced_yaml_line(raw: &str) -> String {
    let line = raw.trim_end_matches(['\r', '\n']);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    let mut saw_cf = false;
    while i < chars.len() && (chars[i].is_whitespace() || is_cf(chars[i])) {
        if is_cf(chars[i]) {
            saw_cf = true;
        }
        i += 1;
    }
    let mut body: String = chars[i..].iter().collect();
    while body.chars().last().is_some_and(is_cf) {
        body.pop();
    }
    let indent = if saw_cf {
        String::new()
    } else {
        chars[..i].iter().filter(|ch| **ch == ' ' || **ch == '\t').collect()
    };
    format!("{indent}{}", body.trim_end())
}

fn unfenced_header_block(text: &str, stop_at_blank: bool) -> (Vec<String>, bool, bool) {
    let mut block = Vec::new();
    let mut started = false;
    let lines: Vec<&str> = text.lines().collect();
    for (idx, raw) in lines.iter().enumerate() {
        let norm = normalize_preamble_line(raw);
        if !started {
            if preamble_line(&norm) {
                continue;
            }
            started = true;
        } else if norm.is_empty() {
            if stop_at_blank {
                return (block, true, started);
            }
            block.push(String::new());
            continue;
        } else if norm.starts_with('%') || dots_line(&norm) {
            continue;
        }
        if norm.starts_with('#') {
            block.push(format!("#{}", &norm[1..]));
            continue;
        }
        let line = unfenced_yaml_line(raw);
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented && !unfenced_key_line().is_match(&line) && !unfenced_cont_line().is_match(&line) {
            let rest = lines[idx + 1..].iter().any(|later| !normalize_preamble_line(later).is_empty());
            return (block, !rest, started);
        }
        block.push(line);
    }
    while block.last().is_some_and(|line| line.is_empty()) {
        block.pop();
    }
    (block, true, started)
}

fn yaml_mapping_or_none(lines: &[String]) -> Option<Yaml> {
    if !lines.iter().any(|line| !line.trim().is_empty()) {
        return None;
    }
    let body = lines.join("\n") + "\n";
    load_mapping(&body, true)
}

fn unfenced_header(text: &str) -> (Option<Yaml>, bool) {
    let (meta, ambiguous) = unfenced_header_parsed(text);
    if ambiguous && meta.is_none() {
        return (meta, ambiguous);
    }
    alias_key_header(text, meta, ambiguous)
}

fn unfenced_header_parsed(text: &str) -> (Option<Yaml>, bool) {
    let (block, _complete, started) = unfenced_header_block(text, false);
    if !started || !block.iter().any(|line| !line.trim().is_empty()) {
        return (Some(Yaml::Hash(yaml_rust2::yaml::Hash::new())), tail_disclosure_hint(text, None));
    }
    let Some(meta) = yaml_mapping_or_none(&block) else {
        return (None, true);
    };
    if header_key_has_format_char(text) {
        return (Some(meta), true);
    }
    if tail_disclosure_hint(text, Some(&meta)) {
        return (Some(meta), true);
    }
    if null_disclosure_with_sequence(&block, &meta) {
        return (Some(meta), true);
    }
    (Some(meta), false)
}

fn header_key_has_format_char(text: &str) -> bool {
    for raw in text.lines() {
        let line = raw.trim();
        let Some((mut key, _)) = line.split_once(':') else {
            continue;
        };
        key = key.trim();
        let mut chars: Vec<char> = key.chars().collect();
        while chars.first().is_some_and(|ch| ch.is_whitespace() || is_cf(*ch)) {
            chars.remove(0);
        }
        while chars.last().is_some_and(|ch| ch.is_whitespace()) {
            chars.pop();
        }
        let key: String = chars.iter().collect();
        if key.chars().any(is_ignorable_key_char) {
            let stripped = strip_ignorable(&key);
            let ident = stripped.trim().trim_matches(|c| c == '"' || c == '\'').replace('-', "_");
            if is_identifier(&ident) || DISCLOSURE_KEYS.contains(&ident.as_str()) {
                return true;
            }
        }
    }
    false
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_alphabetic()) && chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

fn null_disclosure_with_sequence(block: &[String], meta: &Yaml) -> bool {
    let nulls: Vec<&str> = DISCLOSURE_KEYS
        .iter()
        .copied()
        .filter(|key| matches!(yaml_get(meta, key), Some(Yaml::Null) | Some(Yaml::BadValue)))
        .collect();
    if nulls.is_empty() {
        return false;
    }
    let mut seen = false;
    for line in block {
        if seen && (line.starts_with(' ') || line.starts_with('\t') || line.trim_start().starts_with('-')) {
            return true;
        }
        let probe = strip_cf(line);
        let probe = probe.trim();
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

fn yaml_get<'a>(yaml: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    yaml.as_hash()?.get(&Yaml::String(key.to_string()))
}

fn unfenced_header_tail(text: &str) -> Vec<String> {
    let mut started = false;
    let lines: Vec<&str> = text.lines().collect();
    for (idx, raw) in lines.iter().enumerate() {
        let norm = normalize_preamble_line(raw);
        if !started {
            if preamble_line(&norm) {
                continue;
            }
            started = true;
        } else if norm.is_empty() {
            continue;
        } else if norm.starts_with('%') || dots_line(&norm) {
            continue;
        }
        if norm.starts_with('#') {
            continue;
        }
        let line = unfenced_yaml_line(raw);
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented && !unfenced_key_line().is_match(&line) && !unfenced_cont_line().is_match(&line) {
            return lines[idx..].iter().map(|line| (*line).to_string()).collect();
        }
    }
    Vec::new()
}

fn is_fence_line(raw: &str) -> bool {
    let norm = strip_cf(&normalize_preamble_line(raw));
    let norm = norm.trim();
    fence_marker().is_match(norm)
}

fn fence_marker() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:---|\.\.\.)(?:\s*(?:#.*)?)?$").unwrap())
}

fn strip_inline_doc_marker(line: &str) -> String {
    let stripped = line.trim_start();
    let indent = &line[..line.len() - stripped.len()];
    if stripped.starts_with("---") && stripped.len() > 3 && stripped.as_bytes()[3].is_ascii_whitespace() {
        format!("{indent}{}", stripped[3..].trim_start())
    } else {
        line.to_string()
    }
}

fn yaml_tail_load(lines: &[String]) -> (Option<Yaml>, bool) {
    let prepared: Vec<String> = lines
        .iter()
        .map(|line| strip_inline_doc_marker(&unfenced_yaml_line(line)))
        .collect();
    let mut joined = Vec::new();
    let mut buf = String::new();
    for line in prepared {
        let piece = if buf.is_empty() {
            line
        } else {
            format!("{buf}{}", line.trim_start_matches([' ', '\t']))
        };
        if piece.trim_end().ends_with('\\') && dq_scalar_open_at_end(piece.trim_end()) {
            buf = piece.trim_end().trim_end_matches('\\').to_string();
            continue;
        }
        joined.push(piece);
        buf.clear();
    }
    if !buf.is_empty() {
        joined.push(buf);
    }
    let body = joined.join("\n");
    if body.trim().is_empty() {
        return (None, false);
    }
    let attempt = |text: &str| load_yaml(&(text.to_string() + "\n"));
    let loaded = attempt(&body);
    if loaded.duplicate {
        return (None, true);
    }
    if loaded.ok {
        if scan_events(&body).merge {
            return (None, false);
        }
        return (loaded.value, false);
    }
    let cleaned = strip_yaml_node_props(&body);
    if cleaned == body {
        return (None, false);
    }
    let loaded = attempt(&cleaned);
    if loaded.duplicate {
        return (None, true);
    }
    (if loaded.ok { loaded.value } else { None }, false)
}

fn strip_yaml_node_props(text: &str) -> String {
    let mut out = text.to_string();
    let verbatim = Regex::new(r"(^|[\s\[{,])!<[^>\n]*>").unwrap();
    let tags = Regex::new(r"(^|[\s\[{,])!(?:<[^>\n]*>|[^\s\[{},]*)").unwrap();
    let anchors = Regex::new(r"(^|[\s\[{,])&[^\s\[\]{},]+").unwrap();
    out = verbatim.replace_all(&out, "$1").into_owned();
    out = tags.replace_all(&out, "$1").into_owned();
    anchors.replace_all(&out, "$1").into_owned()
}

fn value_names_disclosure(value: &Yaml) -> bool {
    match value {
        Yaml::Hash(map) => map.iter().any(|(key, item)| {
            if let Yaml::String(name) = key {
                if name.chars().any(is_ignorable_key_char) {
                    return true;
                }
                if DISCLOSURE_KEYS.contains(&strip_ignorable(name).trim()) {
                    return true;
                }
            }
            value_names_disclosure(item)
        }),
        Yaml::Array(items) => !items.is_empty() || items.iter().any(value_names_disclosure),
        _ => false,
    }
}

fn tail_disclosure_hint(text: &str, meta: Option<&Yaml>) -> bool {
    let tail = unfenced_header_tail(text);
    if tail.is_empty() {
        return false;
    }
    let fences: Vec<usize> = tail.iter().enumerate().filter(|(_, raw)| is_fence_line(raw)).map(|(i, _)| i).collect();
    if !fences.is_empty() {
        let mut bounds = fences.clone();
        bounds.push(tail.len());
        for pair in bounds.windows(2) {
            let (doc, duplicate) = yaml_tail_load(&tail[pair[0] + 1..pair[1]]);
            if duplicate {
                return true;
            }
            if matches!(doc, Some(Yaml::Hash(_))) || matches!(doc, Some(Yaml::Array(ref items)) if !items.is_empty()) {
                return true;
            }
        }
    }
    let (doc, duplicate) = yaml_tail_load(&tail);
    if duplicate || doc.as_ref().is_some_and(value_names_disclosure) {
        return true;
    }
    let disclosure_line = disclosure_key_line();
    for (i, raw) in tail.iter().enumerate() {
        let prepared = strip_inline_doc_marker(raw);
        if prepared.contains(':') || prepared.contains('{') || prepared.contains('[') {
            let (item, dup) = yaml_tail_load(&[prepared.clone()]);
            if dup || item.as_ref().is_some_and(value_names_disclosure) {
                return true;
            }
        }
        let probe = strip_ignorable(&prepared);
        let probe = probe.trim();
        let stripped_props = strip_yaml_node_props(probe);
        let stripped_props = stripped_props.trim();
        let starts = |text: &str| {
            text.starts_with('{')
                || text.starts_with('[')
                || text.starts_with('?')
                || text.starts_with('-')
                || text.starts_with('!')
                || text.starts_with('&')
                || text.starts_with('*')
                || text.starts_with('"')
                || text.starts_with('\'')
                || text.starts_with(':')
        };
        if starts(probe)
            || starts(stripped_props)
            || stripped_props.contains('{')
            || stripped_props.contains('[')
            || stripped_props.contains('?')
            || probe.chars().filter(|ch| *ch == '"').count() % 2 == 1
            || probe.ends_with('\\')
        {
            for end in (i + 1)..=tail.len() {
                let (span, dup) = yaml_tail_load(&tail[i..end]);
                if dup || span.as_ref().is_some_and(value_names_disclosure) {
                    return true;
                }
            }
        }
        if let Some(rest) = probe.strip_prefix('?') {
            let mut key = rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            key = strip_leading_props(&key);
            if DISCLOSURE_KEYS.contains(&strip_ignorable(&key).as_str()) {
                return true;
            }
        }
        let tagged = strip_leading_props(probe);
        if disclosure_line.is_match(&tagged) {
            return true;
        }
    }
    if let Some(meta) = meta {
        let empty = DISCLOSURE_KEYS.iter().any(|key| match yaml_get(meta, key) {
            Some(Yaml::Null) | Some(Yaml::BadValue) => true,
            Some(Yaml::String(value)) if value.is_empty() => true,
            Some(Yaml::Array(items)) if items.is_empty() => true,
            _ => false,
        });
        if empty {
            for raw in &tail {
                if raw.starts_with(' ') || raw.starts_with('\t') || raw.trim_start().starts_with('-') {
                    return true;
                }
            }
        }
    }
    false
}

fn disclosure_key_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^[\s\-?]*["']?(brain_principal|brain_audience|brain_sensitivity|sensitivity|brain_owner_only|brain_share_scope|brain_share_owner|brain_share_agent)["']?\s*:"#).unwrap()
    })
}

fn strip_leading_props(text: &str) -> String {
    let mut rest = text.trim().to_string();
    loop {
        let trimmed = rest.trim_start();
        if let Some(after) = trimmed.strip_prefix('!') {
            if let Some(end) = after.strip_prefix('<').and_then(|inner| inner.find('>').map(|at| at + 2)) {
                rest = after[end..].trim_start().to_string();
                continue;
            }
            let token = after.split_whitespace().next().unwrap_or("");
            rest = after[token.len()..].trim_start().to_string();
            continue;
        }
        if let Some(after) = trimmed.strip_prefix('&') {
            let token = after.split_whitespace().next().unwrap_or("");
            rest = after[token.len()..].trim_start().to_string();
            continue;
        }
        if let Some(after) = trimmed.strip_prefix('*') {
            let token = after.split_whitespace().next().unwrap_or("");
            if token.is_empty() {
                return rest;
            }
            rest = after[token.len()..].trim_start().to_string();
            continue;
        }
        return trimmed.to_string();
    }
}

fn meta_key_has_format_char(meta: &Yaml) -> bool {
    match meta {
        Yaml::Hash(map) => map.iter().any(|(key, value)| {
            matches!(key, Yaml::String(name) if name.chars().any(is_ignorable_key_char)) || meta_key_has_format_char(value)
        }),
        Yaml::Array(items) => items.iter().any(meta_key_has_format_char),
        _ => false,
    }
}

fn meta_key_has_padded_disclosure(meta: &Yaml) -> bool {
    match meta {
        Yaml::Hash(map) => map.iter().any(|(key, value)| {
            if let Yaml::String(name) = key {
                let stripped: String = name
                    .chars()
                    .filter(|ch| !is_ignorable_key_char(*ch) && !ch.is_whitespace())
                    .collect();
                if !DISCLOSURE_KEYS.contains(&name.as_str()) && DISCLOSURE_KEYS.contains(&stripped.as_str()) {
                    return true;
                }
            }
            meta_key_has_padded_disclosure(value)
        }),
        Yaml::Array(items) => items.iter().any(meta_key_has_padded_disclosure),
        _ => false,
    }
}

fn later_fence_line(text: &str) -> bool {
    text.lines().skip(1).any(|line| {
        let norm = normalize_preamble_line(line);
        norm == "---" || norm.starts_with("---")
    })
}

fn fence_after_non_header_lines(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let Some(fence) = lines.iter().position(|raw| normalize_preamble_line(raw).starts_with("---")) else {
        return false;
    };
    if fence == 0 {
        return false;
    }
    let before = &lines[..fence];
    let content = before.iter().filter(|raw| {
        let norm = normalize_preamble_line(raw);
        !(preamble_line(&norm) || norm.starts_with('#'))
    }).count();
    if content == 0 {
        return true;
    }
    let joined = before.join("\n") + "\n";
    let (block, _, _) = unfenced_header_block(&joined, false);
    let kept = block.iter().filter(|line| !line.trim().is_empty() && !line.starts_with('#')).count();
    if kept < content {
        return true;
    }
    yaml_mapping_or_none(&block).is_none()
}

fn alias_key_header(text: &str, meta: Option<Yaml>, ambiguous: bool) -> (Option<Yaml>, bool) {
    let (lines, mut alias_key, mut legacy_key) = alias_key_lines(text);
    if !alias_key {
        if !compose_events_have_merge_or_alias_key(&lines) {
            return (meta, ambiguous);
        }
        alias_key = true;
        legacy_key = true;
    }
    if !legacy_key && compose_events_have_merge_or_alias_key(&lines) {
        legacy_key = true;
    }
    let _ = alias_key;
    let body = lines.join("\n");
    let attempt = |src: &str| {
        let src = rewrite_alias_colons(src);
        let loaded = load_yaml(&(src.clone() + "\n"));
        if loaded.ok {
            let names = merge_key_names(&src);
            let value = loaded.value.and_then(|yaml| expand_merges_named(&yaml, &names));
            (value.clone(), false, value.is_some())
        } else {
            (None, loaded.duplicate, false)
        }
    };
    let (mut value, mut duplicate, mut ok) = attempt(&body);
    if !ok && !duplicate {
        let canon = body.lines().map(canonical_verbatim_merge_tags).collect::<Vec<_>>().join("\n");
        let cleaned = strip_unknown_tags(&canon);
        if cleaned != body {
            let next = attempt(&cleaned);
            value = next.0;
            duplicate = next.1;
            ok = next.2;
        }
    }
    if !ok && !duplicate && legacy_key {
        return (meta, true);
    }
    if !duplicate && ok {
        if let Some(Yaml::Hash(map)) = &value {
            if !map.keys().all(|key| matches!(key, Yaml::String(_))) {
                let yaml = value.as_ref().unwrap();
                if !(meta_key_has_format_char(yaml) || meta_key_has_padded_disclosure(yaml) || value_names_disclosure(yaml)) {
                    return (meta, ambiguous);
                }
            }
        } else {
            return (meta, true);
        }
    } else if duplicate || !ok || !matches!(value, Some(Yaml::Hash(_))) {
        if !duplicate && !legacy_key {
            return (meta, ambiguous);
        }
        return (meta, true);
    }
    let value = value.unwrap();
    if meta_key_has_format_char(&value) {
        return (meta, true);
    }
    if !value_names_disclosure(&value) {
        return (meta, ambiguous);
    }
    if meta_key_has_padded_disclosure(&value) {
        return (meta, true);
    }
    let mut merged = match meta {
        Some(Yaml::Hash(map)) => map,
        _ => yaml_rust2::yaml::Hash::new(),
    };
    if let Some(found) = value.as_hash() {
        for key in DISCLOSURE_KEYS {
            let yaml_key = Yaml::String(key.to_string());
            if let Some(item) = found.get(&yaml_key) {
                if let Some(existing) = merged.get(&yaml_key) {
                    if !yaml_empty(existing) && existing != item {
                        return (Some(Yaml::Hash(merged)), true);
                    }
                }
                merged.insert(yaml_key, item.clone());
            }
        }
    }
    (Some(Yaml::Hash(merged)), ambiguous)
}

fn yaml_empty(value: &Yaml) -> bool {
    matches!(value, Yaml::Null | Yaml::BadValue)
        || matches!(value, Yaml::String(text) if text.is_empty())
        || matches!(value, Yaml::Array(items) if items.is_empty())
}

fn alias_key_lines(text: &str) -> (Vec<String>, bool, bool) {
    let mut out = Vec::new();
    let mut alias_key = false;
    let mut legacy_key = false;
    let mut explicit_pending = false;
    let mut nonspec_pending = false;
    for raw in text.lines() {
        if is_fence_line(raw) {
            continue;
        }
        let norm = normalize_preamble_line(raw);
        if norm.starts_with('%') || dots_line(&norm) {
            continue;
        }
        let line = strip_inline_doc_marker(&unfenced_yaml_line(raw));
        let stripped = line.trim_start();
        let keep = stripped.is_empty()
            || stripped.starts_with('#')
            || line.starts_with(' ')
            || line.starts_with('\t')
            || unfenced_key_line().is_match(&line)
            || unfenced_cont_line().is_match(&line)
            || matches!(stripped.chars().next(), Some('{' | '[' | '?' | '-' | '!' | '&' | '*' | '"' | '\'' | ':'))
            || block_scalar_header(stripped)
            || stripped.starts_with("<<");
        if !keep {
            out.push(format!("# {stripped}"));
            continue;
        }
        let cleaned = canonical_verbatim_merge_tags(&strip_ignorable(&line));
        if alias_key_use(&cleaned) {
            alias_key = true;
            legacy_key = true;
        } else if alias_or_merge_use(&cleaned) {
            alias_key = true;
        }
        if genuine_alias_key_or_merge(&cleaned) {
            legacy_key = true;
        } else if explicit_pending && (alias_node_line(&cleaned) || merge_node_line(&cleaned)) {
            legacy_key = true;
        } else if nonspec_pending && quoted_or_plain_merge_node(&cleaned) {
            legacy_key = true;
        }
        if !cleaned.trim().is_empty() && !cleaned.trim_start().starts_with('#') {
            if explicit_pending && node_property_only(&cleaned) {
                if line_ends_with_nonspecific_tag(&cleaned) {
                    nonspec_pending = true;
                } else if !anchor_only_line(&cleaned) {
                    nonspec_pending = false;
                }
            } else {
                let was_pending = explicit_pending;
                explicit_pending = explicit_key_only(&cleaned);
                if line_ends_with_nonspecific_tag(&cleaned) && (was_pending || explicit_pending || cleaned.trim_start().starts_with('?')) {
                    nonspec_pending = true;
                } else if !(explicit_pending && node_property_only(&cleaned)) {
                    nonspec_pending = false;
                }
            }
        }
        out.push(line);
    }
    (out, alias_key, legacy_key)
}

fn block_scalar_header(stripped: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[|>](?:[1-9][+-]?|[+-][1-9]?)?(?:\s+#.*|\s*)$").unwrap()).is_match(stripped)
}

fn alias_key_use(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?:^|[\s\[{,?-])\*[^\s\[\]{},:]+\s*:|(?:^|\s)(?:-\s+)?\?\s+(?:[!&]\S*\s+)*\*[^\s\[\]{},]+\s*$"#).unwrap()).is_match(line)
}

fn alias_or_merge_use(line: &str) -> bool {
    alias_token(line) || merge_key_token(line)
}

fn alias_token(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if *ch != '*' {
            continue;
        }
        if i > 0 && !matches!(chars[i - 1], ' ' | '\t' | '[' | '{' | ',' | '?' | '-') {
            continue;
        }
        let mut j = i + 1;
        while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '-') {
            j += 1;
        }
        if j == i + 1 {
            continue;
        }
        if j == chars.len() || matches!(chars[j], ' ' | '\t' | '[' | ']' | '{' | '}' | ',' | ':' | '#') {
            return true;
        }
    }
    false
}

fn merge_key_token(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("<<:") || trimmed.starts_with("<< :") || trimmed.contains(" <<:") || trimmed.starts_with("? <<")
}

fn genuine_alias_key_or_merge(line: &str) -> bool {
    let canon = canonical_verbatim_merge_tags(line);
    let trimmed = canon.trim_start();
    merge_key_token(&canon)
        || trimmed.contains("\"<<\":")
        || trimmed.contains("'<<':")
        || canon.contains("!!merge")
        || canon.contains("tag:yaml.org,2002:merge")
        || canon.contains("%6derge")
        || canon.contains("? <<")
        || explicit_alias_key(&canon)
        || canon.contains("{ ?")
        || trimmed.starts_with("- ?")
}

fn explicit_alias_key(line: &str) -> bool {
    let Some((_, rest)) = line.split_once('?') else {
        return false;
    };
    let key = rest.split(':').next().unwrap_or("");
    key.contains('*')
}

fn alias_node_line(line: &str) -> bool {
    let mut rest = line.trim();
    while rest.starts_with('!') || rest.starts_with('&') {
        let token = rest.split_whitespace().next().unwrap_or("");
        rest = rest[token.len()..].trim_start();
    }
    rest.starts_with('*')
}

fn merge_node_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "<<" || trimmed.starts_with("!!merge") || trimmed.contains("tag:yaml.org,2002:merge")
}

fn quoted_or_plain_merge_node(line: &str) -> bool {
    matches!(line.trim(), "<<" | "\"<<\"" | "'<<'")
}

fn explicit_key_only(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix('?') else {
        return false;
    };
    let rest = rest.split('#').next().unwrap_or("").trim();
    rest.is_empty() || rest.split_whitespace().all(|part| part.starts_with('!') || part.starts_with('&'))
}

fn node_property_only(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.split_whitespace().all(|part| part.starts_with('!') || part.starts_with('&') || part.starts_with('#'))
}

fn anchor_only_line(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.split_whitespace().all(|part| part.starts_with('&'))
}

fn line_ends_with_nonspecific_tag(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "!" || trimmed.ends_with(" !") || trimmed.ends_with("!<!>") || trimmed.ends_with("!<%21>")
}

fn canonical_verbatim_merge_tags(line: &str) -> String {
    let mut out = line.replace("!<tag:yaml.org,2002:%6derge>", "!!merge");
    out = out.replace("!<tag:yaml.org,2002:merge>", "!!merge");
    out = out.replace("!!%6derge", "!!merge");
    out = out.replace("!<%21>", "!!merge");
    out = out.replace("!<!>", "!!merge");
    out
}

fn strip_unknown_tags(text: &str) -> String {
    let mut cleaned = String::new();
    for line in text.lines() {
        cleaned.push_str(&strip_unknown_tags_line(line));
        cleaned.push('\n');
    }
    cleaned
}

fn strip_unknown_tags_line(line: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '!' && (i == 0 || matches!(chars[i - 1], ' ' | '\t' | '[' | '{' | ',' | '?' | '-')) {
            let rest: String = chars[i..].iter().collect();
            if rest.starts_with("!!merge") || rest.starts_with("!<tag:yaml.org,2002:merge>") || rest.starts_with("!<!>") || rest.starts_with("!<%21>") {
                out.push('!');
                i += 1;
                continue;
            }
            if rest.starts_with("!<") {
                if let Some(end) = rest.find('>') {
                    i += end + 1;
                    continue;
                }
            }
            let mut j = i + 1;
            while j < chars.len() && !chars[j].is_whitespace() && !matches!(chars[j], '[' | '{' | ',' | '}' | ']') {
                j += 1;
            }
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

struct EventSink {
    events: Vec<(Event, usize)>,
}

impl MarkedEventReceiver for EventSink {
    fn on_event(&mut self, ev: Event, mark: Marker) {
        self.events.push((ev, mark.line()));
    }
}

struct EventFlags {
    merge: bool,
    alias_complex: bool,
    complete: bool,
    error_line: Option<usize>,
    events: Vec<(Event, usize)>,
}

fn scan_events(text: &str) -> EventFlags {
    let mut parser = Parser::new_from_str(text);
    let mut sink = EventSink { events: Vec::new() };
    let result = parser.load(&mut sink, true);
    let (merge, alias_complex) = key_flags(&sink.events);
    EventFlags {
        merge,
        alias_complex,
        complete: result.is_ok(),
        error_line: result.err().map(|err| err.marker().line()),
        events: sink.events,
    }
}

fn event_flags(text: &str) -> EventFlags {
    scan_events(text)
}

fn tag_text(tag: &Tag) -> String {
    format!("{}{}", tag.handle, tag.suffix)
}

fn scalar_is_merge(value: &str, style: TScalarStyle, tag: &Option<Tag>) -> bool {
    if let Some(tag) = tag {
        let text = tag_text(tag);
        if text == "tag:yaml.org,2002:merge" || text == "!!merge" {
            return true;
        }
        if text == "!" || tag.suffix == "!" {
            return value.trim() == "<<";
        }
        return false;
    }
    style == TScalarStyle::Plain && value == "<<"
}

fn key_flags(events: &[(Event, usize)]) -> (bool, bool) {
    let mut stack: Vec<(char, bool)> = Vec::new();
    let mut merge = false;
    let mut alias_complex = false;
    let begin = |alias: bool, scalar: Option<(&str, TScalarStyle, &Option<Tag>)>, complex: bool, stack: &[(char, bool)], merge: &mut bool, alias_complex: &mut bool| {
        let Some((kind, expecting)) = stack.last() else {
            return;
        };
        if *kind != 'm' || !*expecting {
            return;
        }
        if alias || complex {
            *alias_complex = true;
        } else if let Some((value, style, tag)) = scalar {
            if scalar_is_merge(value, style, tag) {
                *merge = true;
            }
        }
    };
    for (event, _) in events {
        match event {
            Event::DocumentStart => stack = vec![('d', false)],
            Event::StreamEnd => break,
            Event::Alias(_) => {
                begin(true, None, false, &stack, &mut merge, &mut alias_complex);
                node_done(&mut stack);
            }
            Event::Scalar(value, style, _, tag) => {
                begin(false, Some((value, *style, tag)), false, &stack, &mut merge, &mut alias_complex);
                node_done(&mut stack);
            }
            Event::SequenceStart(_, _) => {
                begin(false, None, true, &stack, &mut merge, &mut alias_complex);
                stack.push(('s', false));
            }
            Event::MappingStart(_, _) => {
                begin(false, None, true, &stack, &mut merge, &mut alias_complex);
                stack.push(('m', true));
            }
            Event::SequenceEnd | Event::MappingEnd => {
                stack.pop();
                node_done(&mut stack);
            }
            _ => {}
        }
    }
    (merge, alias_complex)
}

fn node_done(stack: &mut [(char, bool)]) {
    if let Some((kind, expecting)) = stack.last_mut() {
        if *kind == 'm' {
            *expecting = !*expecting;
        }
    }
}

fn compose_events_have_merge_or_alias_key(lines: &[String]) -> bool {
    if lines.iter().any(|line| line.contains('\t')) {
        let spaced: Vec<String> = lines.iter().map(|line| line.replace('\t', " ")).collect();
        if oracle_search(&spaced) {
            return true;
        }
    }
    oracle_search(lines)
}

fn oracle_search(lines: &[String]) -> bool {
    let mut queue = VecDeque::new();
    queue.push_back((lines.to_vec(), 0usize));
    let mut seen = HashSet::new();
    let mut alias_complex_at: Option<usize> = None;
    let mut min_clean: Option<usize> = None;
    let mut parses = 0usize;
    while let Some((work, neutral)) = queue.pop_front() {
        if parses >= 3000 {
            return true;
        }
        if min_clean.is_some_and(|clean| neutral > clean) {
            break;
        }
        if !seen.insert(work.clone()) {
            continue;
        }
        parses += 1;
        let src = work.join("\n") + "\n";
        let flags = scan_events(&src);
        if flags.merge && flags.complete && min_clean.is_none_or(|clean| neutral <= clean) {
            return true;
        }
        if flags.merge && neutral == 0 {
            return true;
        }
        if flags.merge {
            continue;
        }
        if flags.alias_complex && alias_complex_at.is_none_or(|at| neutral < at) {
            alias_complex_at = Some(neutral);
        }
        if flags.complete {
            if min_clean.is_none_or(|clean| neutral < clean) {
                min_clean = Some(neutral);
            }
            continue;
        }
        if neutral >= 150 {
            return true;
        }
        let cands = oracle_candidates(&work, flags.error_line, &flags.events);
        if cands.is_empty() {
            return true;
        }
        for ln in cands {
            let mut commented = work.clone();
            commented[ln] = format!("#{}", work[ln]);
            queue.push_back((commented, neutral + 1));
            if work[ln].starts_with(' ') || work[ln].starts_with('\t') {
                let mut blanked = work.clone();
                blanked[ln] = String::new();
                queue.push_back((blanked, neutral + 1));
            }
        }
    }
    if alias_complex_at.is_some_and(|at| min_clean.is_none_or(|clean| at <= clean)) {
        return true;
    }
    min_clean.is_none()
}

fn oracle_candidates(work: &[String], error_line: Option<usize>, events: &[(Event, usize)]) -> Vec<usize> {
    let mut marks = Vec::new();
    if let Some(line) = error_line {
        marks.push(line.saturating_sub(1));
    }
    if let Some((_, line)) = events.iter().rev().find(|(event, _)| !matches!(event, Event::StreamEnd | Event::Nothing)) {
        let idx = line.saturating_sub(1);
        if oracle_usable(work, idx) && !marks.contains(&idx) {
            marks.push(idx);
        }
    }
    let mut out: Vec<usize> = marks.iter().copied().filter(|ln| oracle_usable(work, *ln)).collect();
    if !out.is_empty() {
        return out;
    }
    for mark in marks {
        let mut j = mark.min(work.len()).saturating_sub(1);
        let mut steps = 0;
        while steps < 2 {
            if oracle_usable(work, j) && !out.contains(&j) {
                out.push(j);
                steps += 1;
            }
            if j == 0 {
                break;
            }
            j -= 1;
        }
    }
    out
}

fn oracle_usable(work: &[String], ln: usize) -> bool {
    work.get(ln).is_some_and(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
}

fn dq_scalar_open_at_end(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut state = '\0';
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if state == '"' {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '"' {
                state = '\0';
            }
        } else if state == '\'' {
            if ch == '\'' {
                if i + 1 < chars.len() && chars[i + 1] == '\'' {
                    i += 2;
                    continue;
                }
                state = '\0';
            }
        } else if state != '|' {
            let at_node = i == 0 || matches!(chars[i - 1], ' ' | '\t' | ':' | ',' | '-' | '[' | '{' | '?');
            if ch == '!' && i + 1 < chars.len() && chars[i + 1] == '<' && at_node {
                if let Some(end) = chars[i + 2..].iter().position(|c| *c == '>') {
                    i = i + 2 + end + 1;
                    continue;
                }
            } else if (ch == '!' || ch == '&') && at_node && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
                let mut j = i + 1;
                while j < chars.len() && !chars[j].is_whitespace() && !matches!(chars[j], '[' | ']' | '{' | '}' | ',') {
                    j += 1;
                }
                if j > i + 1 {
                    i = j;
                    continue;
                }
            }
            if (ch == '|' || ch == '>') && (i == 0 || matches!(chars[i - 1], ' ' | '\t' | ':' | '-' | '[' | '{' | ',')) {
                state = '|';
            } else if ch == '"' || ch == '\'' {
                let prefix: String = chars[..i].iter().collect::<String>().trim_end().to_string();
                let last = prefix.chars().last();
                if last.is_none() || matches!(last, Some(':' | '-' | ',' | '[' | '{' | '?')) || prefix_ends_with_prop(&prefix) {
                    state = ch;
                }
            }
        }
        i += 1;
    }
    state == '"'
}

fn prefix_ends_with_prop(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    trimmed.split_whitespace().last().is_some_and(|part| part.starts_with('!') || part.starts_with('&'))
}

// Silence unused import if FieldValue is only needed through yaml_to_value.
#[allow(dead_code)]
fn _field_value_link(value: FieldValue) -> FieldValue {
    value
}

#[cfg(test)]
mod tests {
    use super::file_visible;
    use crate::visibility::Caller;

    #[test]
    fn default_ignorable_and_blank_chars_in_disclosure_keys_fail_closed() {
        let chars = [
            '\u{2800}', '\u{2065}', '\u{fff0}', '\u{fff8}', '\u{e0000}',
            '\u{fffc}', '\u{1d159}', '\u{3164}', '\u{ffa0}', '\u{200b}',
        ];
        let pairs = [
            ("brain_principal", "bob"),
            ("brain_owner_only", "true"),
            ("brain_share_scope", "this-owner"),
            ("brain_sensitivity", "private"),
            ("brain_audience", "bob"),
        ];
        let alice = Caller { principal: "alice", strict: false, agent: "", owner: "" };
        let strict = Caller { principal: "", strict: true, agent: "", owner: "" };
        for ch in chars {
            for (key, val) in pairs {
                let split = 6; // after "brain_"
                let variants = [
                    format!("{ch}{key}: {val}"),
                    format!("{}{ch}{}: {val}", &key[..split], &key[split..]),
                    format!("{key}{ch}: {val}"),
                ];
                for line in variants {
                    let fenced = format!("---\n{line}\n---\nsecret\n");
                    let unfenced = format!("{line}\n\nsecret\n");
                    for doc in [&fenced, &unfenced] {
                        assert!(
                            !file_visible(doc.as_bytes(), &alice),
                            "leaked to alice for U+{:04X}: {doc:?}",
                            ch as u32
                        );
                        assert!(
                            !file_visible(doc.as_bytes(), &strict),
                            "leaked to strict for U+{:04X}: {doc:?}",
                            ch as u32
                        );
                    }
                }
            }
        }
    }
}
