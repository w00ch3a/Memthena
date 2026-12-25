//! Lineage commands that no longer need the Python helper.

use crate::frontmatter::FieldValue;
use crate::signals::{self, Vault};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "label-validate" => label_validate_cmd(args),
        "working" => working_cmd(args),
        "label-append" => label_append_cmd(args),
        "labels" => labels_cmd(args),
        "label-filter" => label_filter_cmd(args),
        "procedures" => procedures_cmd(args),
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

const LEDGER_HEADER: &str = "event_id\trecorded_at\taction\tref\tlabel\ttarget\tactor\treason\tprev";

struct BaseArgs {
    project: String,
    principal: String,
    now: String,
}

fn take_base(args: &[String], index: &mut usize, base: &mut BaseArgs) -> Option<bool> {
    match args[*index].as_str() {
        "--project-dir" => {
            base.project = args.get(*index + 1)?.clone();
            *index += 2;
            Some(true)
        }
        "--principal" => {
            base.principal = args.get(*index + 1)?.clone();
            *index += 2;
            Some(true)
        }
        "--now" => {
            base.now = args.get(*index + 1)?.clone();
            *index += 2;
            Some(true)
        }
        _ => Some(false),
    }
}

fn label_ok(label: &str) -> bool {
    let label = label.trim();
    if !label_re().is_match(label) {
        return false;
    }
    if let Some(value) = label.strip_prefix("outcome:") {
        return matches!(value, "KEEP" | "STALE" | "REPLACE" | "UNKNOWN");
    }
    if let Some(value) = label.strip_prefix("constraint:") {
        return matches!(value, "prohibition" | "non-amplification" | "commitment");
    }
    true
}

fn safe_lineage_ref(reference: &str) -> Option<String> {
    let text = reference.trim();
    if text.is_empty() || text.contains('\0') || text.contains('\n') || text.contains('\r') || text.contains('\\') || text.starts_with('/') {
        return None;
    }
    if text.split('/').any(|part| part == "..") {
        return None;
    }
    let mut text = text.to_string();
    while let Some(rest) = text.strip_prefix("./") {
        text = rest.to_string();
    }
    Some(text)
}

fn resolve_ref(vault: &mut Vault, reference: &str) -> String {
    if reference.starts_with("intentions/") || reference.starts_with("working/") {
        return safe_lineage_ref(reference).unwrap_or_default();
    }
    let Some(target) = vault.resolver.canonical_ref(reference) else {
        return String::new();
    };
    if !vault.resolver.visible(&target, false) {
        return String::new();
    }
    vault.rel(&target)
}

fn read_ledger(root: &Path) -> Vec<HashMap<String, String>> {
    let path = root.join("lineage").join("labels.tsv");
    let mut rows = Vec::new();
    if !path.is_file() || path.is_symlink() {
        return rows;
    }
    let Ok(bytes) = fs::read(&path) else {
        return rows;
    };
    let text = String::from_utf8_lossy(&bytes);
    let names = ["event_id", "recorded_at", "action", "ref", "label", "target", "actor", "reason", "prev"];
    for (number, line) in text.lines().enumerate() {
        if number == 0 || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != names.len() {
            continue;
        }
        let mut row = HashMap::new();
        for (name, value) in names.iter().zip(fields) {
            row.insert((*name).to_string(), value.to_string());
        }
        rows.push(row);
    }
    rows
}

fn verify_ledger(rows: &[HashMap<String, String>]) -> bool {
    let mut prev = "root".to_string();
    for row in rows {
        let body = ["recorded_at", "action", "ref", "label", "target", "actor", "reason"].iter().map(|key| row.get(*key).cloned().unwrap_or_default()).collect::<Vec<_>>().join("|");
        if row.get("prev").map(String::as_str) != Some(prev.as_str()) || row.get("event_id").map(String::as_str) != Some(&sha(&format!("{prev}|{body}"))[..16]) {
            return false;
        }
        prev = row.get("event_id").cloned().unwrap_or_default();
    }
    true
}

