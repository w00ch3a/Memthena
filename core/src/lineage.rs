//! Lineage commands that no longer need the Python helper.

use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "label-validate" => label_validate_cmd(args),
        "working" => working_cmd(args),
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

const WORKING_HEADER: &str = "event_id\trecorded_at\taction\titem_id\tkind\tsession\ttext";

fn working_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut now = String::new();
    let mut action = None;
    let mut text = String::new();
    let mut kind = "todo".to_string();
    let mut session = String::new();
    let mut item = String::new();
    let mut status = "open".to_string();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--project-dir" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                project = Some(value.clone());
                index += 2;
            }
            "--principal" => index += 2,
            "--now" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                now = value.clone();
                index += 2;
            }
            "--action" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                action = Some(value.clone());
                index += 2;
            }
            "--text" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                text = value.clone();
                index += 2;
            }
            "--kind" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                kind = value.clone();
                index += 2;
            }
            "--session" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                session = value.clone();
                index += 2;
            }
            "--item" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                item = value.clone();
                index += 2;
            }
            "--status" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                status = value.clone();
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(action)) = (project, action) else { return 2; };
    if !matches!(action.as_str(), "add" | "list" | "done" | "drop") || !matches!(status.as_str(), "open" | "all") {
        return 2;
    }
    let root = fs::canonicalize(&project).unwrap_or_else(|_| PathBuf::from(&project));
    let stamp = match now_iso(&now) {
        Ok(stamp) => stamp,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    if action == "list" {
        let items = if status == "open" { open_working(&root, &session) } else { read_working(&root) };
        if json {
            let mut out = String::from("{\"status\":\"ok\",\"items\":[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_item_json(item, status == "open", &mut out);
            }
            out.push_str("]}");
            println!("{out}");
            return 0;
        }
        println!("item_id\tkind\tsession\tstatus\trecorded_at\ttext");
        for item in items {
            let state = item.get("status").cloned().unwrap_or_else(|| item.get("action").cloned().unwrap_or_default());
            println!("{}\t{}\t{}\t{}\t{}\t{}", item.get("item_id").cloned().unwrap_or_default(), item.get("kind").cloned().unwrap_or_default(), item.get("session").cloned().unwrap_or_default(), state, item.get("recorded_at").cloned().unwrap_or_default(), item.get("text").cloned().unwrap_or_default());
        }
        return 0;
    }
    let fields;
    let item_id;
    if action == "add" {
        if !matches!(kind.as_str(), "todo" | "binding" | "constraint") {
            eprintln!("--kind must be todo, binding or constraint");
            return 64;
        }
        item_id = format!("wm_{}", &sha(&format!("{text}|{kind}|{session}|{stamp}"))[..12]);
        let session_text = {
            let cleaned = one(&session, 80);
            if cleaned.is_empty() { "-".to_string() } else { cleaned }
        };
        fields = vec![stamp, "add".into(), item_id.clone(), kind, session_text, one(&text, 300)];
    } else {
        let open: Vec<String> = open_working(&root, "").into_iter().filter_map(|row| row.get("item_id").cloned()).collect();
        if !open.iter().any(|id| id == &item) {
            eprintln!("working item is not open: {item}");
            return 65;
        }
        item_id = item;
        let note = if text.is_empty() { action.clone() } else { text };
        fields = vec![stamp, action.clone(), item_id.clone(), "-".into(), "-".into(), one(&note, 300)];
    }
    let path = root.join("working").join("items.tsv");
    if let Some(parent) = path.parent() {
        if fs::create_dir_all(parent).is_err() {
            return 1;
        }
    }
    let new = !path.exists();
    let Ok(mut stream) = OpenOptions::new().create(true).append(true).open(&path) else { return 1; };
    if new && stream.write_all(format!("{WORKING_HEADER}\n").as_bytes()).is_err() {
        return 1;
    }
    let event = sha(&fields.join("|"));
    let line = format!("{}\t{}\n", &event[..16], fields.join("\t"));
    if stream.write_all(line.as_bytes()).is_err() {
        return 1;
    }
    println!("working={action} item_id={item_id}");
    0
}

