//! Read-only memory signal commands that no longer need the Python helper.

use crate::facts;
use crate::frontmatter::{self, FieldValue};
use crate::lifecycle::Resolver;
use crate::vault;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "independent-sources" => independent_sources_cmd(args),
        "validate-anchor" => validate_anchor_cmd(args),
        "state-fingerprint" => state_fingerprint_cmd(args),
        "usage" => usage_cmd(args),
        "coaccess" => coaccess_cmd(args),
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

struct Vault {
    resolver: Resolver,
    fields: HashMap<PathBuf, Vec<(String, FieldValue)>>,
    superseded: Option<Vec<PathBuf>>,
}

impl Vault {
    fn new(project_dir: &str, principal: &str) -> Self {
        let resolver = Resolver::new(Path::new(project_dir), principal, "");
        Self { resolver, fields: HashMap::new(), superseded: None }
    }

    fn meta(&mut self, path: &Path) -> &[(String, FieldValue)] {
        let path = PathBuf::from(vault::vault_real_python(path));
        if !self.fields.contains_key(&path) {
            self.resolver.load(&path);
            let parsed = fs::read(&path).ok().and_then(|raw| frontmatter::parse_bytes(&raw).ok());
            self.fields.insert(path.clone(), parsed.map(|doc| doc.fields).unwrap_or_default());
        }
        self.fields.get(&path).map(Vec::as_slice).unwrap_or(&[])
    }

    fn field<'a>(fields: &'a [(String, FieldValue)], name: &str) -> Option<&'a FieldValue> {
        fields.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    fn rel(&self, path: &Path) -> String {
        self.resolver.relative(path)
    }

    fn title(&mut self, path: &Path) -> String {
        let fields = self.meta(path).to_vec();
        let value = clean(Vault::field(&fields, "title"));
        if value.is_empty() {
            path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string()
        } else {
            value
        }
    }

    fn frontmatter_dir(&self, folder: &str) -> Vec<(PathBuf, Vec<(String, FieldValue)>)> {
        let directory = self.resolver.root.join(folder);
        let Ok(entries) = fs::read_dir(&directory) else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            paths.push(path);
        }
        paths.sort_by(|a, b| path_parts(a).cmp(&path_parts(b)));
        let mut records = Vec::new();
        for path in paths {
            let Ok(raw) = fs::read(&path) else {
                continue;
            };
            let Ok(doc) = frontmatter::parse_bytes(&raw) else {
                continue;
            };
            records.push((path, doc.fields));
        }
        records
    }

    fn semantic_files(&self) -> Vec<PathBuf> {
        self.resolver.files.iter().filter(|path| path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()) != Some("retractions")).cloned().collect()
    }

    fn superseded(&mut self) -> Vec<PathBuf> {
        if let Some(found) = &self.superseded {
            return found.clone();
        }
        let mut result = Vec::new();
        let files = self.resolver.files.clone();
        for path in files {
            if !self.resolver.effective(&path) {
                continue;
            }
            let refs = ref_list(Self::field(self.meta(&path), "brain_supersedes"));
            for reference in refs {
                if let Some(target) = self.resolver.canonical_ref(&reference) {
                    if target != path && !result.iter().any(|item| item == &target) {
                        result.push(target);
                    }
                }
            }
        }
        self.superseded = Some(result.clone());
        result
    }

    fn eligible(&mut self, path: &Path, now: i64, include_cold: bool) -> bool {
        if !self.resolver.effective(path) || !self.resolver.visible(path, true) {
            return false;
        }
        let fields = self.meta(path).to_vec();
        let kind = clean(Self::field(&fields, "type"));
        if kind == "Project" || kind == "Directory" {
            return false;
        }
        if !include_cold && clean(Self::field(&fields, "brain_loading_temperature")) == "cold" {
            return false;
        }
        if self.superseded().iter().any(|item| item == path) {
            return false;
        }
        if let Some(valid_to) = parse_time(Self::field(&fields, "brain_valid_to")) {
            if valid_to <= now {
                return false;
            }
        }
        if let Some(valid_from) = parse_time(Self::field(&fields, "brain_valid_from")) {
            if valid_from > now {
                return false;
            }
        }
        true
    }
}

