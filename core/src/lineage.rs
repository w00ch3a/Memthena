//! Lineage commands that no longer need the Python helper.

use crate::frontmatter::{self, FieldValue};
use crate::signals::{self, Vault};
use crate::vault;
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
        "lineage" => lineage_cmd(args),
        "invalidate" => invalidate_cmd(args),
        "recency" => recency_cmd(args),
        "gates" => gates_cmd(args),
        "sufficiency" => sufficiency_cmd(args),
        "summaries" => summaries_cmd(args),
        "state" => state_cmd(args),
        other => crate::lineage_rest::run(other, args),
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

pub(crate) fn json_string(text: &str, out: &mut String) {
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

pub(crate) fn sha(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn one(text: &str, limit: usize) -> String {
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

pub(crate) struct BaseArgs {
    pub(crate) project: String,
    pub(crate) principal: String,
    pub(crate) now: String,
}

pub(crate) fn take_base(args: &[String], index: &mut usize, base: &mut BaseArgs) -> Option<bool> {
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

pub(crate) fn read_ledger(root: &Path) -> Vec<HashMap<String, String>> {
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

pub(crate) fn active_labels(vault: &Vault) -> HashMap<String, HashMap<String, HashMap<String, String>>> {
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

pub(crate) fn sha_file(path: &Path) -> String {
    fs::read(path).map(|raw| sha_bytes(&raw)).unwrap_or_default()
}

pub(crate) fn sha_bytes(raw: &[u8]) -> String {
    let digest = Sha256::digest(raw);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) struct ProcedureState {
    pub(crate) state: String,
    pub(crate) reason: String,
    pub(crate) runs: usize,
    pub(crate) contrasts: Vec<String>,
    pub(crate) title: String,
}

pub(crate) fn procedure_lifecycle(vault: &mut Vault, now: i64, source_root: &str) -> Vec<(String, ProcedureState)> {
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

pub(crate) fn derived_labels(vault: &mut Vault) -> HashMap<String, Vec<(String, String, String)>> {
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

pub(crate) fn labels_for(stored: &HashMap<String, HashMap<String, HashMap<String, String>>>, derived: &HashMap<String, Vec<(String, String, String)>>, reference: &str) -> Vec<String> {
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

const CHANGE_LABELS: &[&str] = &["superseded-by", "revised", "retired", "retracted", "outcome", "decision-point", "branch"];
const STOP: &[&str] = &["the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "with", "is", "are", "was", "were", "be", "by", "at", "as", "it", "this", "that", "from", "what", "which", "how", "why", "when", "who", "does", "do", "did", "not"];

pub(crate) fn terms(text: &str) -> Vec<String> {
    let mut seen = Vec::new();
    let mut token = String::new();
    for ch in text.to_lowercase().chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            token.push(ch);
            continue;
        }
        if token.len() > 2 && !STOP.iter().any(|word| *word == token) && !seen.iter().any(|item| item == &token) {
            seen.push(token.clone());
        }
        token.clear();
    }
    seen
}

fn component(vault: &mut Vault, seeds: &HashSet<String>, stored: &HashMap<String, HashMap<String, HashMap<String, String>>>, derived: &HashMap<String, Vec<(String, String, String)>>) -> HashSet<String> {
    let mut edges: HashMap<String, HashSet<String>> = HashMap::new();
    let link = |edges: &mut HashMap<String, HashSet<String>>, left: &str, right: &str| {
        if !left.is_empty() && !right.is_empty() && left != right {
            edges.entry(left.to_string()).or_default().insert(right.to_string());
            edges.entry(right.to_string()).or_default().insert(left.to_string());
        }
    };
    for (reference, items) in derived {
        for (label, target, _) in items {
            if matches!(label.as_str(), "superseded-by" | "supersedes" | "revised" | "revision-of") {
                link(&mut edges, reference, target);
            }
        }
    }
    for (reference, labels) in stored {
        for row in labels.values() {
            link(&mut edges, reference, row.get("target").map(String::as_str).unwrap_or(""));
        }
    }
    for path in vault.semantic_files() {
        let fields = vault.meta(&path).to_vec();
        for field in ["brain_depends_on", "brain_derived_from"] {
            for raw in signals::ref_list(Vault::field(&fields, field)) {
                if let Some(target) = vault.resolver.canonical_ref(&raw) {
                    if vault.resolver.visible(&target, true) {
                        let left = vault.rel(&path);
                        let right = vault.rel(&target);
                        link(&mut edges, &left, &right);
                    }
                }
            }
        }
    }
    let mut seen = seeds.clone();
    let mut frontier = seeds.clone();
    for _ in 0..6 {
        let mut next = HashSet::new();
        for reference in &frontier {
            if let Some(neighbors) = edges.get(reference) {
                for neighbor in neighbors {
                    if !seen.contains(neighbor) {
                        next.insert(neighbor.clone());
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        seen.extend(next.iter().cloned());
        frontier = next;
    }
    seen.into_iter().filter(|reference| !reference.starts_with("okf/retractions/")).collect()
}

struct LineageEvent {
    at: String,
    reference: String,
    title: String,
    event: String,
    detail: String,
    changed: bool,
    source: String,
    event_id: Option<String>,
}

fn lineage_events(vault: &mut Vault, refs: &HashSet<String>, stored: &HashMap<String, HashMap<String, HashMap<String, String>>>, derived: &HashMap<String, Vec<(String, String, String)>>) -> Vec<LineageEvent> {
    let mut events = Vec::new();
    let mut ordered: Vec<String> = refs.iter().cloned().collect();
    ordered.sort();
    for reference in ordered {
        let path = vault.resolver.canonical_ref(&reference);
        let title = if let Some(path) = path.as_ref() { vault.title(path) } else { reference.clone() };
        if let Some(path) = path.as_ref() {
            let fields = vault.meta(path).to_vec();
            events.push(LineageEvent { at: signals::iso(signals::record_created(&fields)), reference: reference.clone(), title: title.clone(), event: "recorded".into(), detail: String::new(), changed: false, source: "record".into(), event_id: None });
        }
        if let Some(items) = derived.get(&reference) {
            for (label, target, at) in items {
                if label == "supersedes" || label == "revision-of" {
                    let other = vault.resolver.canonical_ref(target);
                    let other_title = if let Some(path) = other.as_ref() { vault.title(path) } else { target.clone() };
                    events.push(LineageEvent { at: at.clone(), reference: reference.clone(), title: title.clone(), event: label.clone(), detail: format!("{target} ({other_title})"), changed: true, source: "derived".into(), event_id: None });
                } else if label == "retracted" {
                    events.push(LineageEvent { at: at.clone(), reference: reference.clone(), title: title.clone(), event: "retracted".into(), detail: target.clone(), changed: true, source: "derived".into(), event_id: None });
                }
            }
        }
        if let Some(labels) = stored.get(&reference) {
            for (label, row) in labels {
                let name = label.split(':').next().unwrap_or(label);
                let target = row.get("target").cloned().unwrap_or_default();
                let reason = row.get("reason").cloned().unwrap_or_default();
                let detail = if target.is_empty() { reason } else { format!("{target} — {reason}") };
                events.push(LineageEvent {
                    at: row.get("recorded_at").cloned().unwrap_or_default(),
                    reference: reference.clone(),
                    title: title.clone(),
                    event: format!("label {label}"),
                    detail,
                    changed: CHANGE_LABELS.iter().any(|item| *item == name) && label != "outcome:KEEP",
                    source: "ledger".into(),
                    event_id: row.get("event_id").cloned(),
                });
            }
        }
    }
    for row in read_ledger(&vault.resolver.root) {
        if row.get("action").map(String::as_str) == Some("unlabel") && refs.contains(row.get("ref").map(String::as_str).unwrap_or("")) {
            let reference = row.get("ref").cloned().unwrap_or_default();
            events.push(LineageEvent {
                at: row.get("recorded_at").cloned().unwrap_or_default(),
                reference: reference.clone(),
                title: reference,
                event: format!("unlabel {}", row.get("label").cloned().unwrap_or_default()),
                detail: row.get("reason").cloned().unwrap_or_default(),
                changed: false,
                source: "ledger".into(),
                event_id: row.get("event_id").cloned(),
            });
        }
    }
    events.sort_by(|left, right| {
        let left_at = if left.at.is_empty() { "9999" } else { left.at.as_str() };
        let right_at = if right.at.is_empty() { "9999" } else { right.at.as_str() };
        left_at.cmp(right_at).then(left.reference.cmp(&right.reference)).then(left.event.cmp(&right.event))
    });
    events
}

fn current_heads(refs: &HashSet<String>, derived: &HashMap<String, Vec<(String, String, String)>>, stored: &HashMap<String, HashMap<String, HashMap<String, String>>>) -> Vec<String> {
    let mut heads = Vec::new();
    let mut ordered: Vec<String> = refs.iter().cloned().collect();
    ordered.sort();
    for reference in ordered {
        let mut names = Vec::new();
        if let Some(items) = derived.get(&reference) {
            names.extend(items.iter().map(|item| item.0.clone()));
        }
        if let Some(labels) = stored.get(&reference) {
            names.extend(labels.keys().cloned());
        }
        if names.iter().any(|name| name == "superseded-by" || name == "retracted") {
            continue;
        }
        if names.iter().any(|name| name == "retired" || name == "outcome:STALE" || name == "outcome:REPLACE") {
            continue;
        }
        heads.push(reference);
    }
    heads
}

fn render_tree(vault: &mut Vault, refs: &HashSet<String>, derived: &HashMap<String, Vec<(String, String, String)>>, stored: &HashMap<String, HashMap<String, HashMap<String, String>>>) -> Vec<String> {
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut has_parent = HashSet::new();
    for reference in refs {
        if let Some(items) = derived.get(reference) {
            for (label, target, _) in items {
                if (label == "supersedes" || label == "revision-of") && refs.contains(target) {
                    children.entry(target.clone()).or_default().push(reference.clone());
                    has_parent.insert(reference.clone());
                }
            }
        }
        if let Some(labels) = stored.get(reference) {
            for (label, row) in labels {
                let name = label.split(':').next().unwrap_or(label);
                let target = row.get("target").cloned().unwrap_or_default();
                if (name == "superseded-by" || name == "branch") && refs.contains(&target) {
                    children.entry(reference.clone()).or_default().push(target.clone());
                    has_parent.insert(target);
                }
            }
        }
    }
    let mut lines = Vec::new();
    let mut roots: Vec<String> = refs.iter().filter(|reference| !has_parent.contains(*reference)).cloned().collect();
    roots.sort();
    for root in roots {
        walk_tree(vault, &root, "", &HashSet::new(), derived, stored, &children, &mut lines);
    }
    lines
}

fn walk_tree(vault: &mut Vault, reference: &str, prefix: &str, seen: &HashSet<String>, derived: &HashMap<String, Vec<(String, String, String)>>, stored: &HashMap<String, HashMap<String, HashMap<String, String>>>, children: &HashMap<String, Vec<String>>, lines: &mut Vec<String>) {
    let path = vault.resolver.canonical_ref(reference);
    let title = if let Some(path) = path.as_ref() { vault.title(path) } else { reference.to_string() };
    let marks: Vec<String> = labels_for(stored, derived, reference).into_iter().filter(|label| {
        let name = label.split(':').next().unwrap_or(label);
        CHANGE_LABELS.iter().any(|item| *item == name) || name == "constraint"
    }).collect();
    let mut line = format!("{prefix}{title} [{reference}]");
    if !marks.is_empty() {
        line.push_str(&format!(" {{{}}}", marks.join(", ")));
    }
    lines.push(line);
    if seen.contains(reference) {
        return;
    }
    let mut next_seen = seen.clone();
    next_seen.insert(reference.to_string());
    let mut kids = children.get(reference).cloned().unwrap_or_default();
    kids.sort();
    kids.dedup();
    for child in kids {
        walk_tree(vault, &child, &format!("{prefix}  └─ "), &next_seen, derived, stored, children, lines);
    }
}

fn lineage_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut reference = String::new();
    let mut topic = String::new();
    let mut decision = String::new();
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
            "--topic" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                topic = value.clone();
                index += 2;
            }
            "--decision" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                decision = value.clone();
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
    let mut seeds = HashSet::new();
    if !reference.is_empty() {
        let resolved = resolve_ref(&mut vault, &reference);
        if !resolved.is_empty() {
            seeds.insert(resolved);
        }
    }
    if !decision.is_empty() {
        for (item, labels) in &stored {
            for label in labels.keys() {
                if label == &format!("decision-point:{decision}") || label == &format!("branch:{decision}") || label == &format!("topic:{decision}") {
                    seeds.insert(item.clone());
                }
            }
        }
    }
    if !topic.is_empty() {
        let wanted = terms(&topic);
        for path in vault.semantic_files() {
            if !vault.resolver.visible(&path, true) {
                continue;
            }
            let fields = vault.meta(&path).to_vec();
            let hay = format!("{} {} {}", vault.title(&path), signals::clean(Vault::field(&fields, "brain_state_key")), signals::ref_list(Vault::field(&fields, "tags")).join(" ")).to_lowercase();
            if !wanted.is_empty() && wanted.iter().all(|term| hay.contains(term)) {
                seeds.insert(vault.rel(&path));
            }
        }
        for (item, labels) in &stored {
            if labels.keys().any(|label| label.split(':').next_back().unwrap_or(label).to_lowercase() == topic.to_lowercase()) {
                seeds.insert(item.clone());
            }
        }
    }
    let refs = if seeds.is_empty() { HashSet::new() } else { component(&mut vault, &seeds, &stored, &derived) };
    let events = lineage_events(&mut vault, &refs, &stored, &derived);
    let heads = current_heads(&refs, &derived, &stored);
    let tree = render_tree(&mut vault, &refs, &derived, &stored);
    let changes = events.iter().filter(|item| item.changed).count();
    if json {
        let mut records: Vec<String> = refs.iter().cloned().collect();
        records.sort();
        let mut out = String::from("{\"status\":");
        json_string(if refs.is_empty() { "empty" } else { "ok" }, &mut out);
        out.push_str(",\"derived\":true,\"records\":[");
        for (index, item) in records.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(item, &mut out);
        }
        out.push_str("],\"current\":[");
        for (index, item) in heads.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(item, &mut out);
        }
        out.push_str(&format!("],\"changes\":{changes},\"timeline\":["));
        for (index, item) in events.iter().enumerate() {
            if index > 0 { out.push(','); }
            out.push('{');
            json_string("at", &mut out); out.push(':'); json_string(&item.at, &mut out); out.push(',');
            json_string("ref", &mut out); out.push(':'); json_string(&item.reference, &mut out); out.push(',');
            json_string("title", &mut out); out.push(':'); json_string(&item.title, &mut out); out.push(',');
            json_string("event", &mut out); out.push(':'); json_string(&item.event, &mut out); out.push(',');
            json_string("detail", &mut out); out.push(':'); json_string(&item.detail, &mut out); out.push(',');
            json_string("changed", &mut out); out.push(':'); out.push_str(if item.changed { "true" } else { "false" }); out.push(',');
            json_string("source", &mut out); out.push(':'); json_string(&item.source, &mut out);
            if let Some(event_id) = &item.event_id {
                out.push(',');
                json_string("event_id", &mut out); out.push(':'); json_string(event_id, &mut out);
            }
            out.push('}');
        }
        out.push_str("],\"tree\":[");
        for (index, item) in tree.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(item, &mut out);
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    if refs.is_empty() {
        println!("lineage=empty (no visible records match; labels and supersession links seed the tree)");
        return 0;
    }
    println!("LINEAGE ({} records, {changes} change point(s); derived, read-only)", refs.len());
    println!("Tree:");
    for line in tree {
        println!("  {line}");
    }
    if heads.is_empty() {
        println!("Current: none (every branch is superseded, retracted, retired or stale)");
    } else {
        println!("Current: {}", heads.join(", "));
    }
    println!("Timeline (* = decision tree changed here):");
    for item in events {
        let mark = if item.changed { "*" } else { " " };
        let stamp = if item.at.is_empty() { "undated".to_string() } else { item.at.chars().take(19).collect() };
        let detail = if item.detail.is_empty() { String::new() } else { format!(" — {}", item.detail) };
        println!(" {mark} {stamp}  {}  {}{detail}", item.event, item.reference);
    }
    0
}

fn rank_outcome(outcome: &str) -> i32 {
    match outcome {
        "REPLACE" => 3,
        "STALE" => 2,
        "UNKNOWN" => 1,
        _ => 0,
    }
}

struct PlanRow {
    reference: String,
    outcome: String,
    reason: String,
    depth: String,
    trigger: String,
}

fn invalidation_plan(vault: &mut Vault, trigger_ref: &str, max_depth: i32) -> Vec<PlanRow> {
    let Some(trigger) = vault.resolver.canonical_ref(trigger_ref) else { return Vec::new(); };
    if !vault.resolver.visible(&trigger, true) {
        return Vec::new();
    }
    let fields = vault.meta(&trigger).to_vec();
    let trel = vault.rel(&trigger);
    let tkey = signals::clean(Vault::field(&fields, "brain_state_key"));
    let tdate = signals::record_created(&fields);
    let mut killed: HashMap<String, String> = HashMap::new();
    for raw in signals::ref_list(Vault::field(&fields, "brain_supersedes")) {
        if let Some(target) = vault.resolver.canonical_ref(&raw) {
            if target != trigger {
                killed.insert(vault.rel(&target), "explicit supersession".into());
            }
        }
    }
    if !vault.resolver.effective(&trigger) {
        killed.insert(trel.clone(), "trigger is retracted or not effective".into());
    }
    let mut plan: HashMap<String, PlanRow> = HashMap::new();
    let put = |plan: &mut HashMap<String, PlanRow>, reference: &str, outcome: &str, reason: &str, depth: i32, trigger: &str| {
        let replace = plan.get(reference).map(|old| rank_outcome(outcome) > rank_outcome(&old.outcome)).unwrap_or(true);
        if replace {
            plan.insert(reference.to_string(), PlanRow { reference: reference.to_string(), outcome: outcome.to_string(), reason: reason.to_string(), depth: depth.to_string(), trigger: trigger.to_string() });
        }
    };
    for (reference, why) in &killed {
        if reference != &trel {
            put(&mut plan, reference, "REPLACE", why, 0, &trel);
        }
    }
    for path in vault.semantic_files() {
        if path == trigger || !vault.resolver.visible(&path, true) {
            continue;
        }
        let meta = vault.meta(&path).to_vec();
        let rel = vault.rel(&path);
        if !tkey.is_empty() && signals::clean(Vault::field(&meta, "brain_state_key")) == tkey && vault.resolver.effective(&trigger) {
            let when = signals::record_created(&meta);
            if when.is_some() && tdate.is_some() && when < tdate {
                put(&mut plan, &rel, "REPLACE", &format!("older holder of state {tkey}"), 0, &trel);
                killed.entry(rel).or_insert_with(|| format!("implicit: state {tkey}"));
            } else if when.is_none() || tdate.is_none() {
                put(&mut plan, &rel, "UNKNOWN", &format!("shares state {tkey}; dates unknown"), 0, &trel);
            }
        }
    }
    let mut incoming: HashMap<String, HashSet<String>> = HashMap::new();
    let mut effective_rel: HashMap<String, bool> = HashMap::new();
    let mut deps: HashMap<String, HashSet<String>> = HashMap::new();
    for path in vault.semantic_files() {
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let rel = vault.rel(&path);
        effective_rel.insert(rel.clone(), vault.resolver.effective(&path));
        let meta = vault.meta(&path).to_vec();
        for raw in signals::ref_list(Vault::field(&meta, "brain_supports")) {
            if let Some(target) = vault.resolver.canonical_ref(&raw) {
                incoming.entry(vault.rel(&target)).or_default().insert(rel.clone());
            }
        }
        let mut needs = HashSet::new();
        for field in ["brain_depends_on", "brain_derived_from"] {
            for raw in signals::ref_list(Vault::field(&meta, field)) {
                if let Some(target) = vault.resolver.canonical_ref(&raw) {
                    needs.insert(vault.rel(&target));
                }
            }
        }
        deps.insert(rel, needs);
    }
    let mut tainted: HashSet<String> = killed.keys().cloned().collect();
    let mut grew = true;
    while grew {
        grew = false;
        for (rel, needs) in &deps {
            if !tainted.contains(rel) && needs.iter().any(|item| tainted.contains(item)) {
                tainted.insert(rel.clone());
                grew = true;
            }
        }
    }
    let mut frontier: HashSet<String> = killed.keys().cloned().collect();
    for depth in 1..=max_depth {
        let mut next = HashSet::new();
        for path in vault.semantic_files() {
            if path == trigger || !vault.resolver.visible(&path, true) {
                continue;
            }
            let meta = vault.meta(&path).to_vec();
            let rel = vault.rel(&path);
            let mut by_field: HashMap<&str, HashSet<String>> = HashMap::new();
            for field in ["brain_depends_on", "brain_derived_from", "brain_supports", "brain_conflicts"] {
                let mut set = HashSet::new();
                for raw in signals::ref_list(Vault::field(&meta, field)) {
                    if let Some(target) = vault.resolver.canonical_ref(&raw) {
                        set.insert(vault.rel(&target));
                    }
                }
                by_field.insert(field, set);
            }
            let hit: HashSet<String> = by_field["brain_depends_on"].union(&by_field["brain_derived_from"]).filter(|item| frontier.contains(*item)).cloned().collect();
            if !hit.is_empty() {
                let mut premises: Vec<String> = hit.into_iter().collect();
                premises.sort();
                let premise = premises[0].clone();
                let mut also = HashSet::new();
                for raw in signals::ref_list(Vault::field(&meta, "brain_also_supported_by")) {
                    if let Some(target) = vault.resolver.canonical_ref(&raw) {
                        also.insert(vault.rel(&target));
                    }
                }
                let mut candidates: Vec<String> = incoming.get(&rel).cloned().unwrap_or_default().union(&also).cloned().collect();
                candidates.sort();
                let mut alive = Vec::new();
                let gone: HashSet<String> = killed.keys().cloned().chain(frontier.iter().cloned()).collect();
                for candidate in candidates {
                    if gone.contains(&candidate) || tainted.contains(&candidate) || candidate == trel || !effective_rel.get(&candidate).copied().unwrap_or(false) {
                        continue;
                    }
                    if let Some(row) = plan.get(&candidate) {
                        if row.outcome == "STALE" || row.outcome == "REPLACE" {
                            continue;
                        }
                    }
                    alive.push(candidate);
                }
                if let Some(via) = alive.first() {
                    put(&mut plan, &rel, "KEEP", &format!("counterfactual: still holds without {premise} via {via}"), depth, &trel);
                    continue;
                }
                if signals::clean(Vault::field(&meta, "brain_dependence")).to_lowercase() == "weak" {
                    put(&mut plan, &rel, "UNKNOWN", &format!("weak dependence on invalidated {premise}; uncertain, not stale"), depth, &trel);
                    continue;
                }
                put(&mut plan, &rel, "STALE", &format!("depends on invalidated {premise}"), depth, &trel);
                next.insert(rel);
                continue;
            }
            if by_field["brain_supports"].iter().any(|item| frontier.contains(item)) {
                let sources = match Vault::field(&meta, "sources") {
                    Some(FieldValue::List(items)) => items.len(),
                    _ => 0,
                };
                let independent = sources + by_field["brain_supports"].iter().filter(|item| !frontier.contains(*item)).count();
                let reason = if independent >= 1 { "supports an invalidated record; has its own sources" } else { "supports an invalidated record; no independent support" };
                put(&mut plan, &rel, if independent >= 1 { "KEEP" } else { "UNKNOWN" }, reason, depth, &trel);
            } else if by_field["brain_conflicts"].iter().any(|item| frontier.contains(item)) {
                put(&mut plan, &rel, "UNKNOWN", "conflicted with an invalidated record", depth, &trel);
            }
        }
        frontier = next.clone();
        if next.is_empty() {
            break;
        }
    }
    let mut rows: Vec<PlanRow> = plan.into_values().collect();
    rows.sort_by(|left, right| left.depth.parse::<i32>().unwrap_or(0).cmp(&right.depth.parse::<i32>().unwrap_or(0)).then(left.outcome.cmp(&right.outcome)).then(left.reference.cmp(&right.reference)));
    rows
}

fn invalidate_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut trigger = None;
    let mut max_depth = 3;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--trigger" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                trigger = Some(value.clone());
                index += 2;
            }
            "--max-depth" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i32>() else { return 2; };
                max_depth = parsed;
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    let (false, Some(trigger)) = (base.project.is_empty(), trigger) else { return 2; };
    let mut vault = Vault::new(&base.project, &base.principal);
    let rows = invalidation_plan(&mut vault, &trigger, max_depth);
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"trigger\":");
        json_ascii(&trigger, &mut out);
        out.push_str(",\"plan\":[");
        for (index, row) in rows.iter().enumerate() {
            if index > 0 { out.push(','); }
            out.push('{');
            json_ascii("ref", &mut out); out.push(':'); json_ascii(&row.reference, &mut out); out.push(',');
            json_ascii("outcome", &mut out); out.push(':'); json_ascii(&row.outcome, &mut out); out.push(',');
            json_ascii("reason", &mut out); out.push(':'); json_ascii(&row.reason, &mut out); out.push(',');
            json_ascii("depth", &mut out); out.push(':'); json_ascii(&row.depth, &mut out); out.push(',');
            json_ascii("trigger", &mut out); out.push(':'); json_ascii(&row.trigger, &mut out);
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("ref\toutcome\tdepth\treason\ttrigger");
    for row in rows {
        println!("{}\t{}\t{}\t{}\t{}", row.reference, row.outcome, row.depth, row.reason, row.trigger);
    }
    0
}

fn recency_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut ranked = None;
    let mut half_life = 7.0;
    let mut peak = 1.5;
    let mut floor = 0.7;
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
            "--half-life-days" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<f64>() else { return 2; };
                half_life = parsed;
                index += 2;
            }
            "--peak" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<f64>() else { return 2; };
                peak = parsed;
                index += 2;
            }
            "--floor" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<f64>() else { return 2; };
                floor = parsed;
                index += 2;
            }
            _ => return 2,
        }
    }
    let (false, Some(ranked)) = (base.project.is_empty(), ranked) else { return 2; };
    let now = match signals::now_from(&base.now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let vault = Vault::new(&base.project, &base.principal);
    let (table, _) = signals::usage_table(&vault);
    let half = half_life.max(0.1);
    let Ok(text) = fs::read_to_string(&ranked) else { return 1; };
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<String> = line.split('\t').map(str::to_string).collect();
        let score = fields.get(1).and_then(|value| value.parse::<f64>().ok()).unwrap_or(0.0);
        let last = table.get(fields.first().map(String::as_str).unwrap_or("")).and_then(|usage| usage.last_used);
        let mult = if let Some(last) = last {
            let age = ((now - last) as f64 / 1_000_000.0 / 86400.0).max(0.0);
            floor + (peak - floor) * 0.5f64.powf(age / half)
        } else {
            floor
        };
        rows.push((score * mult, fields, mult));
    }
    rows.sort_by(|left, right| right.0.partial_cmp(&left.0).unwrap_or(std::cmp::Ordering::Equal).then(left.1.first().cmp(&right.1.first())));
    for (score, fields, mult) in rows {
        let mut out = fields;
        if out.len() > 1 {
            out[1] = format!("{score:.6}");
        }
        out.push(format!("{mult:.3}"));
        println!("{}", out.join("\t"));
    }
    0
}

fn gates_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut query = None;
    let mut json = false;
    let mut metadata = false;
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--query" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                query = Some(value.clone());
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--metadata" => {
                metadata = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    let (false, Some(query)) = (base.project.is_empty(), query) else { return 2; };
    let now = match signals::now_from(&base.now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(&base.project, &base.principal);
    let wanted = terms(&query);
    let order = ["relevance", "validity", "applicability", "risk"];
    let mut counts = [0i64; 4];
    let mut examples: [Vec<String>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut matched = 0i64;
    let mut eligible = 0i64;
    let superseded = vault.superseded();
    for path in vault.semantic_files() {
        let fields = vault.meta(&path).to_vec();
        let sensitivity = {
            let value = signals::clean(Vault::field(&fields, "brain_sensitivity"));
            if value.is_empty() { "internal".to_string() } else { value }
        };
        if sensitivity == "internal" && !vault.resolver.visible(&path, true) {
            continue;
        }
        let hay = format!("{} {} {}", vault.title(&path), vault.body(&path), signals::clean(Vault::field(&fields, "brain_state_key"))).to_lowercase();
        if wanted.is_empty() || !wanted.iter().any(|term| hay.contains(term)) {
            continue;
        }
        matched += 1;
        let rel = vault.rel(&path);
        let (gate, reason) = if sensitivity != "internal" || signals::clean(Vault::field(&fields, "brain_commitment")) == "quarantine" || signals::clean(Vault::field(&fields, "brain_review_state")).contains("quarantine") {
            ("risk", if sensitivity != "internal" { format!("sensitivity {sensitivity}") } else { "quarantined".to_string() })
        } else if !vault.resolver.visible(&path, true) {
            ("applicability", "not visible to this principal".to_string())
        } else if vault.resolver.root.join("okf").join("retractions").join(format!("{}.md", path.file_stem().and_then(|name| name.to_str()).unwrap_or(""))).is_file() {
            ("validity", "retracted".to_string())
        } else if !vault.resolver.effective(&path) {
            let state = {
                let review = signals::clean(Vault::field(&fields, "brain_review_state"));
                if review.is_empty() { signals::clean(Vault::field(&fields, "status")) } else { review }
            };
            ("validity", format!("not approved ({state})"))
        } else if superseded.iter().any(|item| item == &path) {
            ("validity", "superseded".to_string())
        } else if signals::parse_time(Vault::field(&fields, "brain_valid_to")).unwrap_or(now + 86_400_000_000) <= now {
            ("validity", "validity window ended".to_string())
        } else if signals::clean(Vault::field(&fields, "brain_loading_temperature")) == "cold" {
            ("applicability", "cold tier (use --include-cold)".to_string())
        } else if signals::parse_time(Vault::field(&fields, "brain_valid_from")).unwrap_or(now) > now {
            ("applicability", "not yet valid".to_string())
        } else {
            eligible += 1;
            continue;
        };
        let slot = order.iter().position(|item| *item == gate).unwrap_or(0);
        counts[slot] += 1;
        if examples[slot].len() < 3 {
            examples[slot].push(if gate == "validity" { format!("{rel} ({reason})") } else { reason });
        }
    }
    if matched == 0 {
        counts[0] = 1;
        examples[0].push("no record shares a content word with the query".into());
    }
    let refused: Vec<usize> = (0..4).filter(|index| counts[*index] > 0).collect();
    let primary = if eligible > 0 {
        "none"
    } else if refused.is_empty() {
        "relevance"
    } else {
        let mut best = refused[0];
        for index in refused {
            if counts[index] > counts[best] {
                best = index;
            }
        }
        order[best]
    };
    let advice = match primary {
        "relevance" => "rephrase the query or capture the missing knowledge",
        "validity" => "the matching memory is outdated or unapproved; check corrections, lineage or review",
        "applicability" => "memory exists but is out of scope (principal, cold tier or validity start)",
        "risk" => "matching memory is withheld by sensitivity or quarantine policy",
        _ => "eligible memory exists; widen the limit or check the intent",
    };
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"query_terms\":[");
        for (index, term) in wanted.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(term, &mut out);
        }
        out.push_str(&format!("],\"matched\":{matched},\"eligible\":{eligible},\"gates\":{{"));
        for (index, gate) in order.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(gate, &mut out);
            out.push(':');
            out.push_str(&counts[index].to_string());
        }
        out.push_str("},\"examples\":{");
        for (index, gate) in order.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(gate, &mut out);
            out.push_str(":[");
            for (item_index, item) in examples[index].iter().enumerate() {
                if item_index > 0 { out.push(','); }
                json_string(item, &mut out);
            }
            out.push(']');
        }
        out.push_str("},\"primary_gate\":");
        json_string(primary, &mut out);
        out.push_str(",\"advice\":");
        json_string(advice, &mut out);
        out.push('}');
        println!("{out}");
        return 0;
    }
    if metadata {
        println!("abstain_gate={primary}");
        for (index, gate) in order.iter().enumerate() {
            println!("abstain_{gate}_count={}", counts[index]);
        }
        return 0;
    }
    println!("gate\trefused\texamples");
    for (index, gate) in order.iter().enumerate() {
        let shown = if examples[index].is_empty() { "-".to_string() } else { examples[index].join("; ") };
        println!("{gate}\t{}\t{shown}", counts[index]);
    }
    println!("primary_gate={primary} eligible={eligible} advice={advice}");
    0
}

