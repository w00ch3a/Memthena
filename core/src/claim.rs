//! Claim projection for one evidence view. Same text as the former Python helper.

use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

fn re(slot: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    slot.get_or_init(|| Regex::new(pattern).expect(pattern))
}

fn splitlines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        let split = matches!(b, b'\n' | b'\r' | 0x0b | 0x0c | 0x1c | 0x1d | 0x1e)
            || (b == 0xc2 && bytes.get(i + 1) == Some(&0x85))
            || (b == 0xe2
                && bytes.get(i + 1) == Some(&0x80)
                && matches!(bytes.get(i + 2), Some(0xa8) | Some(0xa9)));
        if split {
            out.push(&text[start..i]);
            if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else if b == 0xc2 {
                i += 2;
            } else if b == 0xe2 {
                i += 3;
            } else {
                i += 1;
            }
            start = i;
            continue;
        }
        i += 1;
    }
    if start < text.len() || text.is_empty() {
        if start < text.len() {
            out.push(&text[start..]);
        }
    }
    out
}

fn split_reported(text: &str) -> (String, Vec<(String, String)>) {
    static FORWARD: OnceLock<Regex> = OnceLock::new();
    static WROTE: OnceLock<Regex> = OnceLock::new();
    static FROM: OnceLock<Regex> = OnceLock::new();
    static SPEAKER: OnceLock<Regex> = OnceLock::new();
    static ROLE: OnceLock<Regex> = OnceLock::new();
    static NAMED: OnceLock<Regex> = OnceLock::new();
    let forward = re(
        &FORWARD,
        r"(?i)^\s*(?:-{2,}\s*forwarded message\s*-{2,}|begin forwarded message:?|-{2,}\s*original message\s*-{2,}|fwd?:.*)\s*$",
    );
    let wrote = re(
        &WROTE,
        r"^\s*On\b.{0,160}?([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*){0,2})\s*(?:<[^>]*>)?\s*wrote:\s*$",
    );
    let from = re(&FROM, r#"(?i)^\s*From:\s*"?([^<"\n]+?)"?\s*(?:<[^>]*>)?\s*$"#);
    let speaker = re(&SPEAKER, r"(?i)^###\s+\d+\.\s+speaker:\s*([\w-]+)\s*$");
    let role = re(
        &ROLE,
        r"(?i)^[ \t>]*(?:\(quoted\)\s*)?(?:\[(?:user|human|assistant|ai|system|developer|tool)\]|(?:user|human|assistant|ai|system|developer|tool))[ \t]*:",
    );
    let named = re(
        &NAMED,
        r"^[ \t>]*([A-Z][a-z]+(?:[ \t]+[A-Z][a-z]+)?)[ \t]*:[ \t]+",
    );
    let not_names = [
        "note", "notes", "re", "subject", "from", "to", "date", "cc", "bcc", "todo", "update", "ps",
        "summary", "question", "answer", "edit", "reminder", "important",
    ];
    let mut own = Vec::new();
    let mut reported = Vec::new();
    let mut forward_source: Option<String> = None;
    let mut speaker_source: Option<String> = None;
    let mut quote_source = "quoted text".to_string();
    for line in splitlines(text) {
        if let Some(caps) = speaker.captures(line) {
            let role_name = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_ascii_lowercase();
            speaker_source = if role_name == "user" {
                None
            } else if role_name.starts_with("tool") {
                Some("tool output".to_string())
            } else {
                Some(role_name)
            };
            continue;
        }
        if forward_source.is_none() && forward.is_match(line) {
            forward_source = Some("forwarded message".to_string());
            continue;
        }
        if let Some(source) = forward_source.clone() {
            if let Some(caps) = from.captures(line) {
                if source == "forwarded message" {
                    forward_source = Some(caps.get(1).map(|m| m.as_str().trim().to_string()).unwrap_or_default());
                    continue;
                }
            }
            reported.push((source, line.to_string()));
            continue;
        }
        if let Some(caps) = wrote.captures(line) {
            quote_source = caps.get(1).map(|m| m.as_str().trim().to_string()).unwrap_or_default();
            continue;
        }
        if let Some(source) = speaker_source.clone() {
            reported.push((source, line.to_string()));
            continue;
        }
        if line.trim_start().starts_with('>') {
            reported.push((
                quote_source.clone(),
                line.trim_start_matches(|c| c == '>' || c == ' ' || c == '\t').to_string(),
            ));
            continue;
        }
        if let Some(found) = role.find(line) {
            reported.push(("quoted conversation".to_string(), line[found.end()..].to_string()));
            continue;
        }
        if let Some(caps) = named.captures(line) {
            let name = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if !not_names.iter().any(|item| *item == name.to_ascii_lowercase()) {
                let end = caps.get(0).map(|m| m.end()).unwrap_or(0);
                if line[end..].chars().next().is_some_and(|ch| !ch.is_whitespace()) {
                    reported.push((name.to_string(), line[end..].to_string()));
                    continue;
                }
            }
        }
        own.push(line.to_string());
    }
    (own.join("\n"), reported)
}

fn collapse(value: &str) -> String {
    static WS: OnceLock<Regex> = OnceLock::new();
    re(&WS, r"\s+").replace_all(value, " ").trim().to_string()
}

fn add(claims: &mut Vec<String>, value: &str) {
    let value = collapse(value);
    if !value.is_empty() && !claims.iter().any(|item| item == &value) {
        claims.push(value);
    }
}

fn findall_group(pattern: &str, text: &str, group: usize) -> Vec<String> {
    let regex = Regex::new(pattern).expect(pattern);
    regex
        .captures_iter(text)
        .filter_map(|caps| caps.get(group).map(|m| m.as_str().to_string()))
        .collect()
}

fn preference_items(text: &str, multiline_end: bool) -> Vec<String> {
    static VERB: OnceLock<Regex> = OnceLock::new();
    let verb = re(
        &VERB,
        r"(?i)\b(?:prefer|prefers|like|likes|enjoy|enjoys|love|loves|play|plays|watch|watches|pick\s+up)\s+",
    );
    let stop = Regex::new(r"(?i)^\s+(?:when|while|during|on|in|for|to)\b").expect("stop");
    let mut out = Vec::new();
    for found in verb.find_iter(text) {
        let rest = &text[found.end()..];
        let chars: Vec<(usize, char)> = rest.char_indices().collect();
        if chars.is_empty() || !chars[0].1.is_ascii_alphabetic() {
            continue;
        }
        let mut end = 1usize;
        let mut matched = None;
        while end <= chars.len() && end <= 41 {
            let byte_end = if end < chars.len() { chars[end].0 } else { rest.len() };
            let item = &rest[..byte_end];
            if item.chars().skip(1).all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-') && item.len() >= 2 {
                let after = &rest[byte_end..];
                let at_end = if multiline_end {
                    after.is_empty() || after.starts_with('\n') || after.starts_with('\r')
                } else {
                    after.is_empty()
                };
                if stop.is_match(after) || after.starts_with(['.', ',', '!', '?']) || at_end {
                    matched = Some(item.to_string());
                    break;
                }
            }
            if end == chars.len() {
                break;
            }
            let next = chars[end].1;
            if !(next.is_ascii_alphabetic() || next == ' ' || next == '-') {
                break;
            }
            end += 1;
        }
        if let Some(item) = matched {
            out.push(item);
        }
    }
    out
}