fn active_labels(vault: &Vault) -> HashMap<String, HashMap<String, HashMap<String, String>>> {
    let mut result: HashMap<String, HashMap<String, HashMap<String, String>>> = HashMap::new();
    for row in read_ledger(&vault.resolver.root) {
        let bucket = result.entry(row.get("ref").cloned().unwrap_or_default()).or_default();
        match row.get("action").map(String::as_str) {
            Some("label") => {
                bucket.insert(row.get("label").cloned().unwrap_or_default(), row);
            }
            Some("unlabel") => {
                bucket.remove(row.get("label").map(String::as_str).unwrap_or(""));
            }
            _ => {}
        }
    }
    result
}

fn sha_file(path: &Path) -> String {
    fs::read(path).map(|raw| sha_bytes(&raw)).unwrap_or_default()
}

fn sha_bytes(raw: &[u8]) -> String {
    let digest = Sha256::digest(raw);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct ProcedureState {
    state: String,
    reason: String,
    runs: usize,
    contrasts: Vec<String>,
    title: String,
}

fn procedure_lifecycle(vault: &mut Vault, now: i64, source_root: &str) -> Vec<(String, ProcedureState)> {
    let mut procedures = Vec::new();
    for path in vault.semantic_files() {
        let folder = path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()).unwrap_or("");
        let fields = vault.meta(&path).to_vec();
        let kind = signals::clean(Vault::field(&fields, "type"));
        if (folder == "procedures" || kind == "Procedure") && vault.resolver.effective(&path) && vault.resolver.visible(&path, true) {
            procedures.push(path);
        }
    }
    if procedures.is_empty() {
        return Vec::new();
    }
    let mut runs: HashMap<String, Vec<(String, FieldValue)>> = HashMap::new();
    for (_, meta) in vault.frontmatter_dir("runs") {
        if signals::clean(Vault::field(&meta, "type")) == "ProcedureRun" {
            runs.insert(signals::clean(Vault::field(&meta, "brain_run_id")), meta);
        }
    }
    let mut outcomes: HashMap<PathBuf, Vec<(i64, String, bool, Vec<(String, FieldValue)>)>> = HashMap::new();
    for (_, meta) in vault.frontmatter_dir("runs/outcomes") {
        let Some(run) = runs.get(&signals::clean(Vault::field(&meta, "brain_run_id"))).cloned() else {
            continue;
        };
        let Some(target) = vault.resolver.canonical_ref(&signals::clean(Vault::field(&run, "brain_procedure_ref"))) else {
            continue;
        };
        let Some(when) = signals::parse_time(Vault::field(&meta, "brain_observed_at")) else {
            continue;
        };
        outcomes.entry(target).or_default().push((when, signals::clean(Vault::field(&meta, "brain_outcome_status")), signals::clean(Vault::field(&meta, "brain_verification_state")) == "verified", run));
    }
    let drift = signals::code_drift(vault, now, source_root);
    let stored = active_labels(vault);
    let superseded = vault.superseded();
    let mut result = Vec::new();
    for path in procedures {
        let rel = vault.rel(&path);
        let fields = vault.meta(&path).to_vec();
        let current = sha_file(&path);
        let generated = signals::map_field(Vault::field(&fields, "generated"), "at");
        let mut changed = None;
        for stamp in [signals::parse_time(generated), signals::parse_time(Vault::field(&fields, "last_validated_at"))].into_iter().flatten() {
            changed = Some(changed.map(|old: i64| old.max(stamp)).unwrap_or(stamp));
        }
        let mut reset = String::new();
        let source_ref = signals::clean(Vault::field(&fields, "brain_source_ref"));
        let source_hash = signals::clean(Vault::field(&fields, "brain_source_hash_sha256"));
        if source_ref.starts_with("sources/") && !source_hash.is_empty() && sha_file(&vault.resolver.root.join(&source_ref)) != source_hash {
            reset = "evidence-changed".into();
        }
        for dep in signals::ref_list(Vault::field(&fields, "brain_depends_on")) {
            if let Some(target) = vault.resolver.canonical_ref(&dep) {
                if superseded.iter().any(|item| item == &target) || !vault.resolver.effective(&target) {
                    if reset.is_empty() {
                        reset = "dependency-changed".into();
                    }
                }
            } else if reset.is_empty() {
                reset = "dependency-changed".into();
            }
        }
        if reset.is_empty() && drift.contains_key(&rel) {
            reset = "code-changed".into();
        }
        let mut epoch = Vec::new();
        let mut rows = outcomes.get(&path).cloned().unwrap_or_default();
        rows.sort_by_key(|row| row.0);
        for (when, status, verified, run) in rows {
            let run_hash = signals::clean(Vault::field(&run, "brain_procedure_hash_sha256"));
            if !run_hash.is_empty() {
                if run_hash != current {
                    continue;
                }
            } else if let Some(changed) = changed {
                let started = signals::parse_time(Vault::field(&run, "brain_started_at")).unwrap_or(when);
                if started < changed {
                    continue;
                }
            }
            epoch.push((status, verified));
        }
        let recent: Vec<&str> = epoch.iter().rev().take(5).rev().map(|row| row.0.as_str()).collect();
        let successes = recent.iter().filter(|status| **status == "success").count();
        let retired = stored.get(&rel).map(|labels| labels.contains_key("retired")).unwrap_or(false) || signals::clean(Vault::field(&fields, "status")) == "deprecated";
        let (state, why) = if retired {
            ("retired".to_string(), "retired by label or status".to_string())
        } else if !reset.is_empty() {
            ("trial".to_string(), format!("reset: {reset}; re-run to rebuild trust"))
        } else if epoch.len() >= 3 && epoch.iter().rev().take(3).all(|row| row.0 == "failed") {
            ("retired".to_string(), "last 3 runs failed since its last change".to_string())
        } else if recent.len() >= 5 && successes >= 4 && !recent.iter().rev().take(3).any(|status| *status == "failed") && epoch.iter().rev().take(5).any(|row| row.0 == "success" && row.1) {
            ("stable".to_string(), format!("{successes} of the last {} runs succeeded, at least one verified", recent.len()))
        } else if epoch.len() >= 2 && recent.last() == Some(&"success") && recent.get(recent.len().saturating_sub(2)) != Some(&"failed") {
            ("active".to_string(), format!("{successes} of the last {} runs succeeded", recent.len()))
        } else if epoch.is_empty() {
            ("trial".to_string(), "no runs since its last change".to_string())
        } else {
            ("trial".to_string(), format!("{successes} of the last {} runs succeeded", recent.len()))
        };
        let mut contrasts = HashSet::new();
        for reference in signals::ref_list(Vault::field(&fields, "brain_contrasts")) {
            if let Some(target) = vault.resolver.canonical_ref(&reference) {
                if target != path {
                    contrasts.insert(vault.rel(&target));
                }
            }
        }
        result.push((rel, ProcedureState { state, reason: why, runs: epoch.len(), contrasts: contrasts.into_iter().collect(), title: vault.title(&path) }));
    }
    let names: Vec<String> = result.iter().map(|row| row.0.clone()).collect();
    let pairs: Vec<(String, Vec<String>)> = result.iter().map(|row| (row.0.clone(), row.1.contrasts.clone())).collect();
    for (rel, contrasts) in pairs {
        for other in contrasts {
            if !names.iter().any(|name| name == &other) {
                continue;
            }
            if let Some(row) = result.iter_mut().find(|row| row.0 == other) {
                if !row.1.contrasts.iter().any(|item| item == &rel) {
                    row.1.contrasts.push(rel.clone());
                }
            }
        }
    }
    for row in &mut result {
        row.1.contrasts.sort();
    }
    result
}