fn sufficiency_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut query = None;
    let mut batch = 3i32;
    let mut maximum = 15i32;
    let mut target = 0.8f64;
    let mut json = false;
    let mut count_only = false;
    let mut index = 0;
    while index < args.len() {
        match take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--query" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                query = Some(value.clone());
                index += 2;
            }
            "--batch" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i32>() else { return 2; };
                batch = parsed;
                index += 2;
            }
            "--max" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i32>() else { return 2; };
                maximum = parsed;
                index += 2;
            }
            "--target" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<f64>() else { return 2; };
                target = parsed;
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--count-only" => {
                count_only = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    let (false, Some(query)) = (base.project.is_empty(), query) else { return 2; };
    let now = match signals::now_from(&base.now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(&base.project, &base.principal);
    let wanted = terms(&query);
    let mut files = Vec::new();
    for path in vault.semantic_files() {
        if vault.eligible(&path, now, false) {
            files.push(path);
        }
    }
    let profile = std::env::var("MEMTHENA_LEXICAL_PROFILE").unwrap_or_else(|_| "v2".to_string());
    let ranked = crate::vault::score_paths(&vault.resolver.root, &files, &query, &[], &profile);
    let stored = active_labels(&vault);
    let mut taken: Vec<String> = Vec::new();
    let mut covered = std::collections::HashSet::new();
    let mut steps = Vec::new();
    let mut stop = "exhausted";
    let step_size = batch.max(1) as usize;
    let limit = ranked.len().min(maximum.max(0) as usize);
    let mut start = 0usize;
    while start < limit {
        let end = (start + step_size).min(limit);
        let chunk: Vec<String> = ranked[start..end].iter().map(|row| row.0.clone()).take((maximum.max(0) as usize).saturating_sub(taken.len())).collect();
        let before = covered.len();
        for reference in &chunk {
            let path = vault.resolver.canonical_ref(reference);
            let text = if let Some(path) = path.as_ref() {
                format!("{} {}", vault.title(path), vault.body(path)).to_lowercase()
            } else {
                String::new()
            };
            for term in &wanted {
                if text.contains(term) {
                    covered.insert(term.clone());
                }
            }
            taken.push(reference.clone());
        }
        let coverage = if wanted.is_empty() { 1.0 } else { covered.len() as f64 / wanted.len() as f64 };
        let gain = if wanted.is_empty() { 0.0 } else { (covered.len() - before) as f64 / wanted.len() as f64 };
        let mut contradictions = Vec::new();
        let refs: std::collections::HashSet<String> = taken.iter().cloned().collect();
        for reference in &taken {
            let path = vault.resolver.canonical_ref(reference);
            if let Some(path) = path.as_ref() {
                let fields = vault.meta(path).to_vec();
                for raw in signals::ref_list(Vault::field(&fields, "brain_conflicts")) {
                    if let Some(other) = vault.resolver.canonical_ref(&raw) {
                        let other_rel = vault.rel(&other);
                        if refs.contains(&other_rel) {
                            contradictions.push(format!("{reference}<>{other_rel}"));
                        }
                    }
                }
            }
            if stored.get(reference).map(|labels| labels.contains_key("outcome:UNKNOWN")).unwrap_or(false) {
                contradictions.push(format!("{reference}:outcome-unknown"));
            }
        }
        let mut missing: Vec<String> = wanted.iter().filter(|term| !covered.contains(*term)).cloned().collect();
        missing.sort();
        steps.push((taken.len(), signals::py_round(coverage, 3), missing, contradictions.len(), signals::py_round(gain, 3)));
        if coverage >= target && contradictions.is_empty() {
            stop = "sufficient";
            break;
        }
        if start > 0 && gain == 0.0 {
            stop = "no-gain";
            break;
        }
        if taken.len() >= maximum.max(0) as usize {
            stop = "budget";
            break;
        }
        start += step_size;
    }
    if ranked.is_empty() {
        stop = "empty";
    }
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"query_terms\":[");
        for (index, term) in wanted.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(term, &mut out);
        }
        out.push_str("],\"selected\":[");
        for (index, item) in taken.iter().enumerate() {
            if index > 0 { out.push(','); }
            json_string(item, &mut out);
        }
        out.push_str("],\"stop\":");
        json_string(stop, &mut out);
        out.push_str(",\"steps\":[");
        for (index, step) in steps.iter().enumerate() {
            if index > 0 { out.push(','); }
            out.push_str("{\"fetched\":");
            out.push_str(&step.0.to_string());
            out.push_str(",\"sufficiency\":");
            out.push_str(&signals::py_float(step.1));
            out.push_str(",\"missing\":[");
            for (item_index, item) in step.2.iter().enumerate() {
                if item_index > 0 { out.push(','); }
                json_string(item, &mut out);
            }
            out.push_str("],\"contradiction\":");
            out.push_str(&step.3.to_string());
            out.push_str(",\"continue_utility\":");
            out.push_str(&signals::py_float(step.4));
            out.push('}');
        }
        out.push_str("],\"candidates\":");
        out.push_str(&ranked.len().to_string());
        out.push('}');
        println!("{out}");
        return 0;
    }
    if count_only {
        println!("{}", taken.len());
        return 0;
    }
    println!("step\tfetched\tsufficiency\tmissing\tcontradiction\tcontinue_utility");
    for (index, step) in steps.iter().enumerate() {
        let missing = if step.2.is_empty() { "-".to_string() } else { step.2.join(",") };
        println!("{}\t{}\t{}\t{}\t{}\t{}", index + 1, step.0, signals::py_float(step.1), missing, step.3, signals::py_float(step.4));
    }
    println!("stop={stop} selected={}", if taken.is_empty() { "none".to_string() } else { taken.join(",") });
    0
}