fn state_fingerprint_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut key = None;
    let mut now = String::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--project-dir" => {
                project = args.get(index + 1).cloned();
                index += 2;
            }
            "--key" => {
                key = args.get(index + 1).cloned();
                index += 2;
            }
            "--now" => {
                now = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--principal" => {
                index += 2;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(key)) = (project, key) else {
        return 2;
    };
    let now = match now_from(&now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(&project, "");
    println!("{}", state_fingerprint(&mut vault, &key, now));
    0
}

fn state_fingerprint(vault: &mut Vault, key: &str, now: i64) -> String {
    let mut holders = Vec::new();
    for path in vault.semantic_files() {
        let fields = vault.meta(&path).to_vec();
        if clean(Vault::field(&fields, "brain_state_key")) != key {
            continue;
        }
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        holders.push(format!("{}:{}", vault.rel(&path), hex_sha(&raw)));
    }
    if holders.is_empty() {
        return "none".into();
    }
    holders.sort();
    hex_sha(holders.join("\n").as_bytes())[..24].to_string()
}

fn hex_sha(raw: &[u8]) -> String {
    let digest = Sha256::digest(raw);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn ref_list(value: Option<&FieldValue>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    if matches!(value, FieldValue::Null) {
        return Vec::new();
    }
    let items = match value {
        FieldValue::List(items) => items.clone(),
        other => vec![other.clone()],
    };
    let mut result = Vec::new();
    for item in items {
        let FieldValue::Text(text) = item else {
            return Vec::new();
        };
        let comma_parts: Vec<&str> = text.split(',').collect();
        for comma_part in &comma_parts {
            let lines: Vec<&str> = python_splitlines(comma_part);
            let mut found = false;
            for line in lines {
                let line = line.trim();
                if !line.is_empty() {
                    if !result.iter().any(|item| item == line) {
                        result.push(line.to_string());
                    }
                    found = true;
                }
            }
            if !found && comma_parts.len() > 1 {
                return Vec::new();
            }
        }
    }
    result
}

fn python_splitlines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return vec![text];
    }
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect()
}

fn now_from(value: &str) -> Result<i64, String> {
    if !value.is_empty() {
        return parse_time_text(value).ok_or_else(|| "memory-signals: --now must be an ISO-8601 datetime with timezone".into());
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs() as i64).unwrap_or(0);
    Ok(secs * 1_000_000)
}

fn parse_time(value: Option<&FieldValue>) -> Option<i64> {
    match value {
        None | Some(FieldValue::Null) => None,
        Some(FieldValue::Text(text)) | Some(FieldValue::Real(text)) => parse_time_text(text),
        Some(FieldValue::Int(n)) => parse_time_text(&n.to_string()),
        _ => None,
    }
}

fn parse_time_text(value: &str) -> Option<i64> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    if text.len() == 10 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-' && text.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-') {
        let year: i64 = text[0..4].parse().ok()?;
        let month: u32 = text[5..7].parse().ok()?;
        let day: u32 = text[8..10].parse().ok()?;
        return civil_micros(year, month, day, 0, 0, 0, 0);
    }
    let text = text.replace('Z', "+00:00").replace('z', "+00:00");
    let (date, rest) = text.split_once(['T', ' '])?;
    if date.len() != 10 {
        return None;
    }
    let year: i64 = date[0..4].parse().ok()?;
    let month: u32 = date[5..7].parse().ok()?;
    let day: u32 = date[8..10].parse().ok()?;
    let bytes = rest.as_bytes();
    let mut idx = None;
    for (i, byte) in bytes.iter().enumerate().skip(1) {
        if *byte == b'+' || *byte == b'-' {
            idx = Some(i);
        }
    }
    let idx = idx?;
    let time = &rest[..idx];
    let offset = &rest[idx..];
    let mut parts = time.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second_text = parts.next().unwrap_or("0");
    let (second, frac) = match second_text.split_once('.') {
        Some((whole, frac)) => (whole.parse().ok()?, frac_micros(frac)?),
        None => (second_text.parse().ok()?, 0),
    };
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let body = offset.get(1..)?;
    let off_hour: i64 = body.get(0..2)?.parse().ok()?;
    let off_min: i64 = if body.len() >= 5 { body.get(3..5)?.parse().ok()? } else { 0 };
    let base = civil_micros(year, month, day, hour, minute, second, frac)?;
    Some(base - sign * (off_hour * 3600 + off_min * 60) * 1_000_000)
}