pub fn project_text(text: &str) -> String {
    let full_text = text.replace("\r\n", "\n").replace('\r', "\n");
    let (own, reported) = split_reported(&full_text);
    let mut claims = Vec::new();
    let first = Regex::new(r"(?i)\b(?:i|i'm|i am|my|me|mine|we|our)\b").expect("first");
    if first.is_match(&own) {
        if Regex::new(r"(?i)\b(?:i'm|i am|identify as)\s+(?:a\s+)?(?:guy|man|male)\b")
            .expect("male")
            .is_match(&own)
        {
            add(&mut claims, "subject user relation gender value male man guy");
        }
        if Regex::new(r"(?i)\b(?:i'm|i am|identify as)\s+(?:a\s+)?(?:girl|woman|female)\b")
            .expect("female")
            .is_match(&own)
        {
            add(&mut claims, "subject user relation gender value female woman girl");
        }
        if let Some(caps) = Regex::new(r"\bmy\s+(?:dad|father|parent)\s*,?\s*([A-Z][a-z]+(?:\s+[A-Z][a-z]+){1,2})")
            .expect("parent")
            .captures(&own)
        {
            add(
                &mut claims,
                &format!(
                    "subject user relation father name {} dad father parent",
                    caps.get(1).map(|m| m.as_str()).unwrap_or("")
                ),
            );
        }
        let date = r"((?:19|20)\d{2}[-/]\d{2}[-/]\d{2}|(?:January|February|March|April|May|June|July|August|September|October|November|December)\s+\d{1,2}(?:,\s*|\s+)(?:19|20)\d{2})";
        for born in findall_group(
            &format!(r"(?i)\b(?:I(?:'m| am)?\s+born|my\s+(?:birthday|birthdate)\s*(?:is|was|:)?)\s*{date}"),
            &own,
            1,
        ) {
            add(
                &mut claims,
                &format!(
                    "subject user relation birthdate value {} born birthday",
                    born.replace('/', "-")
                ),
            );
        }
        let degree = r"((?:Bachelor|Master)(?:\s+of\s+[A-Za-z]+){0,3})";
        for item in findall_group(
            &format!(r"(?i)\bI\s+(?:have|hold|earned|completed|received|got)\s+(?:a\s+)?{degree}\b"),
            &own,
            1,
        ) {
            add(
                &mut claims,
                &format!("subject user relation education degree value {item} bachelor master university"),
            );
        }
        for item in findall_group(
            &format!(r"(?i)\bmy\s+(?:highest\s+)?(?:degree|qualification)\s+(?:is|was)\s+(?:a\s+)?{degree}\b"),
            &own,
            1,
        ) {
            add(
                &mut claims,
                &format!("subject user relation education degree value {item} bachelor master university"),
            );
        }
        let school = r"([A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,5}(?:,\s*[A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,2})?)";
        for item in findall_group(
            &format!(r"\bI\s+(?:studied\s+at|attended|graduated\s+from)\s+{school}"),
            &own,
            1,
        ) {
            add(
                &mut claims,
                &format!("subject user relation university value {item} university college school"),
            );
        }
        let place = r"([A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,3}(?:,\s*[A-Z][A-Za-z]+(?:\s+[A-Z][A-Za-z]+){0,2})?)";
        for item in findall_group(
            &format!(r"\bI\s+(?:grew\s+up|was\s+born|am\s+from|come\s+from)\s+(?:in|near|around)?\s*{place}"),
            &own,
            1,
        ) {
            add(
                &mut claims,
                &format!("subject user relation birthplace value {item} birthplace born raised grew up"),
            );
        }
        for item in findall_group(
            &format!(r"\bI\s+was\s+born\s+and\s+raised\s+in\s+{place}"),
            &own,
            1,
        ) {
            add(
                &mut claims,
                &format!("subject user relation birthplace value {item} birthplace born raised grew up"),
            );
        }
        for item in preference_items(&own, false) {
            let item = item.trim();
            if !item.is_empty() && item.split_whitespace().count() <= 7 {
                add(
                    &mut claims,
                    &format!("subject user relation preference value {}", item.to_ascii_lowercase()),
                );
            }
        }
    }
    let mut by_source: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut order = Vec::new();
    for (source, line) in reported {
        if !by_source.contains_key(&source) {
            order.push(source.clone());
        }
        by_source.entry(source).or_default().push(line);
    }
    for source in order {
        let lines = by_source.get(&source).cloned().unwrap_or_default();
        for item in preference_items(&lines.join("\n"), true) {
            let item = item.trim();
            if !item.is_empty() && item.split_whitespace().count() <= 7 {
                add(
                    &mut claims,
                    &format!(
                        "subject reported-by {source} relation preference value {}",
                        item.to_ascii_lowercase()
                    ),
                );
            }
        }
    }
    let likes = Regex::new(r"\b([A-Z][a-z]{2,})\b[^.?!\n]{0,80}\b(?:likes|enjoys|loves|prefers)\s+([^.,!?\n]{2,80})")
        .expect("likes");
    for caps in likes.captures_iter(&full_text) {
        add(
            &mut claims,
            &format!(
                "subject {} relation preference value {}",
                caps.get(1).map(|m| m.as_str()).unwrap_or(""),
                caps.get(2).map(|m| m.as_str()).unwrap_or("").to_ascii_lowercase()
            ),
        );
    }
    let sports = Regex::new(
        r"(?i)\b([A-Z][a-z]{2,})\b[^.?!\n]{0,100}\b(basketball|soccer|tennis|audiobook|business guide)\b[^.?!\n]{0,100}",
    )
    .expect("sports");
    for caps in sports.captures_iter(&full_text) {
        add(
            &mut claims,
            &format!(
                "subject {} relation preference value {}",
                caps.get(1).map(|m| m.as_str()).unwrap_or(""),
                caps.get(2).map(|m| m.as_str()).unwrap_or("").to_ascii_lowercase()
            ),
        );
    }
    let mut out = String::from("derived=claim-projection-v3\n");
    if !claims.is_empty() {
        out.push_str(&claims.join("\n"));
        out.push('\n');
    }
    out
}

pub fn project_file(view: &Path, output: &Path) -> Result<(), String> {
    let text = fs::read_to_string(view).map_err(|e| e.to_string())?;
    fs::write(output, project_text(&text)).map_err(|e| e.to_string())
}