fn record_lists_source(root: &Path, rel: &str, source: &str) -> bool {
    let target = root.join(rel);
    if !target.is_file() {
        return false;
    }
    let Ok(raw) = fs::read(&target) else { return false; };
    let Ok(doc) = frontmatter::parse_bytes(&raw) else { return false; };
    let mut fields = doc.fields;
    signals::normalize_yaml_timestamps(&raw, &mut fields);
    if signals::clean(Vault::field(&fields, "brain_source_ref")) == source {
        return true;
    }
    if signals::ref_list(Vault::field(&fields, "brain_corroborating_sources")).iter().any(|item| signals::clean(Some(&FieldValue::Text(item.clone()))) == source) {
        return true;
    }
    match Vault::field(&fields, "sources") {
        Some(FieldValue::List(items)) => items.iter().any(|entry| match entry {
            FieldValue::Map(map) => signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value)) == source,
            FieldValue::Text(text) => signals::clean(Some(&FieldValue::Text(text.clone()))) == source,
            _ => false,
        }),
        Some(FieldValue::Map(map)) => signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value)) == source,
        Some(FieldValue::Text(text)) => signals::clean(Some(&FieldValue::Text(text.clone()))) == source,
        _ => false,
    }
}

fn same_record_rel(root: &Path, left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    if left.is_empty() || right.is_empty() {
        return false;
    }
    vault::vault_same(&root.join(left), &root.join(right))
}

