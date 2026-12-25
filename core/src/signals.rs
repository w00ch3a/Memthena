//! Read-only memory signal commands that no longer need the Python helper.

use crate::facts;
use crate::frontmatter::{self, FieldValue};
use regex::Regex;
use std::fs;
use std::sync::OnceLock;

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "independent-sources" => independent_sources_cmd(args),
        "validate-anchor" => validate_anchor_cmd(args),
        _ => 64,
    }
}

fn independent_sources_cmd(args: &[String]) -> i32 {
    let mut file = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "-h" || arg == "--help" {
            print!("usage: memory_signals.py independent-sources [-h] --file FILE\n\noptions:\n  -h, --help   show this help message and exit\n  --file FILE\n");
            return 0;
        }
        if arg == "--file" {
            let Some(value) = args.get(index + 1) else {
                eprint!("usage: memory_signals.py independent-sources [-h] --file FILE\nmemory_signals.py independent-sources: error: argument --file: expected one argument\n");
                return 2;
            };
            file = Some(value.clone());
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--file=") {
            file = Some(value.to_string());
            index += 1;
            continue;
        }
        eprint!("usage: memory_signals.py [-h]\n                         {{bm25,vault-scan,eval-fairness,raw-baseline,audit-replay,search-prepare,usage,stability,coaccess,triage,intentions,state-fingerprint,brief,notices,pack-group-cap,premise-check,rerank,feedback-attribute,independent-sources,pack-judge,merge-screen,maintenance,doctor,anchors,validate-anchor}}\n                         ...\nmemory_signals.py: error: unrecognized arguments: {arg}\n");
        return 2;
    }
    let Some(file) = file else {
        eprint!("usage: memory_signals.py independent-sources [-h] --file FILE\nmemory_signals.py independent-sources: error: the following arguments are required: --file\n");
        return 2;
    };
    let raw = match fs::read(&file) {
        Ok(raw) => raw,
        Err(err) => {
            eprintln!("memory-signals:error {}", os_error(&file, &err));
            return 65;
        }
    };
    if std::str::from_utf8(&raw).is_err() {
        eprintln!("memory-signals:error not valid UTF-8");
        return 65;
    }
    let doc = match frontmatter::parse_bytes(&raw) {
        Ok(doc) => doc,
        Err(err) => {
            eprintln!("memory-signals:error {err}");
            return 65;
        }
    };
    let (count, voices) = independent_sources(&doc.fields);
    println!("{count}\t{voices}");
    0
}

fn independent_sources(fields: &[(String, FieldValue)]) -> (usize, usize) {
    let mut resources = Vec::new();
    let mut voices = 0usize;
    let mut values: Vec<Option<&FieldValue>> = Vec::new();
    if let Some((_, FieldValue::List(items))) = fields.iter().find(|(key, _)| key == "sources") {
        for item in items {
            match item {
                FieldValue::Map(map) => values.push(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value)),
                other => values.push(Some(other)),
            }
        }
    }
    values.push(fields.iter().find(|(key, _)| key == "brain_source_ref").map(|(_, value)| value));
    for value in values {
        let mut text = clean(value).to_lowercase();
        while text.ends_with('/') {
            text.pop();
        }
        if text.is_empty() {
            continue;
        }
        text = text.split('#').next().unwrap_or("").to_string();
        if voice_re().is_match(&text) {
            voices += 1;
            continue;
        }
        if !resources.iter().any(|item| item == &text) {
            resources.push(text);
        }
    }
    (resources.len() + if voices > 0 { 1 } else { 0 }, voices)
}

fn validate_anchor_cmd(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("usage: memory_signals.py validate-anchor [-h] anchor\n\npositional arguments:\n  anchor\n\noptions:\n  -h, --help  show this help message and exit\n");
        return 0;
    }
    if args.is_empty() {
        eprint!("usage: memory_signals.py validate-anchor [-h] anchor\nmemory_signals.py validate-anchor: error: the following arguments are required: anchor\n");
        return 2;
    }
    if args.len() != 1 {
        eprint!("usage: memory_signals.py [-h]\n                         {{bm25,vault-scan,eval-fairness,raw-baseline,audit-replay,search-prepare,usage,stability,coaccess,triage,intentions,state-fingerprint,brief,notices,pack-group-cap,premise-check,rerank,feedback-attribute,independent-sources,pack-judge,merge-screen,maintenance,doctor,anchors,validate-anchor}}\n                         ...\nmemory_signals.py: error: unrecognized arguments: {}\n", args[1]);
        return 2;
    }
    let Some(caps) = anchor_re().captures(args[0].trim()) else {
        return 65;
    };
    let path = caps.name("path").map(|item| item.as_str()).unwrap_or("");
    if safe_ref(path) {
        0
    } else {
        65
    }
}

fn clean(value: Option<&FieldValue>) -> String {
    facts::python_scalar(value).replace('\t', " ").replace('\r', " ").replace('\n', " ").trim().to_string()
}

fn safe_ref(reference: &str) -> bool {
    let text = reference.trim();
    if text.is_empty() || text.contains('\0') || text.contains('\n') || text.contains('\r') || text.contains('\\') || text.starts_with('/') {
        return false;
    }
    !text.split('/').any(|part| part == "..")
}

fn os_error(path: &str, err: &std::io::Error) -> String {
    if let Some(code) = err.raw_os_error() {
        let message = err.to_string();
        let message = message.split(" (os error").next().unwrap_or(&message);
        format!("[Errno {code}] {message}: '{path}'")
    } else {
        err.to_string()
    }
}

fn voice_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(?:episode|session|agent|hermes|codex|claude|chat|conversation|bot|assistant|turn|subagent)s?(?::|://|/|$)").unwrap())
}

fn anchor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?P<path>[^@\s][^@]*)@(?P<commit>[0-9a-fA-F]{7,40})$").unwrap())
}