fn derived_labels(vault: &mut Vault) -> HashMap<String, Vec<(String, String, String)>> {
    let mut out: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
    for path in vault.semantic_files() {
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        let rel = vault.rel(&path);
        let stamp = signals::iso(signals::record_created(&fields));
        let key = signals::clean(Vault::field(&fields, "brain_state_key"));
        if !key.is_empty() {
            out.entry(rel.clone()).or_default().push((format!("state:{key}"), String::new(), stamp.clone()));
        }
        for (field, label) in [("brain_supersedes", "superseded-by"), ("brain_version_of", "revised")] {
            for reference in signals::ref_list(Vault::field(&fields, field)) {
                let Some(target) = vault.resolver.canonical_ref(&reference) else {
                    continue;
                };
                if target == path || !vault.resolver.visible(&target, true) {
                    continue;
                }
                let target_rel = vault.rel(&target);
                out.entry(target_rel).or_default().push((label.to_string(), rel.clone(), stamp.clone()));
                out.entry(rel.clone()).or_default().push((if label == "superseded-by" { "supersedes".into() } else { "revision-of".into() }, vault.rel(&target), stamp.clone()));
            }
        }
    }
    let retractions = vault.resolver.root.join("okf").join("retractions");
    if retractions.is_dir() {
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(&retractions) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        for path in paths {
            let Ok(raw) = fs::read(&path) else { continue; };
            let Ok(doc) = crate::frontmatter::parse_bytes(&raw) else { continue; };
            let mut fields = doc.fields;
            signals::normalize_yaml_timestamps(&raw, &mut fields);
            let Some(target) = vault.resolver.canonical_ref(&signals::clean(Vault::field(&fields, "brain_retracts"))) else {
                continue;
            };
            if !vault.resolver.visible(&target, true) {
                continue;
            }
            let generated = signals::map_field(Vault::field(&fields, "generated"), "at");
            let stamp = signals::iso(signals::parse_time(generated));
            let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
            out.entry(vault.rel(&target)).or_default().push(("retracted".into(), format!("okf/retractions/{name}"), stamp));
        }
    }
    let now = signals::now_from("").unwrap_or(0);
    for (rel, row) in procedure_lifecycle(vault, now, "") {
        out.entry(rel).or_default().push((format!("procedure:{}", row.state), String::new(), String::new()));
    }
    for (path, meta) in vault.frontmatter_dir("intentions") {
        if signals::clean(Vault::field(&meta, "type")) != "Intention" {
            continue;
        }
        let status = {
            let value = signals::clean(Vault::field(&meta, "brain_intention_status"));
            if value.is_empty() { "open".to_string() } else { value }
        };
        if status != "open" {
            let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
            out.entry(format!("intentions/{name}")).or_default().push((format!("intention-{status}"), String::new(), signals::clean(Vault::field(&meta, "brain_closed_at"))));
        }
    }
    out
}