pub(crate) fn retracted_sources(root: &Path, rel: &str) -> HashSet<String> {
    let folder = root.join("okf").join("retractions").join("receipts");
    let mut out = HashSet::new();
    if !folder.is_dir() {
        return out;
    }
    let mut paths = Vec::new();
    if let Ok(entries) = fs::read_dir(&folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
            if !name.starts_with('.') && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    for path in paths {
        let Ok(raw) = fs::read(&path) else { continue; };
        let Ok(doc) = frontmatter::parse_bytes(&raw) else { continue; };
        let mut fields = doc.fields;
        signals::normalize_yaml_timestamps(&raw, &mut fields);
        let source = signals::clean(Vault::field(&fields, "brain_retracts_source"));
        if same_record_rel(root, &signals::clean(Vault::field(&fields, "brain_source_of")), rel) && !source.is_empty() {
            let done = path.with_file_name(format!("{}.done", path.file_name().and_then(|name| name.to_str()).unwrap_or("")));
            if !done.is_file() && record_lists_source(root, rel, &source) {
                continue;
            }
            out.insert(source);
        }
    }
    out
}

pub(crate) fn summary_text(vault: &mut Vault, folder: &Path) -> String {
    let rel_folder = folder.strip_prefix(&vault.resolver.root).map(|rel| rel.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let mut lines = vec![
        format!("# {rel_folder} — derived summary index"),
        String::new(),
        "Derived and rebuildable (`memthena browse build`). Raw files stay authoritative; open them before relying on details.".into(),
        String::new(),
    ];
    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                subdirs.push(path);
            } else if meta.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
                if !name.starts_with('.') && name != "README.md" {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    subdirs.sort();
    if !subdirs.is_empty() {
        lines.push("## Folders".into());
        for sub in &subdirs {
            let count = count_md(sub);
            let name = sub.file_name().and_then(|item| item.to_str()).unwrap_or("");
            lines.push(format!("- `{name}/` — {count} file(s)"));
        }
        lines.push(String::new());
    }
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for path in &files {
        let Ok(raw) = fs::read(path) else { continue; };
        let Ok(doc) = frontmatter::parse_bytes(&raw) else { continue; };
        let mut fields = doc.fields;
        signals::normalize_yaml_timestamps(&raw, &mut fields);
        let resolved = PathBuf::from(vault::vault_real_python(path));
        let in_files = vault.resolver.files.iter().any(|item| item == &resolved);
        if in_files && !vault.resolver.visible(&resolved, true) {
            continue;
        }
        let sensitivity = {
            let value = signals::clean(Vault::field(&fields, "brain_sensitivity"));
            if value.is_empty() { "internal".to_string() } else { value }
        };
        if sensitivity != "internal" || !signals::ref_list(Vault::field(&fields, "brain_principal")).is_empty() {
            continue;
        }
        let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
        if vault.resolver.root.join("okf").join("retractions").join(name).is_file() {
            continue;
        }
        let when = signals::record_created(&fields);
        let key = if let Some(when) = when {
            let stamp = signals::iso(Some(when));
            stamp.chars().take(7).collect::<String>()
        } else {
            "undated".into()
        };
        let title = {
            let value = signals::clean(Vault::field(&fields, "title"));
            if value.is_empty() { path.file_stem().and_then(|item| item.to_str()).unwrap_or("").to_string() } else { value }
        };
        let summary = one(&signals::clean(Some(&FieldValue::Text(signals::first_sentence(&doc.body, 140)))), 140);
        let mut state = String::new();
        if in_files {
            if vault.superseded().iter().any(|item| item == &resolved) {
                state = " (superseded)".into();
            } else if !vault.resolver.effective(&resolved) {
                state = " (not effective)".into();
            }
        }
        let dropped = retracted_sources(&vault.resolver.root, &vault.rel(path)).len();
        if dropped > 0 {
            state.push_str(&format!(" ({dropped} source{} retracted)", if dropped != 1 { "s" } else { "" }));
        }
        let line = if summary.is_empty() {
            format!("- [{title}]({name}){state}")
        } else {
            format!("- [{title}]({name}){state}: {summary}")
        };
        groups.entry(key).or_default().push(line);
    }
    let mut keys: Vec<String> = groups.keys().cloned().collect();
    keys.sort();
    keys.reverse();
    for key in keys {
        lines.push(format!("## {key}"));
        let mut items = groups.remove(&key).unwrap_or_default();
        items.sort();
        lines.extend(items);
        lines.push(String::new());
    }
    let shown = lines.iter().filter(|line| line.starts_with("- [")).count();
    if files.len() > shown {
        lines.push(format!("({} restricted, scoped, retracted or unreadable file(s) not summarised.)", files.len() - shown));
    }
    let mut text = lines.join("\n");
    text = text.trim_end().to_string();
    text.push('\n');
    text
}

fn count_md(folder: &Path) -> usize {
    let mut count = 0;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue; };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
            if meta.is_dir() && !meta.file_type().is_symlink() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") && !path.file_name().and_then(|name| name.to_str()).unwrap_or("").starts_with('.') {
                count += 1;
            }
        }
    }
    count
}