fn frac_micros(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut digits = text.chars().take(6).collect::<String>();
    while digits.len() < 6 {
        digits.push('0');
    }
    digits.parse().ok()
}

fn path_parts(path: &Path) -> Vec<String> {
    path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect()
}

fn iso(micros: Option<i64>) -> String {
    let Some(micros) = micros else {
        return String::new();
    };
    let secs = micros.div_euclid(1_000_000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", tod / 3600, (tod % 3600) / 60, tod % 60)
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

fn usage_cmd(args: &[String]) -> i32 {
    let parsed = match parse_base(args, &["--json"]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let now = match now_from(&parsed.now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(&parsed.project, &parsed.principal);
    let (table, receipt_count) = usage_table(&vault);
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        if !vault.resolver.effective(&path) || !vault.resolver.visible(&path, true) {
            continue;
        }
        let rel = vault.rel(&path);
        let entry = table.get(&rel).cloned().unwrap_or_default();
        let title = vault.title(&path);
        rows.push((rel, entry, title));
    }
    if parsed.flags.iter().any(|flag| flag == "--json") {
        let mut out = format!("{{\"status\":\"ok\",\"receipts\":{receipt_count},\"derived\":true,\"now\":\"{}\",\"records\":[", iso(Some(now)));
        for (index, (rel, entry, title)) in rows.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"ref\":");
            json_string(rel, &mut out);
            out.push_str(",\"title\":");
            json_string(title, &mut out);
            out.push_str(&format!(
                ",\"uses\":{},\"rendered\":{},\"useful\":{},\"partial\":{},\"not_useful\":{},\"supported\":{},\"last_used\":",
                entry.uses, entry.rendered, entry.useful, entry.partial, entry.not_useful, entry.supported
            ));
            let last = iso(entry.last_used);
            if last.is_empty() {
                out.push_str("null");
            } else {
                json_string(&last, &mut out);
            }
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("ref\tuses\trendered\tuseful\tpartial\tnot_useful\tlast_used\ttitle");
    for (rel, entry, title) in rows {
        let last = iso(entry.last_used);
        println!("{rel}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", entry.uses, entry.rendered, entry.useful, entry.partial, entry.not_useful, if last.is_empty() { "never" } else { &last }, clean_text(&title));
    }
    0
}

fn coaccess_cmd(args: &[String]) -> i32 {
    let mut min_count = 2i64;
    let mut filtered = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--min-count" {
            min_count = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(2);
            index += 2;
            continue;
        }
        filtered.push(args[index].clone());
        index += 1;
    }
    let parsed = match parse_base(&filtered, &[]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let now = match now_from(&parsed.now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(&parsed.project, &parsed.principal);
    println!("ref_a\tref_b\tuseful_packs\tfeedback");
    for (left, right, count, feedback) in coaccess_pairs(&mut vault, now, min_count.max(1)) {
        println!("{left}\t{right}\t{count}\t{}", feedback.join(","));
    }
    0
}

struct BaseArgs {
    project: String,
    principal: String,
    now: String,
    flags: Vec<String>,
}

fn parse_base(args: &[String], flags: &[&str]) -> Result<BaseArgs, i32> {
    let mut project = None;
    let mut principal = String::new();
    let mut now = String::new();
    let mut seen = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if flags.iter().any(|flag| *flag == arg) {
            seen.push(arg.to_string());
            index += 1;
            continue;
        }
        match arg {
            "--project-dir" => {
                project = args.get(index + 1).cloned();
                index += 2;
            }
            "--principal" => {
                principal = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--now" => {
                now = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            _ => return Err(2),
        }
    }
    let Some(project) = project else {
        return Err(2);
    };
    Ok(BaseArgs { project, principal, now, flags: seen })
}

#[derive(Clone, Default)]
struct Usage {
    uses: i64,
    rendered: i64,
    useful: i64,
    partial: i64,
    not_useful: i64,
    supported: i64,
    last_used: Option<i64>,
}

fn usage_table(vault: &Vault) -> (HashMap<String, Usage>, usize) {
    let mut table: HashMap<String, Usage> = HashMap::new();
    let receipts = read_receipts(&vault.resolver.root);
    for receipt in &receipts {
        let when = receipt.recorded_at;
        let mut selected = receipt.selected.clone();
        selected.sort();
        selected.dedup();
        for reference in selected {
            if !reference.starts_with("okf/") {
                continue;
            }
            let entry = table.entry(reference).or_default();
            entry.uses += 1;
            if let Some(when) = when {
                if entry.last_used.map(|last| when > last).unwrap_or(true) {
                    entry.last_used = Some(when);
                }
            }
        }
        let mut rendered = receipt.rendered.clone();
        rendered.sort();
        rendered.dedup();
        for reference in rendered {
            if reference.starts_with("okf/") {
                table.entry(reference).or_default().rendered += 1;
            }
        }
    }
    let used_by_feedback = feedback_used_refs(vault);
    for (name, usefulness, refs, when) in feedback_rows(vault) {
        let key = match usefulness.as_str() {
            "useful" => "useful",
            "partial" => "partial",
            "not-useful" => "not_useful",
            _ => continue,
        };
        let mut refs = refs;
        if let Some(used) = used_by_feedback.get(&name) {
            if key != "not_useful" {
                for reference in &refs {
                    if used.iter().any(|item| item == reference) {
                        table.entry(reference.clone()).or_default().supported += 1;
                    }
                }
                refs.retain(|reference| used.iter().any(|item| item == reference));
            }
        }
        for reference in refs {
            let entry = table.entry(reference).or_default();
            match key {
                "useful" => entry.useful += 1,
                "partial" => entry.partial += 1,
                _ => entry.not_useful += 1,
            }
            if let Some(when) = when {
                if entry.last_used.map(|last| when > last).unwrap_or(true) {
                    entry.last_used = Some(when);
                }
            }
        }
    }
    (table, receipts.len())
}

struct Receipt {
    recorded_at: Option<i64>,
    selected: Vec<String>,
    rendered: Vec<String>,
}

fn read_receipts(root: &Path) -> Vec<Receipt> {
    let path = root.join("audit").join("retrieval-receipts.jsonl");
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Vec::new();
    }
    let Ok(raw) = fs::read(&path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&raw);
    let mut rows = Vec::new();
    for line in text.lines() {
        let Some(Json::Map(fields)) = parse_json(line) else {
            continue;
        };
        let selected = match map_get(&fields, "selected") {
            None => Vec::new(),
            Some(Json::List(items)) => items.iter().filter_map(|item| match item {
                Json::String(text) => Some(text.clone()),
                _ => None,
            }).collect(),
            Some(_) => continue,
        };
        let rendered = match map_get(&fields, "rendered_selection") {
            Some(Json::List(items)) => items.iter().filter_map(|item| match item {
                Json::String(text) => Some(text.clone()),
                _ => None,
            }).collect(),
            _ => Vec::new(),
        };
        let recorded_at = match map_get(&fields, "recorded_at") {
            Some(Json::String(text)) => parse_time_text(text),
            _ => None,
        };
        rows.push(Receipt { recorded_at, selected, rendered });
    }
    rows
}

fn feedback_rows(vault: &Vault) -> Vec<(String, String, Vec<String>, Option<i64>)> {
    let mut rows = Vec::new();
    for (path, fields) in vault.frontmatter_dir("feedback") {
        if clean(Vault::field(&fields, "type")) != "RetrievalFeedback" {
            continue;
        }
        let usefulness = clean(Vault::field(&fields, "brain_usefulness"));
        let refs = pack_refs(&vault.resolver.root, &clean(Vault::field(&fields, "brain_pack_ref")), &clean(Vault::field(&fields, "brain_pack_hash_sha256")));
        rows.push((path.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string(), usefulness, refs, parse_time(Vault::field(&fields, "brain_recorded_at"))));
    }
    rows
}

fn feedback_used_refs(vault: &Vault) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for (path, fields) in vault.frontmatter_dir("feedback") {
        if clean(Vault::field(&fields, "type")) != "RetrievalFeedback" || Vault::field(&fields, "brain_used_refs").is_none() {
            continue;
        }
        out.insert(path.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string(), ref_list(Vault::field(&fields, "brain_used_refs")));
    }
    out
}

fn pack_refs(root: &Path, pack_ref: &str, expected_hash: &str) -> Vec<String> {
    let mut text = pack_ref.trim().to_string();
    if !safe_ref(&text) {
        return Vec::new();
    }
    while let Some(rest) = text.strip_prefix("./") {
        text = rest.to_string();
    }
    let pack = root.join(&text);
    let Ok(meta) = fs::symlink_metadata(&pack) else {
        return Vec::new();
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Vec::new();
    }
    let Ok(raw) = fs::read(&pack) else {
        return Vec::new();
    };
    if !expected_hash.is_empty() && hex_sha(&raw) != expected_hash {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&raw);
    let mut refs = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(rest) = line.strip_prefix("Expansion: <code>") else {
            continue;
        };
        let Some(end) = rest.find("</code>") else {
            continue;
        };
        let reference = rest[..end].trim();
        if reference.contains('<') || reference.is_empty() {
            continue;
        }
        if reference.starts_with("okf/") && !refs.iter().any(|item| item == reference) {
            refs.push(reference.to_string());
        }
    }
    refs
}