fn read_working(root: &Path) -> Vec<HashMap<String, String>> {
    let path = root.join("working").join("items.tsv");
    let mut rows = Vec::new();
    if !path.is_file() || path.is_symlink() {
        return rows;
    }
    let Ok(text) = fs::read_to_string(&path) else { return rows; };
    let names = ["event_id", "recorded_at", "action", "item_id", "kind", "session", "text"];
    for (number, line) in text.lines().enumerate() {
        let fields: Vec<&str> = line.split('\t').collect();
        if number > 0 && fields.len() == names.len() {
            let mut row = HashMap::new();
            for (name, value) in names.iter().zip(fields) {
                row.insert((*name).to_string(), value.to_string());
            }
            rows.push(row);
        }
    }
    rows
}

pub(crate) fn open_working(root: &Path, session: &str) -> Vec<HashMap<String, String>> {
    let mut items: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut order = Vec::new();
    for row in read_working(root) {
        let id = row.get("item_id").cloned().unwrap_or_default();
        if row.get("action").map(String::as_str) == Some("add") {
            let mut item = row.clone();
            item.insert("status".into(), "open".into());
            if !items.contains_key(&id) {
                order.push(id.clone());
            }
            items.insert(id, item);
        } else if let Some(item) = items.get_mut(&id) {
            item.insert("status".into(), row.get("action").cloned().unwrap_or_default());
        }
    }
    let mut result: Vec<HashMap<String, String>> = order.into_iter().filter_map(|id| items.remove(&id)).filter(|item| {
        item.get("status").map(String::as_str) == Some("open") && (session.is_empty() || matches!(item.get("session").map(String::as_str), Some("") | Some("-")) || item.get("session").map(String::as_str) == Some(session))
    }).collect();
    result.sort_by(|left, right| left.get("recorded_at").cmp(&right.get("recorded_at")).then(left.get("item_id").cmp(&right.get("item_id"))));
    result
}

fn write_item_json(item: &HashMap<String, String>, open: bool, out: &mut String) {
    let keys: &[&str] = if open {
        &["event_id", "recorded_at", "action", "item_id", "kind", "session", "text", "status"]
    } else {
        &["event_id", "recorded_at", "action", "item_id", "kind", "session", "text"]
    };
    out.push('{');
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        json_string(key, out);
        out.push(':');
        json_string(item.get(*key).map(String::as_str).unwrap_or(""), out);
    }
    out.push('}');
}

fn json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn sha(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn one(text: &str, limit: usize) -> String {
    let mut value = String::new();
    let mut spaced = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            spaced = !value.is_empty();
            continue;
        }
        if spaced {
            value.push(' ');
            spaced = false;
        }
        if ch != '\t' {
            value.push(ch);
        }
    }
    if value.chars().count() <= limit {
        value
    } else {
        let clipped: String = value.chars().take(limit.saturating_sub(1)).collect();
        format!("{}…", clipped.trim_end())
    }
}

fn now_iso(value: &str) -> Result<String, String> {
    if !value.is_empty() {
        return parse_stamp(value).ok_or_else(|| "memory-signals: --now must be an ISO-8601 datetime with timezone".into());
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs()).unwrap_or(0);
    Ok(format_stamp(secs as i64))
}

fn parse_stamp(value: &str) -> Option<String> {
    let text = value.trim().replace('Z', "+00:00");
    // Accept the same timezone-qualified stamps the Python helper accepts, then print UTC Z.
    let (date, rest) = text.split_once('T')?;
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    let (time, offset) = if let Some(index) = rest.rfind('+') {
        (&rest[..index], &rest[index..])
    } else if let Some(index) = rest.rfind('-') {
        (&rest[..index], &rest[index..])
    } else {
        return None;
    };
    let mut clock = time.split(':');
    let hour: i32 = clock.next()?.parse().ok()?;
    let minute: i32 = clock.next()?.parse().ok()?;
    let second: i32 = clock.next().unwrap_or("0").split('.').next()?.parse().ok()?;
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let offset = offset.trim_start_matches(['+', '-']);
    let mut off = offset.split(':');
    let off_h: i32 = off.next()?.parse().ok()?;
    let off_m: i32 = off.next().unwrap_or("0").parse().ok()?;
    let mut total = hour * 3600 + minute * 60 + second - sign * (off_h * 3600 + off_m * 60);
    let mut day_shift = 0;
    while total < 0 {
        total += 86400;
        day_shift -= 1;
    }
    while total >= 86400 {
        total -= 86400;
        day_shift += 1;
    }
    let days = days_from_civil(year, month, day) + day_shift;
    let (year, month, day) = civil_from_days(days);
    Some(format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", total / 3600, (total % 3600) / 60, total % 60))
}

fn format_stamp(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", tod / 3600, (tod % 3600) / 60, tod % 60)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp as u64 + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}