pub(crate) fn summary_folders(vault: &Vault) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for top in ["okf", "episodes"] {
        let base = vault.resolver.root.join(top);
        if !base.is_dir() || base.is_symlink() {
            continue;
        }
        out.push(base.clone());
        let mut found = Vec::new();
        collect_summary_dirs(&base, &mut found);
        found.sort();
        out.extend(found);
    }
    out
}

fn collect_summary_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return; };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
        if meta.is_dir() && !meta.file_type().is_symlink() && path.file_name().and_then(|name| name.to_str()) != Some("retractions") && !path.components().any(|part| part.as_os_str() == "retractions") {
            out.push(path.clone());
            collect_summary_dirs(&path, out);
        }
    }
}

fn summaries_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut action = None;
    let mut folder = String::new();
    let mut index_dir = String::new();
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
            "--folder" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                folder = value.clone();
                index += 2;
            }
            "--index-dir" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                index_dir = value.clone();
                index += 2;
            }
            _ => return 2,
        }
    }
    let (false, Some(action)) = (base.project.is_empty(), action) else { return 2; };
    if action != "build" && action != "show" {
        return 2;
    }
    let mut vault = Vault::new(&base.project, &base.principal);
    let target_root = if index_dir.is_empty() { vault.resolver.root.clone() } else { PathBuf::from(&index_dir) };
    let target = target_root.join("indexes").join("summaries");
    if action == "build" {
        if fs::create_dir_all(&target).is_err() {
            return 1;
        }
        let mut written = 0;
        let mut names = HashSet::new();
        for folder in summary_folders(&vault) {
            let rel = folder.strip_prefix(&vault.resolver.root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            let name = format!("{}.md", rel.replace('/', "__"));
            names.insert(name.clone());
            let path = target.join(&name);
            let text = summary_text(&mut vault, &folder);
            let same = fs::read_to_string(&path).ok().as_deref() == Some(text.as_str());
            if !same {
                let tmp = path.with_extension("tmp");
                if fs::write(&tmp, text.as_bytes()).is_err() || fs::rename(&tmp, &path).is_err() {
                    return 1;
                }
                written += 1;
            }
        }
        if let Ok(entries) = fs::read_dir(&target) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
                if !name.starts_with('.') && path.extension().and_then(|ext| ext.to_str()) == Some("md") && !names.contains(name) && fs::remove_file(&path).is_err() {
                    return 1;
                }
            }
        }
        println!("summaries=built folders={} written={written} dir={}", names.len(), target.display());
        return 0;
    }
    let wanted = if folder.is_empty() { "okf".to_string() } else { folder.clone() };
    let Some(safe) = safe_lineage_ref(&wanted) else {
        eprintln!("unknown folder: {folder}");
        return 66;
    };
    let directory = vault.resolver.root.join(&safe);
    if !directory.is_dir() {
        eprintln!("unknown folder: {folder}");
        return 66;
    }
    print!("{}", summary_text(&mut vault, &directory));
    0
}