fn coaccess_pairs(vault: &mut Vault, now: i64, min_count: i64) -> Vec<(String, String, i64, Vec<String>)> {
    let mut counts: HashMap<(String, String), Vec<String>> = HashMap::new();
    for (name, usefulness, refs, _) in feedback_rows(vault) {
        if usefulness != "useful" {
            continue;
        }
        let mut unique = refs;
        unique.sort();
        unique.dedup();
        for left_index in 0..unique.len() {
            for right in unique.iter().skip(left_index + 1) {
                counts.entry((unique[left_index].clone(), right.clone())).or_default().push(name.clone());
            }
        }
    }
    let mut existing = Vec::new();
    for (_, fields) in vault.frontmatter_dir("projections") {
        if clean(Vault::field(&fields, "type")) == "AssociativeProjection" && clean(Vault::field(&fields, "brain_projection_state")) == "active" {
            let mut pair = [clean(Vault::field(&fields, "brain_association_a")), clean(Vault::field(&fields, "brain_association_b"))];
            pair.sort();
            existing.push((pair[0].clone(), pair[1].clone()));
        }
    }
    let mut rows = Vec::new();
    for ((left, right), feedback) in counts {
        if (feedback.len() as i64) < min_count || existing.iter().any(|pair| pair == &(left.clone(), right.clone())) {
            continue;
        }
        let Some(left_path) = vault.resolver.canonical_ref(&left) else {
            continue;
        };
        let Some(right_path) = vault.resolver.canonical_ref(&right) else {
            continue;
        };
        if !vault.eligible(&left_path, now, true) || !vault.eligible(&right_path, now, true) {
            continue;
        }
        let mut feedback = feedback;
        feedback.sort();
        rows.push((left, right, feedback.len() as i64, feedback));
    }
    rows.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
    rows
}