fn label_matches(names: &[String], wanted: &str) -> bool {
    names.iter().any(|name| name == wanted || name.split(':').next() == Some(wanted))
}

fn labels_for(stored: &HashMap<String, HashMap<String, HashMap<String, String>>>, derived: &HashMap<String, Vec<(String, String, String)>>, reference: &str) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(labels) = stored.get(reference) {
        names.extend(labels.keys().cloned());
    }
    if let Some(items) = derived.get(reference) {
        for (label, target, _) in items {
            names.push(if !target.is_empty() && label == "superseded-by" { format!("{label}:{target}") } else { label.clone() });
        }
        for (label, _, _) in items {
            if label == "superseded-by" {
                names.push(label.clone());
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

fn label_append_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut action = None;
    let mut reference = None;
    let mut label = None;
    let mut target = String::new();
    let mut actor = "operator".to_string();
    let mut reason = None;
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--action" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                action = Some(value.clone());
                index += 2;
            }
            "--ref" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                reference = Some(value.clone());
                index += 2;
            }
            "--label" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                label = Some(value.clone());
                index += 2;
            }
            "--target" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                target = value.clone();
                index += 2;
            }
            "--actor" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                actor = value.clone();
                index += 2;
            }
            "--reason" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                reason = Some(value.clone());
                index += 2;
            }
            _ => return 2,
        }
    }
    let (Some(action), Some(reference), Some(label), Some(reason)) = (action, reference, label, reason) else { return 2; };
    if base.project.is_empty() || !matches!(action.as_str(), "label" | "unlabel") {
        return 2;
    }
    let mut vault = Vault::new(&base.project, &base.principal);
    let resolved = resolve_ref(&mut vault, &reference);
    if resolved.is_empty() {
        eprintln!("unknown or hidden record: {reference}");
        return 66;
    }
    let mut resolved_target = String::new();
    if !target.is_empty() {
        resolved_target = resolve_ref(&mut vault, &target);
        if resolved_target.is_empty() {
            eprintln!("unknown or hidden target: {target}");
            return 66;
        }
    }
    if !label_ok(&label) {
        let _ = label_validate_cmd(&[label]);
        return 65;
    }
    let rows = read_ledger(&vault.resolver.root);
    if !rows.is_empty() && !verify_ledger(&rows) {
        eprintln!("label ledger hash chain is broken; refusing to append");
        return 65;
    }
    let current = active_labels(&vault);
    if action == "label" {
        if let Some(row) = current.get(&resolved).and_then(|labels| labels.get(&label)) {
            if row.get("target").map(String::as_str) == Some(resolved_target.as_str()) {
                println!("label=unchanged ref={resolved} label={label} event_id={}", row.get("event_id").cloned().unwrap_or_default());
                return 0;
            }
        }
    }
    if action == "unlabel" && current.get(&resolved).and_then(|labels| labels.get(&label)).is_none() {
        eprintln!("label {label} is not active on {resolved}");
        return 65;
    }
    let stamp = match now_iso(&base.now) {
        Ok(stamp) => stamp,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let prev = rows.last().and_then(|row| row.get("event_id").cloned()).unwrap_or_else(|| "root".into());
    let fields = [stamp, action.clone(), resolved.clone(), label.clone(), resolved_target.clone(), one(&actor, 80), one(&reason, 300)];
    let event_id = sha(&format!("{prev}|{}", fields.join("|")));
    let event_id = &event_id[..16];
    let path = vault.resolver.root.join("lineage").join("labels.tsv");
    if fs::create_dir_all(path.parent().unwrap()).is_err() {
        return 1;
    }
    let new = !path.exists();
    let Ok(mut stream) = OpenOptions::new().create(true).append(true).open(&path) else { return 1; };
    if new && stream.write_all(format!("{LEDGER_HEADER}\n").as_bytes()).is_err() {
        return 1;
    }
    let line = format!("{event_id}\t{}\t{prev}\n", fields.join("\t"));
    if stream.write_all(line.as_bytes()).is_err() {
        return 1;
    }
    println!("label={action} ref={resolved} label_name={label} target={} event_id={event_id}", if resolved_target.is_empty() { "-" } else { resolved_target.as_str() });
    0
}