pub(crate) struct StateRow {
    pub(crate) key: String,
    pub(crate) reference: String,
    pub(crate) summary: String,
    pub(crate) hash: String,
}

pub(crate) fn state_rows(vault: &mut Vault, now: i64) -> Vec<StateRow> {
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        let fields = vault.meta(&path).to_vec();
        let key = signals::clean(Vault::field(&fields, "brain_state_key"));
        if key.is_empty() || !vault.eligible(&path, now, false) {
            continue;
        }
        let body = vault.body(&path);
        let summary = one(&signals::clean(Some(&FieldValue::Text(signals::lead_sentences(&body, 120)))), 120);
        let hash = match fs::read(&path) {
            Ok(raw) => {
                let digest = Sha256::digest(&raw);
                digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>().chars().take(12).collect()
            }
            Err(_) => String::new(),
        };
        rows.push(StateRow { key, reference: vault.rel(&path), summary, hash });
    }
    rows.sort_by(|left, right| left.key.cmp(&right.key).then(left.reference.cmp(&right.reference)));
    rows
}

fn state_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut action = None;
    let mut key = String::new();
    let mut since = String::new();
    let mut changes_only = false;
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
            "--key" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                key = value.clone();
                index += 2;
            }
            "--since" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                since = value.clone();
                index += 2;
            }
            "--changes-only" => {
                changes_only = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    let (false, Some(action)) = (base.project.is_empty(), action) else { return 2; };
    if action != "index" && action != "open" {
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
    let rows = state_rows(&mut vault, now);
    if action == "index" {
        let mut previous: HashMap<String, (String, String)> = HashMap::new();
        if !since.is_empty() {
            let Ok(text) = fs::read_to_string(&since) else { return 1; };
            for line in text.split('\n').skip(1) {
                let line = line.strip_suffix('\r').unwrap_or(line);
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() >= 4 {
                    previous.insert(parts[1].to_string(), (parts[0].to_string(), parts[3].to_string()));
                }
            }
        }
        if since.is_empty() {
            println!("key\tref\tsummary\thash");
        } else {
            println!("key\tref\tsummary\thash\tchange");
        }
        let mut seen = HashSet::new();
        for row in &rows {
            seen.insert(row.reference.clone());
            let mut change = String::new();
            if !since.is_empty() {
                change = match previous.get(&row.reference) {
                    None => "\tadded".into(),
                    Some((_, hash)) if hash != &row.hash => "\tupdated".into(),
                    Some(_) => "\tunchanged".into(),
                };
                if change == "\tunchanged" && changes_only {
                    continue;
                }
            }
            println!("{}\t{}\t{}\t{}{change}", row.key, row.reference, row.summary, row.hash);
        }
        if !since.is_empty() {
            let mut removed: Vec<_> = previous.iter().filter(|(reference, _)| !seen.contains(*reference)).collect();
            removed.sort_by(|left, right| left.0.cmp(right.0));
            for (reference, (old_key, old_hash)) in removed {
                println!("{old_key}\t{reference}\t-\t{old_hash}\tremoved");
            }
        }
        return 0;
    }
    let matches: Vec<&StateRow> = rows.iter().filter(|row| row.key == key || row.reference == key).collect();
    if matches.is_empty() {
        eprintln!("no current state for {key}");
        return 66;
    }
    for row in matches {
        let Some(path) = vault.resolver.canonical_ref(&row.reference) else { return 1; };
        let title = vault.title(&path);
        println!("## {} — {title} [{}]\n", row.key, row.reference);
        println!("{}\n", vault.body(&path).trim());
    }
    0
}
