//! OKF facts, field, and valid-batch readers used by the CLI.

use crate::frontmatter::{self, Document, FieldValue};
use crate::vault;
use std::fs;
use std::path::Path;

fn absent(value: Option<&FieldValue>) -> bool {
    match value {
        None | Some(FieldValue::Null) => true,
        Some(FieldValue::Text(text)) if text.is_empty() => true,
        Some(FieldValue::List(items)) if items.is_empty() => true,
        _ => false,
    }
}

/// Match lib/okf.py scalar_text, including json.dumps for lists and maps.
pub(crate) fn python_scalar(value: Option<&FieldValue>) -> String {
    match value {
        None | Some(FieldValue::Null) => String::new(),
        Some(FieldValue::Bool(true)) => "true".to_string(),
        Some(FieldValue::Bool(false)) => "false".to_string(),
        Some(FieldValue::Int(n)) => n.to_string(),
        Some(FieldValue::Real(text)) | Some(FieldValue::Text(text)) => text.clone(),
        Some(other) => python_json(other),
    }
}

fn python_json(value: &FieldValue) -> String {
    let mut out = String::new();
    write_python_json(value, &mut out);
    out
}

fn write_python_json(value: &FieldValue, out: &mut String) {
    match value {
        FieldValue::Null => out.push_str("null"),
        FieldValue::Bool(true) => out.push_str("true"),
        FieldValue::Bool(false) => out.push_str("false"),
        FieldValue::Int(n) => out.push_str(&n.to_string()),
        FieldValue::Real(text) => out.push_str(text),
        FieldValue::Text(text) => write_python_json_string(text, out),
        FieldValue::List(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_python_json(item, out);
            }
            out.push(']');
        }
        FieldValue::Map(fields) => {
            out.push('{');
            for (index, (key, item)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_python_json_string(key, out);
                out.push(':');
                write_python_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_python_json_string(text: &str, out: &mut String) {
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

fn status_value(doc: &Document) -> String {
    let raw = doc.get("status");
    if absent(raw) {
        "stable".to_string()
    } else {
        python_scalar(raw)
    }
}

fn cell(value: &str) -> String {
    let cleaned = value.replace(['\t', '\n'], " ");
    if cleaned.is_empty() {
        "none".to_string()
    } else {
        cleaned
    }
}

pub fn facts_text(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let doc = frontmatter::parse_bytes(&raw).map_err(|e| e.to_string())?;
    Ok(facts_doc(&doc))
}

pub fn facts_doc(doc: &Document) -> String {
    let generated = vault::generated_at(doc);
    let values = [
        python_scalar(doc.get("type")),
        python_scalar(doc.get("title")),
        status_value(doc),
        vault::trust_tier(doc),
        vault::freshness(doc),
        generated,
        python_scalar(doc.get("stale_after")),
        vault::source_count(doc),
        python_scalar(doc.get("runtime")),
    ];
    values.iter().map(|value| cell(value)).collect::<Vec<_>>().join("\t")
}

/// None means the key is absent, matching `okf.py field` which prints nothing.
pub fn field_text(path: &Path, key: &str) -> Result<Option<String>, String> {
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let doc = frontmatter::parse_bytes(&raw).map_err(|e| e.to_string())?;
    let mut current: Option<&FieldValue> = None;
    for (index, part) in key.split('.').enumerate() {
        if index == 0 {
            current = doc.get(part);
        } else {
            current = match current {
                Some(FieldValue::Map(fields)) => fields.iter().find(|(name, _)| name == part).map(|(_, value)| value),
                _ => None,
            };
        }
        if current.is_none() {
            return Ok(None);
        }
    }
    Ok(Some(python_scalar(current)))
}

pub fn valid_record(path: &Path) -> bool {
    let Ok(raw) = fs::read(path) else {
        return false;
    };
    frontmatter::parse_bytes(&raw).is_ok()
}
