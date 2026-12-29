//! Principal and visibility rules. Same order as lib/okf.py disclosed().

use crate::frontmatter::{Document, FieldValue};

pub struct Caller<'a> {
    pub principal: &'a str,
    pub strict: bool,
    pub owner: &'a str,
    pub agent: &'a str,
}

pub fn disclosed(doc: &Document, raw: &[u8], caller: &Caller<'_>) -> bool {
    if security_shape_ambiguous(doc) {
        return false;
    }
    share_disclosed(doc, caller) && identity_disclosed(doc, raw, caller)
}

/// Security keys are absent, a scalar, or (for principal and audience) a
/// flat list of non-empty scalars. Any other shape hides the record.
pub fn security_shape_ambiguous(doc: &Document) -> bool {
    for key in ["brain_principal", "brain_audience"] {
        if let Some(value) = doc.get(key) {
            if !scope_shape_ok(value) {
                return true;
            }
        }
    }
    for key in [
        "brain_share_scope",
        "brain_share_owner",
        "brain_share_agent",
        "brain_owner_only",
        "brain_sensitivity",
        "sensitivity",
    ] {
        if let Some(value) = doc.get(key) {
            if !scalar_shape_ok(value) {
                return true;
            }
        }
    }
    false
}

fn scope_shape_ok(value: &FieldValue) -> bool {
    match value {
        FieldValue::Text(_) | FieldValue::Bool(_) | FieldValue::Int(_) | FieldValue::Real(_) => true,
        FieldValue::List(items) => {
            !items.is_empty()
                && items.iter().all(|item| match item {
                    FieldValue::Text(text) => !text.is_empty(),
                    FieldValue::Bool(_) | FieldValue::Int(_) | FieldValue::Real(_) => true,
                    FieldValue::Null | FieldValue::List(_) | FieldValue::Map(_) => false,
                })
        }
        FieldValue::Null | FieldValue::Map(_) => false,
    }
}

fn scalar_shape_ok(value: &FieldValue) -> bool {
    matches!(
        value,
        FieldValue::Text(_) | FieldValue::Bool(_) | FieldValue::Int(_) | FieldValue::Real(_)
    )
}

fn share_text(value: &str) -> String {
    value.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}

fn owner_only_flag(doc: &Document) -> bool {
    match doc.get("brain_owner_only") {
        None => false,
        Some(FieldValue::Bool(flag)) => *flag,
        Some(FieldValue::Int(n)) => *n == 1,
        Some(value) => {
            let text = share_text(&value.as_text());
            matches!(
                text.to_ascii_lowercase().as_str(),
                "true" | "yes" | "on" | "1"
            )
        }
    }
}

fn share_disclosed(doc: &Document, caller: &Caller<'_>) -> bool {
    let who = caller.principal;
    let share = doc.text("brain_share_scope");
    let mut owner: Option<String> = None;
    let mut share = share;
    if share.is_empty() || share == "all-agents" {
        if who.is_empty() && !caller.strict {
            return true;
        }
        if !owner_only_flag(doc) {
            if share.is_empty() || doc.text_alias("brain_sensitivity", "sensitivity") != "private" {
                return true;
            }
        }
        if share.is_empty() {
            owner = Some(caller.owner.to_string());
        }
        share = "this-owner".to_string();
    }
    if share != "this-owner" && share != "this-agent" {
        return false;
    }
    let owner = owner.unwrap_or_else(|| doc.text("brain_share_owner"));
    if !who.is_empty() {
        if owner.is_empty() || who != owner {
            return false;
        }
    } else if caller.strict {
        return false;
    }
    if share != "this-agent" {
        return true;
    }
    let want = ascii_lower(&doc.text("brain_share_agent"));
    let have = ascii_lower(caller.agent);
    !want.is_empty() && !have.is_empty() && want == have
}

fn identity_disclosed(doc: &Document, raw: &[u8], caller: &Caller<'_>) -> bool {
    let who = caller.principal;
    if who.is_empty() && !caller.strict {
        return true;
    }
    if secret_bearing(raw) {
        return !who.is_empty() && !caller.owner.is_empty() && who == caller.owner;
    }
    let scope = field_or_list(doc, "brain_principal");
    let audience = field_or_list(doc, "brain_audience");
    if scope.is_empty() && audience.is_empty() {
        let sensitivity = {
            let primary = doc.text("brain_sensitivity");
            if primary.is_empty() {
                doc.text("sensitivity")
            } else {
                primary
            }
        };
        return sensitivity != "private";
    }
    if who.is_empty() {
        return false;
    }
    reference_values(&scope).iter().any(|v| v == who)
        || reference_values(&audience).iter().any(|v| v == who)
}

fn field_or_list(doc: &Document, name: &str) -> String {
    match doc.get(name) {
        Some(FieldValue::List(items)) => items
            .iter()
            .map(FieldValue::as_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Some(value) => value.as_text(),
        None => String::new(),
    }
}

pub fn reference_values(value: &str) -> Vec<String> {
    let mut text = value.to_string();
    if text.starts_with('[') {
        text.remove(0);
    }
    if text.ends_with(']') {
        text.pop();
    }
    text = text.replace(['"', '\''], "");
    text.split(',')
        .map(|part| part.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\u{000c}')).to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn ascii_lower(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_uppercase() {
                c.to_ascii_lowercase()
            } else {
                c
            }
        })
        .collect()
}

pub fn secret_bearing(raw: &[u8]) -> bool {
    crate::secret_patterns::secret_bearing(raw)
}