fn labels_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut reference = String::new();
    let mut label = String::new();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--ref" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                reference = value.clone();
                index += 2;
            }
            "--label" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                label = value.clone();
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    if base.project.is_empty() {
        return 2;
    }
    let mut vault = Vault::new(&base.project, &base.principal);
    let stored = active_labels(&vault);
    let derived = derived_labels(&mut vault);
    let mut refs: Vec<String> = stored.keys().chain(derived.keys()).cloned().collect();
    refs.sort();
    refs.dedup();
    if !reference.is_empty() {
        let wanted = {
            let resolved = resolve_ref(&mut vault, &reference);
            if resolved.is_empty() { reference.clone() } else { resolved }
        };
        refs.retain(|item| item == &wanted);
    }
    let mut rows = Vec::new();
    for item in &refs {
        if let Some(labels) = stored.get(item) {
            let mut names: Vec<_> = labels.keys().cloned().collect();
            names.sort();
            for name in names {
                let row = &labels[&name];
                rows.push((item.clone(), name, row.get("target").cloned().unwrap_or_default(), "ledger".to_string(), row.get("recorded_at").cloned().unwrap_or_default(), row.get("reason").cloned().unwrap_or_default(), row.get("event_id").cloned().unwrap_or_default()));
            }
        }
        if let Some(items) = derived.get(item) {
            for (name, target, at) in items {
                rows.push((item.clone(), name.clone(), target.clone(), "derived".to_string(), at.clone(), String::new(), String::new()));
            }
        }
    }
    if !label.is_empty() {
        rows.retain(|row| label_matches(&[row.1.clone()], &label));
    }
    rows.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)).then(left.4.cmp(&right.4)));
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"ledger_verified\":");
        out.push_str(if verify_ledger(&read_ledger(&vault.resolver.root)) { "true" } else { "false" });
        out.push_str(",\"labels\":[");
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push('{');
            for (key_index, (key, value)) in [("ref", row.0.as_str()), ("label", row.1.as_str()), ("target", row.2.as_str()), ("source", row.3.as_str()), ("at", row.4.as_str()), ("reason", row.5.as_str()), ("event_id", row.6.as_str())].iter().enumerate() {
                if key_index > 0 {
                    out.push(',');
                }
                json_string(key, &mut out);
                out.push(':');
                json_string(value, &mut out);
            }
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("ref\tlabel\ttarget\tsource\tat\treason");
    for row in rows {
        println!("{}\t{}\t{}\t{}\t{}\t{}", row.0, row.1, if row.2.is_empty() { "-" } else { row.2.as_str() }, row.3, if row.4.is_empty() { "-" } else { row.4.as_str() }, if row.5.is_empty() { "-" } else { row.5.as_str() });
    }
    0
}

