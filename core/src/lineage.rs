//! Lineage commands that no longer need the Python helper.

use regex::Regex;
use std::sync::OnceLock;

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "label-validate" => label_validate_cmd(args),
        _ => 64,
    }
}

fn label_validate_cmd(args: &[String]) -> i32 {
    if args.len() != 1 || args[0] == "-h" || args[0] == "--help" {
        if args.first().map(String::as_str) == Some("-h") || args.first().map(String::as_str) == Some("--help") {
            print!("usage: memory_lineage.py label-validate [-h] label\n\npositional arguments:\n  label\n\noptions:\n  -h, --help  show this help message and exit\n");
            return 0;
        }
        return 2;
    }
    let label = args[0].trim();
    let re = label_re();
    if !re.is_match(label) {
        eprintln!("invalid label: use name or name:value (lowercase name)");
        return 65;
    }
    if let Some(value) = label.strip_prefix("outcome:") {
        if !matches!(value, "KEEP" | "STALE" | "REPLACE" | "UNKNOWN") {
            eprintln!("outcome labels must be outcome:KEEP|STALE|REPLACE|UNKNOWN");
            return 65;
        }
    }
    if let Some(value) = label.strip_prefix("constraint:") {
        if !matches!(value, "prohibition" | "non-amplification" | "commitment") {
            eprintln!("constraint labels must be constraint:prohibition|non-amplification|commitment");
            return 65;
        }
    }
    0
}

fn label_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z][a-z0-9-]{0,40}(?::[A-Za-z0-9._/@+-]{1,160})?$").unwrap())
}
