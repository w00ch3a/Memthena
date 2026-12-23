//! Principal and visibility rules. Same order as lib/okf.py disclosed().

use crate::frontmatter::{Document, FieldValue};

pub struct Caller<'a> {
    pub principal: &'a str,
    pub strict: bool,
    pub owner: &'a str,
    pub agent: &'a str,
}

pub fn disclosed(doc: &Document, raw: &[u8], caller: &Caller<'_>) -> bool {
    share_disclosed(doc, caller) && identity_disclosed(doc, raw, caller)
}

fn share_text(value: &str) -> String {
    value.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}

fn owner_only_flag(value: &str) -> bool {
    share_text(value).eq_ignore_ascii_case("true")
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
        if !owner_only_flag(&doc.text("brain_owner_only")) {
            if share.is_empty() || doc.text("brain_sensitivity") != "private" {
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
    let lower: Vec<u8> = raw.iter().map(|b| b.to_ascii_lowercase()).collect();
    if find_bytes(raw, b"-----BEGIN ") && contains_private_key(raw) {
        return true;
    }
    token_secret(&lower, b"sk-")
        || token_secret(&lower, b"sk-proj-")
        || aws_key(raw)
        || github_token(&lower)
        || slack_token(&lower)
        || assignment_secret(&lower)
}

fn contains_private_key(raw: &[u8]) -> bool {
    let text = String::from_utf8_lossy(raw);
    let Some(start) = text.find("-----BEGIN ") else {
        return false;
    };
    let rest = &text[start + 11..];
    let marker = ["PRIVATE KEY", "-----"].concat();
    rest.contains(&marker)
}

fn token_start(bytes: &[u8], at: usize) -> bool {
    if at == 0 {
        return true;
    }
    let prev = bytes[at - 1];
    !prev.is_ascii_alphanumeric() && prev != b'_'
}

fn token_secret(lower: &[u8], prefix: &[u8]) -> bool {
    let mut i = 0;
    while i + prefix.len() < lower.len() {
        if lower[i..].starts_with(prefix) && token_start(lower, i) {
            let rest = &lower[i + prefix.len()..];
            let n = rest
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'-')
                .count();
            if n >= 16 {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn aws_key(raw: &[u8]) -> bool {
    let mut i = 0;
    while i + 20 <= raw.len() {
        if raw[i..].starts_with(b"AKIA") && token_start(raw, i) {
            if raw[i + 4..i + 20].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn github_token(lower: &[u8]) -> bool {
    let prefixes: [&[u8]; 5] = [b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_"];
    for prefix in prefixes {
        let mut i = 0;
        while i + prefix.len() < lower.len() {
            if lower[i..].starts_with(prefix) && token_start(lower, i) {
                let n = lower[i + prefix.len()..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                    .count();
                if n >= 20 {
                    return true;
                }
            }
            i += 1;
        }
    }
    false
}

fn slack_token(lower: &[u8]) -> bool {
    let prefixes: [&[u8]; 5] = [b"xoxb-", b"xoxa-", b"xoxp-", b"xoxr-", b"xoxs-"];
    for prefix in prefixes {
        let mut i = 0;
        while i + prefix.len() < lower.len() {
            if lower[i..].starts_with(prefix) && token_start(lower, i) {
                let n = lower[i + prefix.len()..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
                    .count();
                if n >= 10 {
                    return true;
                }
            }
            i += 1;
        }
    }
    false
}

fn assignment_secret(lower: &[u8]) -> bool {
    let keys: [&[u8]; 6] = [
        b"api_key",
        b"api-key",
        b"apikey",
        b"secret",
        b"password",
        b"token",
    ];
    for key in keys {
        let mut i = 0;
        while i + key.len() < lower.len() {
            if lower[i..].starts_with(key) {
                let mut j = i + key.len();
                while j < lower.len() && matches!(lower[j], b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b') {
                    j += 1;
                }
                if j < lower.len() && (lower[j] == b':' || lower[j] == b'=') {
                    j += 1;
                    while j < lower.len() && matches!(lower[j], b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b') {
                        j += 1;
                    }
                    if j < lower.len() && lower[j] == b'"' {
                        j += 1;
                    }
                    let n = lower[j..]
                        .iter()
                        .take_while(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(**b, b'_' | b'.' | b'/' | b'+' | b'=' | b'-')
                        })
                        .count();
                    if n >= 16 {
                        return true;
                    }
                }
            }
            i += 1;
        }
    }
    false
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}
