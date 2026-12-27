//! Shared secret detector generated from lib/secret_patterns.py.

use regex::Regex;
use std::sync::OnceLock;

// >>> generated: secret-patterns (edit lib/secret_patterns.py, then run scripts/sync-secret-patterns.py)
const SECRET_SOURCE: &str = r#"-----BEGIN [A-Z ]*PRIVATE KEY-----|(?<![A-Za-z0-9_])sk-(proj-)?[A-Za-z0-9_-]{16,}|(?<![A-Za-z0-9_])AKIA[0-9A-Z]{16}|(?<![A-Za-z0-9_])gh[pousr]_[A-Za-z0-9_]{20,}|(?<![A-Za-z0-9_])xox[baprs]-[A-Za-z0-9-]{10,}|(api[_-]?key|secret|password|token)[ \t\r\f\v]*[:=][ \t\r\f\v]*"?[A-Za-z0-9_./+=-]{16,}"#;
const SECRET_ANY_POSITION_SOURCE: &str = r#"-----BEGIN [A-Z ]*PRIVATE KEY-----|sk-(proj-)?[A-Za-z0-9_-]{16,}|AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|(api[_-]?key|secret|password|token)\s*[:=]\s*"?[A-Za-z0-9_./+=-]{16,}"#;
// <<< generated: secret-patterns

fn rust_pattern(source: &str) -> String {
    format!(
        "(?i){}",
        source.replace("(?<![A-Za-z0-9_])", "(?:^|[^A-Za-z0-9_])")
    )
}

fn secret_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(&rust_pattern(SECRET_SOURCE)).expect("secret pattern"))
}

fn any_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(&rust_pattern(SECRET_ANY_POSITION_SOURCE)).expect("secret any pattern"))
}

pub fn secret_bearing(raw: &[u8]) -> bool {
    secret_re().is_match(&String::from_utf8_lossy(raw))
}

pub fn secret_any(text: &str) -> bool {
    any_re().is_match(text)
}

pub fn secret_matches(text: &str) -> Vec<String> {
    secret_re()
        .find_iter(text)
        .map(|found| {
            let hit = found.as_str();
            if starts_secret(hit) {
                hit.to_string()
            } else {
                let mut chars = hit.chars();
                chars.next();
                chars.as_str().to_string()
            }
        })
        .collect()
}

fn starts_secret(hit: &str) -> bool {
    let lower = hit.to_ascii_lowercase();
    lower.starts_with("-----begin ")
        || lower.starts_with("sk-")
        || lower.starts_with("akia")
        || lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("ghu_")
        || lower.starts_with("ghs_")
        || lower.starts_with("ghr_")
        || lower.starts_with("xox")
        || lower.starts_with("api")
        || lower.starts_with("secret")
        || lower.starts_with("password")
        || lower.starts_with("token")
}