fn clean_text(text: &str) -> String {
    text.replace('\t', " ").replace('\r', " ").replace('\n', " ").trim().to_string()
}

fn json_string(text: &str, out: &mut String) {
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
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

enum Json {
    Null,
    Bool(#[allow(dead_code)] bool),
    Number,
    String(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

fn map_get<'a>(fields: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    fields.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

fn parse_json(text: &str) -> Option<Json> {
    let mut parser = JsonParser { text: text.as_bytes(), index: 0 };
    parser.skip();
    let value = parser.value()?;
    parser.skip();
    if parser.index == parser.text.len() { Some(value) } else { None }
}

struct JsonParser<'a> {
    text: &'a [u8],
    index: usize,
}

impl JsonParser<'_> {
    fn skip(&mut self) {
        while self.index < self.text.len() && self.text[self.index].is_ascii_whitespace() {
            self.index += 1;
        }
    }
    fn value(&mut self) -> Option<Json> {
        self.skip();
        match self.text.get(self.index)? {
            b'n' => self.lit(b"null", Json::Null),
            b't' => self.lit(b"true", Json::Bool(true)),
            b'f' => self.lit(b"false", Json::Bool(false)),
            b'"' => self.string().map(Json::String),
            b'[' => self.list(),
            b'{' => self.map(),
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }
    fn lit(&mut self, word: &[u8], value: Json) -> Option<Json> {
        if self.text.get(self.index..self.index + word.len()) == Some(word) {
            self.index += word.len();
            Some(value)
        } else {
            None
        }
    }
    fn string(&mut self) -> Option<String> {
        self.index += 1;
        let mut out = String::new();
        while self.index < self.text.len() {
            let byte = self.text[self.index];
            self.index += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let esc = *self.text.get(self.index)?;
                    self.index += 1;
                    match esc {
                        b'"' | b'\\' | b'/' => out.push(esc as char),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = std::str::from_utf8(self.text.get(self.index..self.index + 4)?).ok()?;
                            self.index += 4;
                            out.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
                        }
                        _ => return None,
                    }
                }
                _ => {
                    let start = self.index - 1;
                    while self.index < self.text.len() && self.text[self.index] != b'"' && self.text[self.index] != b'\\' {
                        self.index += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.text[start..self.index]).ok()?);
                }
            }
        }
        None
    }
    fn number(&mut self) -> Option<Json> {
        let start = self.index;
        if self.text.get(self.index) == Some(&b'-') {
            self.index += 1;
        }
        while self.index < self.text.len() && self.text[self.index].is_ascii_digit() {
            self.index += 1;
        }
        if self.text.get(self.index) == Some(&b'.') {
            self.index += 1;
            while self.index < self.text.len() && self.text[self.index].is_ascii_digit() {
                self.index += 1;
            }
        }
        if matches!(self.text.get(self.index), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.text.get(self.index), Some(b'+' | b'-')) {
                self.index += 1;
            }
            while self.index < self.text.len() && self.text[self.index].is_ascii_digit() {
                self.index += 1;
            }
        }
        if self.index == start { None } else { Some(Json::Number) }
    }
    fn list(&mut self) -> Option<Json> {
        self.index += 1;
        let mut items = Vec::new();
        self.skip();
        if self.text.get(self.index) == Some(&b']') {
            self.index += 1;
            return Some(Json::List(items));
        }
        loop {
            items.push(self.value()?);
            self.skip();
            match self.text.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return Some(Json::List(items));
                }
                _ => return None,
            }
        }
    }
    fn map(&mut self) -> Option<Json> {
        self.index += 1;
        let mut fields = Vec::new();
        self.skip();
        if self.text.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Some(Json::Map(fields));
        }
        loop {
            self.skip();
            if self.text.get(self.index) != Some(&b'"') {
                return None;
            }
            let key = self.string()?;
            self.skip();
            if self.text.get(self.index) != Some(&b':') {
                return None;
            }
            self.index += 1;
            fields.push((key, self.value()?));
            self.skip();
            match self.text.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Some(Json::Map(fields));
                }
                _ => return None,
            }
        }
    }
}

fn civil_micros(year: i64, month: u32, day: u32, hour: i64, minute: i64, second: i64, frac: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp as u64 + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe as i64 - 719468;
    Some(((days * 86400 + hour * 3600 + minute * 60 + second) * 1_000_000) + frac)
}