fn label_filter_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut ranked = None;
    let mut with_label = Vec::new();
    let mut without_label = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--ranked" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                ranked = Some(value.clone());
                index += 2;
            }
            "--with-label" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                with_label.push(value.clone());
                index += 2;
            }
            "--without-label" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                without_label.push(value.clone());
                index += 2;
            }
            _ => return 2,
        }
    }
    let (false, Some(ranked)) = (base.project.is_empty(), ranked) else { return 2; };
    let mut vault = Vault::new(&base.project, &base.principal);
    let stored = active_labels(&vault);
    let derived = derived_labels(&mut vault);
    let Ok(text) = fs::read_to_string(&ranked) else { return 1; };
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let reference = line.split('\t').next().unwrap_or("");
        let names = labels_for(&stored, &derived, reference);
        if with_label.iter().any(|want| !label_matches(&names, want)) {
            continue;
        }
        if without_label.iter().any(|drop| label_matches(&names, drop)) {
            continue;
        }
        println!("{line}");
    }
    0
}

fn procedures_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut source_root = String::new();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--source-root" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                source_root = value.clone();
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    if base.project.is_empty() {
        return 2;
    }
    let now = match signals::now_from(&base.now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(&base.project, &base.principal);
    let mut states = procedure_lifecycle(&mut vault, now, &source_root);
    states.sort_by(|left, right| left.0.cmp(&right.0));
    if json {
        let mut out = String::from("{");
        for (index, (rel, row)) in states.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            json_ascii(rel, &mut out);
            out.push_str(": {");
            json_ascii("contrasts", &mut out);
            out.push_str(": [");
            for (item_index, item) in row.contrasts.iter().enumerate() {
                if item_index > 0 {
                    out.push_str(", ");
                }
                json_ascii(item, &mut out);
            }
            out.push_str("], ");
            json_ascii("reason", &mut out);
            out.push_str(": ");
            json_ascii(&row.reason, &mut out);
            out.push_str(", ");
            json_ascii("runs", &mut out);
            out.push_str(&format!(": {}, ", row.runs));
            json_ascii("state", &mut out);
            out.push_str(": ");
            json_ascii(&row.state, &mut out);
            out.push_str(", ");
            json_ascii("title", &mut out);
            out.push_str(": ");
            json_ascii(&row.title, &mut out);
            out.push('}');
        }
        out.push('}');
        println!("{out}");
        return 0;
    }
    println!("procedure\tstate\truns_since_change\treason\tcontrasts");
    for (rel, row) in states {
        println!("{rel}\t{}\t{}\t{}\t{}", row.state, row.runs, row.reason, if row.contrasts.is_empty() { "-".to_string() } else { row.contrasts.join(",") });
    }
    0
}

fn json_ascii(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
