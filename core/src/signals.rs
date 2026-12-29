//! Read-only memory signal commands that no longer need the Python helper.

use crate::facts;
use crate::frontmatter::{self, FieldValue};
use crate::lifecycle::Resolver;
use crate::vault;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "independent-sources" => independent_sources_cmd(args),
        "validate-anchor" => validate_anchor_cmd(args),
        "state-fingerprint" => state_fingerprint_cmd(args),
        "usage" => usage_cmd(args),
        "coaccess" => coaccess_cmd(args),
        "intentions" => intentions_cmd(args),
        "stability" => stability_cmd(args),
        "triage" => triage_cmd(args),
        "pack-group-cap" => pack_group_cap_cmd(args),
        "rerank" => rerank_cmd(args),
        "value-rerank" => value_rerank_cmd(args),
        "feedback-attribute" => feedback_attribute_cmd(args),
        "pack-judge" => pack_judge_cmd(args),
        "merge-screen" => merge_screen_cmd(args),
        "premise-check" => premise_check_cmd(args),
        "anchors" => anchors_cmd(args),
        "eval-fairness" => eval_fairness_cmd(args),
        "audit-replay" => audit_replay_cmd(args),
        "notices" => notices_cmd(args),
        "doctor" => doctor_cmd(args),
        "maintenance" => maintenance_cmd(args),
        "brief" => crate::brief::run(args),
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

pub(crate) fn clean(value: Option<&FieldValue>) -> String {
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

pub(crate) struct Vault {
    pub(crate) resolver: Resolver,
    pub(crate) principal: String,
    fields: HashMap<PathBuf, Vec<(String, FieldValue)>>,
    superseded: Option<Vec<PathBuf>>,
}

impl Vault {
    pub(crate) fn new(project_dir: &str, principal: &str) -> Self {
        let resolver = Resolver::new(Path::new(project_dir), principal, "");
        Self { resolver, principal: principal.to_string(), fields: HashMap::new(), superseded: None }
    }

    pub(crate) fn meta(&mut self, path: &Path) -> &[(String, FieldValue)] {
        let path = PathBuf::from(vault::vault_real_python(path));
        if !self.fields.contains_key(&path) {
            self.resolver.load(&path);
            let raw = fs::read(&path).ok();
            let parsed = raw.as_ref().and_then(|raw| frontmatter::parse_bytes(raw).ok());
            let mut fields = parsed.map(|doc| doc.fields).unwrap_or_default();
            if let Some(raw) = raw.as_ref() {
                normalize_yaml_timestamps(raw, &mut fields);
            }
            self.fields.insert(path.clone(), fields);
        }
        self.fields.get(&path).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn field<'a>(fields: &'a [(String, FieldValue)], name: &str) -> Option<&'a FieldValue> {
        fields.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    pub(crate) fn rel(&self, path: &Path) -> String {
        self.resolver.relative(path)
    }

    pub(crate) fn body(&mut self, path: &Path) -> String {
        let raw = fs::read(path).ok();
        raw.as_ref().and_then(|raw| frontmatter::parse_bytes(raw).ok()).map(|doc| doc.body).unwrap_or_default()
    }

    pub(crate) fn title(&mut self, path: &Path) -> String {
        let fields = self.meta(path).to_vec();
        let value = clean(Vault::field(&fields, "title"));
        if value.is_empty() {
            path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string()
        } else {
            value
        }
    }

    pub(crate) fn frontmatter_dir(&self, folder: &str) -> Vec<(PathBuf, Vec<(String, FieldValue)>)> {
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
        paths.sort_by(|a, b| vault::path_parts(a).cmp(&vault::path_parts(b)));
        let mut records = Vec::new();
        for path in paths {
            let Ok(raw) = fs::read(&path) else {
                continue;
            };
            let Ok(doc) = frontmatter::parse_bytes(&raw) else {
                continue;
            };
            let mut fields = doc.fields;
            normalize_yaml_timestamps(&raw, &mut fields);
            records.push((path, fields));
        }
        records
    }

    pub(crate) fn semantic_files(&self) -> Vec<PathBuf> {
        self.resolver.files.iter().filter(|path| path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()) != Some("retractions")).cloned().collect()
    }

    pub(crate) fn superseded(&mut self) -> Vec<PathBuf> {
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

    pub(crate) fn eligible(&mut self, path: &Path, now: i64, include_cold: bool) -> bool {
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

pub(crate) fn state_fingerprint(vault: &mut Vault, key: &str, now: i64) -> String {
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

pub(crate) fn ref_list(value: Option<&FieldValue>) -> Vec<String> {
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

pub(crate) fn now_from(value: &str) -> Result<i64, String> {
    if !value.is_empty() {
        return parse_time_text(value).ok_or_else(|| "memory-signals: --now must be an ISO-8601 datetime with timezone".into());
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs() as i64).unwrap_or(0);
    Ok(secs * 1_000_000)
}

pub(crate) fn parse_time(value: Option<&FieldValue>) -> Option<i64> {
    match value {
        None | Some(FieldValue::Null) => None,
        Some(FieldValue::Text(text)) | Some(FieldValue::Real(text)) => parse_time_text(text),
        Some(FieldValue::Int(n)) => parse_time_text(&n.to_string()),
        _ => None,
    }
}

pub(crate) fn map_field<'a>(value: Option<&'a FieldValue>, key: &str) -> Option<&'a FieldValue> {
    match value {
        Some(FieldValue::Map(fields)) => fields.iter().find(|(name, _)| name == key).map(|(_, item)| item),
        _ => None,
    }
}

pub(crate) fn record_created(fields: &[(String, FieldValue)]) -> Option<i64> {
    let generated = Vault::field(fields, "generated");
    for value in [Vault::field(fields, "brain_observed_at"), map_field(generated, "at"), Vault::field(fields, "timestamp")] {
        if let Some(parsed) = parse_time(value) {
            return Some(parsed);
        }
    }
    None
}

pub(crate) fn verification_times(fields: &[(String, FieldValue)]) -> Vec<i64> {
    let mut times = Vec::new();
    let events = match Vault::field(fields, "verified") {
        Some(FieldValue::List(items)) => items.clone(),
        Some(other) => vec![other.clone()],
        None => Vec::new(),
    };
    for event in events {
        if let Some(parsed) = parse_time(map_field(Some(&event), "at")) {
            times.push(parsed);
        }
    }
    for name in ["brain_last_verified_at", "last_validated_at"] {
        if let Some(parsed) = parse_time(Vault::field(fields, name)) {
            times.push(parsed);
        }
    }
    times
}

const FSRS_W: [f64; 17] = [0.4872, 1.4003, 3.7145, 13.8206, 5.1618, 1.2298, 0.8975, 0.031, 1.6474, 0.1367, 1.0461, 2.1072, 0.0793, 0.3246, 1.587, 0.2272, 2.8755];
const FSRS_DECAY: f64 = -0.5;
const FSRS_FACTOR: f64 = 19.0 / 81.0;
const FSRS_DIFFICULTY: f64 = 5.0;
const FSRS_MAX_DAYS: f64 = 365.0;
const FSRS_MIN_DAYS: f64 = 1.0;
const FSRS_RETENTION: f64 = 0.9;

fn fsrs_retrievability(elapsed_days: f64, stability: f64) -> f64 {
    (1.0 + FSRS_FACTOR * elapsed_days.max(0.0) / stability.max(0.01)).powf(FSRS_DECAY)
}

fn fsrs_interval(stability: f64) -> f64 {
    let days = stability / FSRS_FACTOR * (FSRS_RETENTION.powf(1.0 / FSRS_DECAY) - 1.0);
    days.max(FSRS_MIN_DAYS).min(FSRS_MAX_DAYS)
}

fn fsrs_success(stability: f64, retrievability: f64, hard: bool) -> f64 {
    let w = FSRS_W;
    let mut growth = w[8].exp() * (11.0 - FSRS_DIFFICULTY) * stability.powf(-w[9]) * ((w[10] * (1.0 - retrievability)).exp() - 1.0);
    if hard {
        growth *= w[15];
    }
    (stability * (1.0 + growth)).min(FSRS_MAX_DAYS * 4.0)
}

fn fsrs_lapse(stability: f64, retrievability: f64) -> f64 {
    let w = FSRS_W;
    let value = w[11] * FSRS_DIFFICULTY.powf(-w[12]) * ((stability + 1.0).powf(w[13]) - 1.0) * (w[14] * (1.0 - retrievability)).exp();
    value.min(stability).max(0.1)
}

pub(crate) fn py_round(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    let scaled = value * factor;
    let low = scaled.floor();
    let high = low + 1.0;
    let low_value = low / factor;
    let high_value = high / factor;
    let low_dist = (value - low_value).abs();
    let high_dist = (value - high_value).abs();
    let chosen = if low_dist == high_dist {
        if (low as i64) % 2 == 0 { low } else { high }
    } else if low_dist < high_dist {
        low
    } else {
        high
    };
    chosen / factor
}

pub(crate) fn py_float(value: f64) -> String {
    let text = format!("{value}");
    if text.contains('.') || text.contains('e') || text.contains('E') {
        text
    } else {
        format!("{text}.0")
    }
}

fn stability_cmd(args: &[String]) -> i32 {
    let mut reference = String::new();
    let mut json = false;
    let mut filtered = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--ref" => {
                reference = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => {
                filtered.push(other.to_string());
                if other == "--project-dir" || other == "--principal" || other == "--now" {
                    if let Some(value) = args.get(index + 1) {
                        filtered.push(value.clone());
                    }
                    index += 2;
                } else {
                    index += 1;
                }
            }
        }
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
    let mut rows = stability_rows(&mut vault, now);
    if !reference.is_empty() {
        rows.retain(|row| row.rel == reference || Path::new(&row.rel).file_stem().and_then(|name| name.to_str()) == Some(reference.as_str()));
    }
    if json {
        let mut out = format!("{{\"status\":\"ok\",\"derived\":true,\"model\":\"fsrs-4.5-default-weights\",\"desired_retention\":{},\"now\":\"{}\",\"records\":[", py_float(FSRS_RETENTION), iso(Some(now)));
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"ref\":");
            json_string(&row.rel, &mut out);
            out.push_str(",\"title\":");
            json_string(&row.title, &mut out);
            out.push_str(&format!(
                ",\"stability_days\":{},\"retrievability\":{},\"last_review\":\"{}\",\"next_review\":\"{}\",\"stale_after\":",
                py_float(row.stability_days),
                py_float(row.retrievability),
                row.last_review,
                row.next_review
            ));
            if row.stale_after.is_empty() {
                out.push_str("null");
            } else {
                json_string(&row.stale_after, &mut out);
            }
            out.push_str(&format!(
                ",\"suggested_stale_after\":\"{}\",\"last_event\":\"{}\",\"verified_events\":{},\"useful_events\":{},\"contradictions\":{},\"state\":\"{}\"}}",
                row.suggested, row.last_event, row.verified, row.useful, row.contradicted, row.state
            ));
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("ref\tstability_days\tretrievability\tlast_review\tnext_review\tstale_after\tsuggested_stale_after\tstate\tevents\ttitle");
    for row in rows {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\tverified={},useful={},contradicted={}\t{}",
            row.rel,
            py_float(row.stability_days),
            py_float(row.retrievability),
            row.last_review,
            row.next_review,
            if row.stale_after.is_empty() { "none" } else { &row.stale_after },
            row.suggested,
            row.state,
            row.verified,
            row.useful,
            row.contradicted,
            clean_text(&row.title)
        );
    }
    0
}

struct StabilityRow {
    rel: String,
    title: String,
    stability_days: f64,
    retrievability: f64,
    last_review: String,
    next_review: String,
    stale_after: String,
    suggested: String,
    last_event: String,
    verified: i64,
    useful: i64,
    contradicted: i64,
    state: String,
}

fn stability_rows(vault: &mut Vault, now: i64) -> Vec<StabilityRow> {
    let contradictions = contradiction_times(vault);
    let mut useful_times: HashMap<String, Vec<(i64, bool)>> = HashMap::new();
    for (_, usefulness, refs, when) in feedback_rows(vault) {
        let Some(when) = when else { continue };
        if usefulness != "useful" && usefulness != "partial" {
            continue;
        }
        for reference in refs {
            useful_times.entry(reference).or_default().push((when, usefulness == "partial"));
        }
    }
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        let rel = vault.rel(&path);
        let mut start = record_created(&fields);
        let mut events: Vec<(i64, String)> = Vec::new();
        for when in verification_times(&fields) {
            events.push((when, "verified".into()));
        }
        if let Some(items) = useful_times.get(&rel) {
            for (when, hard) in items {
                events.push((*when, if *hard { "useful-hard".into() } else { "useful".into() }));
            }
        }
        if let Some(items) = contradictions.get(&rel) {
            for when in items {
                events.push((*when, "contradicted".into()));
            }
        }
        events.retain(|(when, _)| *when <= now);
        events.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        events.dedup();
        if start.is_none() && !events.is_empty() {
            start = Some(events[0].0);
        }
        let Some(start) = start else { continue };
        let mut stability = FSRS_W[2];
        let mut last = start;
        let mut verified = 0;
        let mut useful = 0;
        let mut contradicted = 0;
        for (when, kind) in &events {
            if *when < start {
                continue;
            }
            let elapsed = (*when - last) as f64 / 1_000_000.0 / 86400.0;
            let retrievability = fsrs_retrievability(elapsed, stability);
            if kind == "contradicted" {
                stability = fsrs_lapse(stability, retrievability);
                contradicted += 1;
            } else {
                stability = fsrs_success(stability, retrievability, kind == "useful-hard");
                if kind == "verified" {
                    verified += 1;
                } else {
                    useful += 1;
                }
            }
            last = *when;
        }
        let interval = fsrs_interval(stability);
        let next = last + timedelta_days(interval);
        let elapsed_now = (now - last) as f64 / 1_000_000.0 / 86400.0;
        let stale_after = clean(Vault::field(&fields, "stale_after"));
        rows.push(StabilityRow {
            rel,
            title: vault.title(&path),
            stability_days: py_round(stability, 3),
            retrievability: py_round(fsrs_retrievability(elapsed_now, stability), 4),
            last_review: iso(Some(last)),
            next_review: iso(Some(next)),
            stale_after,
            suggested: iso(Some(next))[..10].to_string(),
            last_event: events.last().map(|item| item.1.clone()).unwrap_or_else(|| "created".into()),
            verified,
            useful,
            contradicted,
            state: if next <= now { "due".into() } else { "scheduled".into() },
        });
    }
    rows
}

fn timedelta_days(days: f64) -> i64 {
    // CPython datetime.timedelta(days=) rounds to the nearest microsecond.
    (days * 86400.0 * 1_000_000.0).round() as i64
}

fn triage_cmd(args: &[String]) -> i32 {
    let parsed = match parse_base(args, &[]) {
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
    let mut vault = Vault::new(&parsed.project, "");
    let current: Vec<PathBuf> = vault.semantic_files().into_iter().filter(|path| vault.eligible(path, now, true)).collect();
    let mut by_state_key: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut by_topic: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut by_title: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for path in &current {
        let fields = vault.meta(path).to_vec();
        let key = clean(Vault::field(&fields, "brain_state_key"));
        if !key.is_empty() {
            by_state_key.entry(key).or_default().push(path.clone());
        }
        let topic = clean(Vault::field(&fields, "brain_topic_id"));
        if !topic.is_empty() {
            by_topic.entry(topic).or_default().push(path.clone());
        }
        by_title.entry(normalised_title(&vault.title(path))).or_default().push(path.clone());
    }
    let mut rows = Vec::new();
    for (path, fields) in vault.frontmatter_dir("review") {
        let state = clean(Vault::field(&fields, "brain_review_state"));
        if state != "proposed" && state != "needs-validation" {
            continue;
        }
        let review_id = {
            let value = clean(Vault::field(&fields, "brain_candidate_id"));
            if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
        };
        let kind = {
            let value = clean(Vault::field(&fields, "brain_review_kind"));
            if value.is_empty() { "candidate".into() } else { value }
        };
        let title = {
            let value = clean(Vault::field(&fields, "title"));
            if value.is_empty() { review_id.clone() } else { value }
        };
        let risk = {
            let value = clean(Vault::field(&fields, "brain_risk"));
            if value.is_empty() { "medium".into() } else { value }
        };
        let body = fs::read(&path).ok().and_then(|raw| frontmatter::parse_bytes(&raw).ok()).map(|doc| doc.body).unwrap_or_default();
        let mut bucket = "novel";
        let mut reason = "no-matching-concept".to_string();
        let mut replaces = Vec::new();
        for name in ["brain_supersedes", "brain_version_of"] {
            for reference in ref_list(Vault::field(&fields, name)) {
                if let Some(target) = vault.resolver.canonical_ref(&reference) {
                    if !replaces.iter().any(|item| item == &target) {
                        replaces.push(target);
                    }
                }
            }
        }
        let key = clean(Vault::field(&fields, "brain_state_key"));
        let topic = clean(Vault::field(&fields, "brain_topic_id"));
        if kind == "conflict" || kind == "reconsolidation" || kind == "redaction" {
            bucket = "conflict";
            reason = format!("review-kind={kind}");
        } else if clean(Vault::field(&fields, "brain_review_reason")) == "namesake-distinct-entity" {
            bucket = "conflict";
            reason = "namesake-distinct-entity".into();
        } else if !ref_list(Vault::field(&fields, "brain_conflicts")).is_empty() {
            bucket = "conflict";
            reason = "declares-conflicts".into();
        } else if Regex::new(r"(?im)^\s*(contradicts|reconsolidates)\s*:").unwrap().is_match(&body) {
            bucket = "conflict";
            reason = "contradiction-marker".into();
        } else if !key.is_empty() && by_state_key.get(&key).map(|items| !items.is_empty()).unwrap_or(false) {
            let holders = by_state_key.get(&key).cloned().unwrap_or_default();
            if holders.iter().all(|holder| replaces.iter().any(|item| item == holder)) {
                bucket = "fit";
                reason = format!("orderly-update-of-state-key={key}");
            } else {
                bucket = "conflict";
                reason = format!("clashes-with-current-state-key={key}");
            }
        } else if !topic.is_empty() && by_topic.get(&topic).map(|items| !items.is_empty()).unwrap_or(false) {
            bucket = "fit";
            reason = format!("extends-topic={topic}");
        } else if !normalised_title(&title).is_empty() && by_title.get(&normalised_title(&title)).map(|items| !items.is_empty()).unwrap_or(false) {
            let others = by_title.get(&normalised_title(&title)).cloned().unwrap_or_default();
            let distinct = others.iter().all(|other| {
                let other_fields = vault.meta(other).to_vec();
                let other_body = fs::read(other).ok().and_then(|raw| frontmatter::parse_bytes(&raw).ok()).map(|doc| doc.body).unwrap_or_default();
                distinct_entities(&fields, &body, &other_fields, &other_body)
            });
            if distinct {
                bucket = "novel";
                reason = "namesake-of-existing-title".into();
            } else {
                bucket = "fit";
                reason = "matches-existing-title".into();
            }
        } else if !replaces.is_empty() {
            bucket = "fit";
            reason = "declares-replacement".into();
        }
        let when = parse_time(Vault::field(&fields, "timestamp")).or_else(|| parse_time(Vault::field(&fields, "brain_created_at")));
        let confidence = {
            let value = clean(Vault::field(&fields, "brain_confidence"));
            if value.is_empty() { "0.0".into() } else { value }
        };
        rows.push((bucket.to_string(), risk, iso(when), review_id, state, kind, reason, confidence, title));
    }
    rows.sort_by(|a, b| {
        let order = |bucket: &str| match bucket { "conflict" => 0, "novel" => 1, _ => 2 };
        let risk = |value: &str| match value { "high" => 0, "medium" => 1, "low" => 2, _ => 1 };
        order(&a.0).cmp(&order(&b.0)).then(risk(&a.1).cmp(&risk(&b.1))).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3))
    });
    println!("id\tstate\tkind\ttriage\tbatch\treason\tconfidence\ttitle");
    for (bucket, risk, _, review_id, state, kind, reason, confidence, title) in rows {
        let mut batch = match bucket.as_str() {
            "conflict" => "review-first",
            "novel" => "standard",
            _ => "low-risk-batch",
        };
        if bucket == "fit" && risk == "high" {
            batch = "standard";
        }
        println!("{review_id}\t{state}\t{kind}\t{bucket}\t{batch}\t{reason}\t{confidence}\t{}", clean_text(&title));
    }
    0
}

fn pack_group_cap_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut results = None;
    let mut cap = 2i64;
    let mut dropped_out = String::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "-h" || arg == "--help" {
            print!("usage: memory_signals.py pack-group-cap [-h] --project-dir PROJECT_DIR\n                           [--principal PRINCIPAL] [--now NOW] --results RESULTS\n                           [--cap CAP] [--dropped-out DROPPED_OUT]\n");
            return 0;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg, None),
        };
        match flag {
            "--project-dir" | "--principal" | "--now" | "--results" | "--cap" | "--dropped-out" => {
                let value = if let Some(value) = inline {
                    value
                } else {
                    let Some(value) = args.get(index + 1) else {
                        return 2;
                    };
                    index += 1;
                    value.clone()
                };
                match flag {
                    "--project-dir" => project = Some(value),
                    "--principal" => principal = value,
                    "--results" => results = Some(value),
                    "--dropped-out" => dropped_out = value,
                    "--cap" => {
                        let Ok(parsed) = value.parse::<i64>() else {
                            return 2;
                        };
                        cap = parsed;
                    }
                    _ => {}
                }
                index += 1;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(results)) = (project, results) else {
        return 2;
    };
    let text = match fs::read(&results) {
        Ok(raw) => match String::from_utf8(raw) {
            Ok(text) => text,
            Err(_) => return 1,
        },
        Err(_) => return 1,
    };
    let lines = python_text_splitlines(&text);
    let mut vault = Vault::new(&project, &principal);
    let mut kept = Vec::new();
    if let Some(header) = lines.first() {
        kept.push(header.clone());
    }
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut dropped = 0i64;
    for line in lines.iter().skip(1) {
        let rel = line.split('\t').next().unwrap_or("");
        let mut group = String::new();
        if cap > 0 && !rel.is_empty() {
            let path = Path::new(&project).join(rel);
            let fields = vault.meta(&path).to_vec();
            group = session_group(&fields);
        }
        if !group.is_empty() {
            let count = counts.entry(group).or_insert(0);
            *count += 1;
            if *count > cap {
                dropped += 1;
                continue;
            }
        }
        kept.push(line.clone());
    }
    let mut out = String::new();
    for line in &kept {
        out.push_str(line);
        out.push('\n');
    }
    print!("{out}");
    if !dropped_out.is_empty() {
        if fs::write(&dropped_out, format!("{dropped}\n")).is_err() {
            return 1;
        }
    }
    0
}

fn rerank_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut ranked = None;
    let mut limit = 20i64;
    let mut reserve = 2i64;
    let mut explore_max = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "-h" || arg == "--help" {
            return 0;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg, None),
        };
        match flag {
            "--project-dir" | "--principal" | "--now" | "--ranked" | "--limit" | "--reserve" | "--explore-max" => {
                let value = if let Some(value) = inline {
                    value
                } else {
                    let Some(value) = args.get(index + 1) else {
                        return 2;
                    };
                    index += 1;
                    value.clone()
                };
                match flag {
                    "--project-dir" => project = Some(value),
                    "--principal" => principal = value,
                    "--ranked" => ranked = Some(value),
                    "--limit" => {
                        let Ok(parsed) = value.parse::<i64>() else { return 2; };
                        limit = parsed;
                    }
                    "--reserve" => {
                        let Ok(parsed) = value.parse::<i64>() else { return 2; };
                        reserve = parsed;
                    }
                    "--explore-max" => {
                        let Ok(parsed) = value.parse::<i64>() else { return 2; };
                        explore_max = Some(parsed);
                    }
                    _ => {}
                }
                index += 1;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(ranked)) = (project, ranked) else {
        return 2;
    };
    let explore_max = match explore_max {
        Some(value) => value,
        None => match std::env::var("MEMTHENA_EXPLORE_MAX_USES") {
            Ok(value) if !value.is_empty() => match value.parse::<i64>() {
                Ok(parsed) => parsed,
                Err(_) => return 1,
            },
            _ => 1,
        },
    };
    let text = match fs::read(&ranked) {
        Ok(raw) => match String::from_utf8(raw) {
            Ok(text) => text,
            Err(_) => return 1,
        },
        Err(_) => return 1,
    };
    let vault = Vault::new(&project, &principal);
    let (table, _) = usage_table(&vault);
    let access = RankAccess::new(&vault);
    let mut rows = Vec::new();
    for line in python_text_splitlines(&text) {
        if line.trim().is_empty() || !access.record(line.split('\t').next().unwrap_or("")) {
            continue;
        }
        let fields: Vec<String> = line.split('\t').map(str::to_string).collect();
        let score = fields.get(1).and_then(|value| value.parse::<f64>().ok()).unwrap_or(0.0);
        let entry = table.get(&fields[0]);
        let uses = entry.map(|item| item.uses + item.rendered).unwrap_or(0);
        let useful = entry.map(|item| item.useful as f64 + 0.5 * item.partial as f64).unwrap_or(0.0);
        let not_useful = entry.map(|item| item.not_useful).unwrap_or(0);
        let supported = entry.map(|item| item.supported).unwrap_or(0);
        let mut multiplier = 1.0 + 0.1 * (uses as f64).ln_1p() + 0.25 * useful.ln_1p() + 0.15 * (supported as f64).ln_1p() - 0.15 * (not_useful as f64).ln_1p();
        if multiplier < 0.5 {
            multiplier = 0.5;
        }
        let retrieved = entry.map(|item| item.uses).unwrap_or(0);
        let rare = retrieved <= explore_max && (useful + not_useful as f64) == 0.0;
        rows.push(RerankRow {
            fields,
            score: score * multiplier,
            rare,
            boosted: multiplier != 1.0,
        });
    }
    rows.sort_by(|left, right| right.score.partial_cmp(&left.score).unwrap_or(std::cmp::Ordering::Equal).then(left.fields[0].cmp(&right.fields[0])));
    let limit = limit.max(1) as usize;
    let reserve = reserve.max(0).min(limit as i64) as usize;
    let split = limit.min(rows.len());
    let mut tail = rows.split_off(split);
    let mut head = rows;
    let mut reserved_paths = Vec::new();
    let rare_in_head = head.iter().filter(|row| row.rare).count();
    if reserve > 0 && rare_in_head < reserve {
        let promotable: Vec<RerankRow> = tail.iter().filter(|row| row.rare && row.score > 0.0).cloned().collect();
        let needed = reserve - rare_in_head;
        for row in promotable.into_iter().take(needed) {
            let Some(slot) = head.iter().rposition(|item| !item.rare && !reserved_paths.iter().any(|path| path == &item.fields[0])) else {
                break;
            };
            let displaced = head.remove(slot);
            tail.insert(0, displaced);
            let Some(found) = tail.iter().position(|item| item.fields == row.fields && item.score == row.score) else {
                break;
            };
            let promoted = tail.remove(found);
            reserved_paths.push(promoted.fields[0].clone());
            head.push(promoted);
        }
    }
    for row in head.into_iter().chain(tail) {
        let mut fields = row.fields;
        if fields.len() > 1 {
            fields[1] = format!("{:.6}", row.score);
        }
        let marker = if reserved_paths.iter().any(|path| path == &fields[0]) {
            "reserved"
        } else if row.boosted {
            "boosted"
        } else {
            "plain"
        };
        fields.push(marker.to_string());
        println!("{}", fields.join("\t"));
    }
    0
}

#[derive(Clone)]
struct RerankRow {
    fields: Vec<String>,
    score: f64,
    rare: bool,
    boosted: bool,
}

fn feedback_attribute_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut pack = None;
    let mut answer = None;
    if let Err(code) = parse_named(args, &mut [
        ("--project-dir", &mut project),
        ("--pack", &mut pack),
        ("--answer", &mut answer),
    ], &mut principal) {
        return code;
    }
    let (Some(project), Some(pack), Some(answer)) = (project, pack, answer) else {
        return 2;
    };
    let answer_text = match fs::read(&answer) {
        Ok(raw) => String::from_utf8_lossy(&raw).into_owned(),
        Err(_) => return 1,
    };
    let mut vault = Vault::new(&project, &principal);
    let pack_path = vault.resolver.root.join(&pack);
    let hash = if pack_path.is_file() {
        fs::read(&pack_path).map(|raw| vault::hex_sha256(&raw)).unwrap_or_default()
    } else {
        String::new()
    };
    for reference in pack_refs(&vault.resolver.root, &pack, &hash) {
        let Some(path) = vault.resolver.canonical_ref(&reference) else {
            continue;
        };
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let text = format!("{}\n{}", vault.title(&path), vault.body(&path));
        if supported_answer(&text, &answer_text) {
            println!("{reference}");
        }
    }
    0
}

fn pack_judge_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut pack = String::new();
    let mut refs_file = String::new();
    let mut visible = String::new();
    let mut later = String::new();
    let mut json = false;
    let mut summary_only = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if arg == "--summary-only" {
            summary_only = true;
            index += 1;
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg, None),
        };
        match flag {
            "--project-dir" | "--principal" | "--now" | "--pack" | "--refs" | "--visible" | "--later" => {
                let value = if let Some(value) = inline {
                    value
                } else {
                    let Some(value) = args.get(index + 1) else { return 2; };
                    index += 1;
                    value.clone()
                };
                match flag {
                    "--project-dir" => project = Some(value),
                    "--principal" => principal = value,
                    "--pack" => pack = value,
                    "--refs" => refs_file = value,
                    "--visible" => visible = value,
                    "--later" => later = value,
                    _ => {}
                }
                index += 1;
            }
            _ => return 2,
        }
    }
    let Some(project) = project else { return 2; };
    let mut vault = Vault::new(&project, &principal);
    let refs = if !pack.is_empty() {
        let pack_path = vault.resolver.root.join(&pack);
        let hash = if pack_path.is_file() {
            fs::read(&pack_path).map(|raw| vault::hex_sha256(&raw)).unwrap_or_default()
        } else {
            String::new()
        };
        pack_refs(&vault.resolver.root, &pack, &hash)
    } else {
        let Ok(raw) = fs::read_to_string(&refs_file) else { return 1; };
        raw.replace(',', "\n").lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect()
    };
    let visible_text = read_optional(&visible);
    let later_text = read_optional(&later);
    if visible_text.is_err() || later_text.is_err() {
        return 1;
    }
    let visible_text = visible_text.unwrap_or_default();
    let later_text = later_text.unwrap_or_default();
    let mut rows = Vec::new();
    for reference in refs {
        let Some(path) = vault.resolver.canonical_ref(&reference) else { continue; };
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let text = format!("{}\n{}", vault.title(&path), vault.body(&path));
        let novel = !( !visible_text.is_empty() && supported_answer(&text, &visible_text) );
        let used = !later_text.is_empty() && supported_answer(&text, &later_text);
        rows.push((vault.rel(&path), novel, used));
    }
    let novel = rows.iter().filter(|row| row.1).count();
    let used = rows.iter().filter(|row| row.2).count();
    let novel_used = rows.iter().filter(|row| row.1 && row.2).count();
    let verdict = if rows.is_empty() {
        "empty"
    } else if novel_used > 0 {
        "used"
    } else if novel == 0 {
        "redundant"
    } else {
        "unused"
    };
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"records\":[");
        for (index, (reference, novel_flag, used_flag)) in rows.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"ref\":");
            json_string(reference, &mut out);
            out.push_str(&format!(",\"novel\":{},\"used\":{}", if *novel_flag { "true" } else { "false" }, if *used_flag { "true" } else { "false" }));
            out.push('}');
        }
        out.push_str(&format!("],\"delivered\":{},\"novel\":{},\"redundant\":{},\"used\":{},\"novel_used\":{},\"verdict\":\"{}\"}}", rows.len(), novel, rows.len() - novel, used, novel_used, verdict));
        println!("{out}");
        return 0;
    }
    if !summary_only {
        println!("ref\tnovel\tused");
        for (reference, novel_flag, used_flag) in &rows {
            println!("{reference}\t{}\t{}", if *novel_flag { "novel" } else { "already-visible" }, if *used_flag { "used" } else { "unused" });
        }
    }
    println!("delivered={}\tnovel={}\tredundant={}\tused={}\tnovel_used={}\tverdict={verdict}", rows.len(), novel, rows.len() - novel, used, novel_used);
    0
}

fn parse_named(args: &[String], required: &mut [(&str, &mut Option<String>)], principal: &mut String) -> Result<(), i32> {
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg, None),
        };
        if flag == "--principal" || flag == "--now" || required.iter().any(|(name, _)| *name == flag) {
            let value = if let Some(value) = inline {
                value
            } else {
                let Some(value) = args.get(index + 1) else { return Err(2); };
                index += 1;
                value.clone()
            };
            if flag == "--principal" {
                *principal = value;
            } else if let Some((_, slot)) = required.iter_mut().find(|(name, _)| *name == flag) {
                **slot = Some(value);
            }
            index += 1;
            continue;
        }
        return Err(2);
    }
    Ok(())
}

fn read_optional(path: &str) -> Result<String, ()> {
    if path.is_empty() {
        return Ok(String::new());
    }
    fs::read(path).map(|raw| String::from_utf8_lossy(&raw).into_owned()).map_err(|_| ())
}

fn premise_check_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut file = None;
    let mut source_root = String::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg, None),
        };
        match flag {
            "--project-dir" | "--principal" | "--now" | "--file" | "--source-root" => {
                let value = if let Some(value) = inline {
                    value
                } else {
                    let Some(value) = args.get(index + 1) else { return 2; };
                    index += 1;
                    value.clone()
                };
                match flag {
                    "--project-dir" => project = Some(value),
                    "--principal" => principal = value,
                    "--file" => file = Some(value),
                    "--source-root" => source_root = value,
                    _ => {}
                }
                index += 1;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(file)) = (project, file) else { return 2; };
    let mut vault = Vault::new(&project, &principal);
    let anchors = ref_list(Vault::field(vault.meta(Path::new(&file)), "brain_code_anchors"));
    if anchors.is_empty() {
        println!("none");
        return 0;
    }
    let root = if source_root.is_empty() { None } else { Some(PathBuf::from(&source_root)) };
    let git_ok = anchor_git_ok(root.as_deref());
    let drift = record_anchor_findings(&anchors, "", "", root.as_deref(), git_ok).into_iter().find(|finding| finding.0 == "code-drift");
    if let Some(finding) = drift {
        let reason = finding.4.split('~').next().unwrap_or("");
        println!("changed\t{reason}");
    } else {
        println!("ok");
    }
    0
}

fn anchors_cmd(args: &[String]) -> i32 {
    let parsed = match parse_base(args, &[]) {
        Ok(parsed) => parsed,
        Err(code) => {
            // --source-root is extra; parse_base rejects unknown flags.
            return anchors_with_source(args).unwrap_or(code);
        }
    };
    emit_anchors(&parsed.project, &parsed.principal, &parsed.now, "")
}

fn anchors_with_source(args: &[String]) -> Option<i32> {
    let mut filtered = Vec::new();
    let mut source_root = String::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--source-root" {
            source_root = args.get(index + 1)?.clone();
            index += 2;
            continue;
        }
        if let Some(value) = args[index].strip_prefix("--source-root=") {
            source_root = value.to_string();
            index += 1;
            continue;
        }
        filtered.push(args[index].clone());
        index += 1;
    }
    let parsed = parse_base(&filtered, &[]).ok()?;
    Some(emit_anchors(&parsed.project, &parsed.principal, &parsed.now, &source_root))
}

fn emit_anchors(project: &str, principal: &str, now_text: &str, source_root: &str) -> i32 {
    let now = match now_from(now_text) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let mut vault = Vault::new(project, principal);
    let root = if source_root.is_empty() { None } else { Some(PathBuf::from(source_root)) };
    let git_ok = anchor_git_ok(root.as_deref());
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let anchors = ref_list(Vault::field(vault.meta(&path), "brain_code_anchors"));
        if anchors.is_empty() {
            continue;
        }
        let rel = vault.rel(&path);
        let title = vault.title(&path);
        rows.extend(record_anchor_findings(&anchors, &rel, &title, root.as_deref(), git_ok));
    }
    rows.sort();
    rows.dedup();
    println!("category\tref\ttitle\tstate\treason\trecommendation");
    for row in rows {
        println!("{}\t{}\t{}\t{}\t{}\t{}", clean_text(&row.0), clean_text(&row.1), clean_text(&row.2), clean_text(&row.3), clean_text(&row.4), clean_text(&row.5));
    }
    0
}

pub(crate) fn code_drift(vault: &mut Vault, now: i64, source_root: &str) -> HashMap<String, String> {
    let mut drift = HashMap::new();
    if source_root.is_empty() {
        return drift;
    }
    let root = PathBuf::from(source_root);
    let git_ok = anchor_git_ok(Some(root.as_path()));
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let anchors = ref_list(Vault::field(vault.meta(&path), "brain_code_anchors"));
        if anchors.is_empty() {
            continue;
        }
        let rel = vault.rel(&path);
        let title = vault.title(&path);
        for finding in record_anchor_findings(&anchors, &rel, &title, Some(root.as_path()), git_ok) {
            if finding.0 == "code-drift" {
                drift.entry(rel.clone()).or_insert_with(|| finding.4.split('~').next().unwrap_or("").to_string());
            }
        }
    }
    drift
}

fn anchor_git_ok(root: Option<&Path>) -> bool {
    let Some(root) = root else { return false; };
    if !root.is_dir() {
        return false;
    }
    git_code(root, &["rev-parse", "--is-inside-work-tree"]) == Some(0)
}

fn git_code(root: &Path, args: &[&str]) -> Option<i32> {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return None;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if started.elapsed() >= Duration::from_secs(20) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return None,
        }
    }
}

fn record_anchor_findings(anchors: &[String], rel: &str, title: &str, root: Option<&Path>, git_ok: bool) -> Vec<(String, String, String, String, String, String)> {
    let mut findings = Vec::new();
    for anchor in anchors {
        let anchor = anchor.trim();
        let Some(caps) = anchor_re().captures(anchor) else {
            findings.push(("code-anchor".into(), rel.into(), title.into(), "invalid-anchor".into(), format!("anchor={anchor}"), "fix-anchor".into()));
            continue;
        };
        let anchored_path = caps.name("path").map(|item| item.as_str()).unwrap_or("");
        let commit = caps.name("commit").map(|item| item.as_str()).unwrap_or("");
        if !safe_ref(anchored_path) {
            findings.push(("code-anchor".into(), rel.into(), title.into(), "invalid-anchor".into(), format!("anchor={anchor}"), "fix-anchor".into()));
            continue;
        }
        let Some(root) = root.filter(|_| git_ok) else {
            findings.push(("code-anchor".into(), rel.into(), title.into(), "unverifiable".into(), format!("no-git-source-root~{anchor}"), "check-source-root".into()));
            continue;
        };
        let commit_spec = format!("{commit}^{{commit}}");
        match git_code(root, &["cat-file", "-e", &commit_spec]) {
            Some(0) => {}
            Some(_) => {
                findings.push(("code-anchor".into(), rel.into(), title.into(), "unknown-commit".into(), format!("anchor={anchor}"), "reverify".into()));
                continue;
            }
            None => {
                findings.push(("code-anchor".into(), rel.into(), title.into(), "unverifiable".into(), format!("git-unavailable~{anchor}"), "check-source-root".into()));
                continue;
            }
        }
        let head_spec = format!("HEAD:{anchored_path}");
        match git_code(root, &["cat-file", "-e", &head_spec]) {
            Some(0) => {}
            Some(_) => {
                findings.push(("code-drift".into(), rel.into(), title.into(), "reverify".into(), format!("anchored-path-missing~{anchor}"), "reverify".into()));
                continue;
            }
            None => {
                findings.push(("code-anchor".into(), rel.into(), title.into(), "unverifiable".into(), format!("git-unavailable~{anchor}"), "check-source-root".into()));
                continue;
            }
        }
        match git_code(root, &["diff", "--quiet", commit, "HEAD", "--", anchored_path]) {
            Some(1) => findings.push(("code-drift".into(), rel.into(), title.into(), "reverify".into(), format!("anchored-file-changed~{anchor}"), "reverify".into())),
            Some(0) => {}
            _ => findings.push(("code-anchor".into(), rel.into(), title.into(), "unverifiable".into(), format!("git-diff-failed~{anchor}"), "check-source-root".into())),
        }
    }
    findings
}

fn merge_screen_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut review = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg, None),
        };
        match flag {
            "--project-dir" | "--principal" | "--now" | "--review" => {
                let value = if let Some(value) = inline {
                    value
                } else {
                    let Some(value) = args.get(index + 1) else { return 2; };
                    index += 1;
                    value.clone()
                };
                match flag {
                    "--project-dir" => project = Some(value),
                    "--principal" => principal = value,
                    "--review" => review = Some(value),
                    _ => {}
                }
                index += 1;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(review)) = (project, review) else { return 2; };
    let Ok(raw) = fs::read(&review) else { return 1; };
    let Ok(doc) = frontmatter::parse_bytes(&raw) else { return 1; };
    let mut fields = doc.fields;
    normalize_yaml_timestamps(&raw, &mut fields);
    let mut vault = Vault::new(&project, &principal);
    let supersedes = ref_list(Vault::field(&fields, "brain_supersedes"));
    let mut refs = ref_list(Vault::field(&fields, "brain_merge_of"));
    refs.extend(ref_list(Vault::field(&fields, "brain_compressed_from")));
    if supersedes.len() >= 2 {
        refs.extend(supersedes.clone());
    }
    let mut targets = Vec::new();
    for reference in &refs {
        if let Some(path) = vault.resolver.canonical_ref(reference) {
            if !targets.iter().any(|item| item == &path) {
                targets.push(path);
            }
        }
    }
    if targets.is_empty() {
        println!("ok\tnot-a-merge");
        return 0;
    }
    let merged = format!("{}\n{}", clean(Vault::field(&fields, "title")), doc.body);
    let low = merged.to_lowercase();
    let mut lost: Vec<(String, Vec<String>)> = Vec::new();
    for path in &targets {
        let text = format!("{}\n{}", vault.title(path), vault.body(path));
        let missing: Vec<String> = answer_tokens(&text).into_iter().filter(|token| !low.contains(&token.to_lowercase())).collect();
        if !missing.is_empty() {
            lost.push((vault.rel(path), missing));
        }
    }
    let extra: Vec<String> = ref_list(Vault::field(&fields, "brain_preserve_terms")).into_iter().filter(|term| !term.is_empty() && !low.contains(&term.to_lowercase())).collect();
    if !extra.is_empty() {
        lost.push(("brain_preserve_terms".into(), extra));
    }
    let mut merge_refs = ref_list(Vault::field(&fields, "brain_merge_of"));
    if supersedes.len() >= 2 {
        merge_refs.extend(supersedes);
    }
    let have = merge_source_keys(&fields);
    let mut seen = Vec::new();
    for reference in merge_refs {
        let Some(path) = vault.resolver.canonical_ref(&reference) else { continue; };
        if seen.iter().any(|item| item == &path) {
            continue;
        }
        seen.push(path.clone());
        let original = vault.meta(&path).to_vec();
        let mut dropped: Vec<String> = merge_source_keys(&original).into_iter().filter(|key| !have.iter().any(|item| item == key)).collect();
        dropped.sort();
        if !dropped.is_empty() {
            lost.push((vault.rel(&path), dropped.into_iter().map(|key| format!("source={key}")).collect()));
        }
    }
    if lost.is_empty() {
        println!("ok\t{} original(s) preserved", targets.len());
        return 0;
    }
    let detail = lost.iter().map(|(reference, missing)| format!("{reference}: {}", missing.iter().take(8).cloned().collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join("; ");
    println!("hold\t{detail}");
    0
}

fn merge_source_keys(fields: &[(String, FieldValue)]) -> Vec<String> {
    let mut keys = Vec::new();
    for name in ["brain_source_ref", "brain_source_evidence"] {
        let value = clean(Vault::field(fields, name));
        if !value.is_empty() && !keys.iter().any(|item| item == &value) {
            keys.push(value);
        }
    }
    for value in ref_list(Vault::field(fields, "brain_corroborating_sources")) {
        if !keys.iter().any(|item| item == &value) {
            keys.push(value);
        }
    }
    if let Some(FieldValue::List(items)) = Vault::field(fields, "sources") {
        for item in items {
            let FieldValue::Map(map) = item else { continue; };
            let resource = map.iter().find(|(key, _)| key == "resource").map(|(_, value)| clean(Some(value))).unwrap_or_default();
            if !resource.is_empty() && !resource.starts_with("review record ") && !keys.iter().any(|item| item == &resource) {
                keys.push(resource);
            }
        }
    }
    keys.into_iter().filter(|key| key != "none").collect()
}

fn supported_answer(record_text: &str, answer: &str) -> bool {
    let low = answer.to_lowercase();
    let tokens = answer_tokens(record_text);
    if !tokens.is_empty() {
        let hits = tokens.iter().filter(|token| low.contains(&token.to_lowercase())).count();
        return hits >= tokens.len().div_ceil(2).max(1);
    }
    let mut terms = content_terms(record_text);
    terms.sort_by(|left, right| right.len().cmp(&left.len()));
    terms.truncate(8);
    let words = content_words(&low);
    !terms.is_empty() && terms.iter().filter(|term| words.iter().any(|word| word == *term)).count() >= terms.len().div_ceil(2).max(1)
}

pub(crate) fn answer_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut seen = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if let Some((token, next)) = match_answer_token(&chars, index) {
            let token = token.trim().trim_end_matches(['.', ',', ';', ':']).to_string();
            if !token.is_empty() && !seen.iter().any(|item: &String| item.to_lowercase() == token.to_lowercase()) {
                seen.push(token);
            }
            index = next;
            continue;
        }
        index += 1;
    }
    seen
}

fn match_answer_token(chars: &[char], index: usize) -> Option<(String, usize)> {
    if chars[index] == '`' {
        let mut end = index + 1;
        while end < chars.len() && chars[end] != '`' && chars[end] != '\n' && end - index - 1 < 80 {
            end += 1;
        }
        if end < chars.len() && chars[end] == '`' && end > index + 1 {
            return Some((chars[index + 1..end].iter().collect(), end + 1));
        }
    }
    if let Some(found) = match_number(chars, index) {
        return Some(found);
    }
    if let Some(found) = match_identifier(chars, index) {
        return Some(found);
    }
    match_proper(chars, index)
}

fn is_word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn match_number(chars: &[char], index: usize) -> Option<(String, usize)> {
    if index > 0 && (is_word(chars[index - 1]) || chars[index - 1] == '.') {
        return None;
    }
    if !chars[index].is_ascii_digit() {
        return None;
    }
    let mut end = index + 1;
    while end < chars.len() && (chars[end].is_ascii_digit() || matches!(chars[end], '.' | ',' | ':' | '/' | '%' | '-')) {
        end += 1;
    }
    // Pattern: \d[\d.,:/%-]*\d%?  OR \d%?
    let mut best = None;
    if end > index + 1 {
        let mut stop = end;
        if chars[stop - 1] == '%' {
            stop -= 1;
        }
        if stop > index + 1 && chars[stop - 1].is_ascii_digit() {
            let after = if chars.get(end - 1) == Some(&'%') { end } else { stop };
            if after >= chars.len() || !is_word(chars[after]) {
                best = Some(after);
            }
        }
    }
    if best.is_none() {
        let with_pct = chars.get(index + 1) == Some(&'%');
        let after_pct = index + 2;
        if with_pct && (after_pct >= chars.len() || !is_word(chars[after_pct])) {
            best = Some(after_pct);
        } else if index + 1 >= chars.len() || !is_word(chars[index + 1]) {
            best = Some(index + 1);
        }
    }
    best.map(|after| (chars[index..after].iter().collect(), after))
}

fn match_identifier(chars: &[char], index: usize) -> Option<(String, usize)> {
    if index > 0 && is_word(chars[index - 1]) {
        return None;
    }
    // [A-Za-z][\w-]*\d[\w.-]*
    if chars[index].is_ascii_alphabetic() {
        let mut end = index + 1;
        while end < chars.len() && (is_word(chars[end]) || chars[end] == '-') {
            end += 1;
        }
        let slice = &chars[index..end];
        if slice.iter().any(|ch| ch.is_ascii_digit()) {
            let digit = slice.iter().position(|ch| ch.is_ascii_digit()).unwrap();
            let mut stop = index + digit + 1;
            while stop < chars.len() && (is_word(chars[stop]) || chars[stop] == '.' || chars[stop] == '-') {
                stop += 1;
            }
            if stop >= chars.len() || !is_word(chars[stop]) {
                return Some((chars[index..stop].iter().collect(), stop));
            }
        }
    }
    // [a-z]+[_./][\w./-]+
    if chars[index].is_ascii_lowercase() {
        let mut end = index;
        while end < chars.len() && chars[end].is_ascii_lowercase() {
            end += 1;
        }
        if end > index && end < chars.len() && matches!(chars[end], '_' | '.' | '/') {
            let mut stop = end + 1;
            let start_tail = stop;
            while stop < chars.len() && (is_word(chars[stop]) || matches!(chars[stop], '.' | '/' | '-')) {
                stop += 1;
            }
            if stop > start_tail && (stop >= chars.len() || !is_word(chars[stop])) {
                return Some((chars[index..stop].iter().collect(), stop));
            }
        }
    }
    None
}

fn match_proper(chars: &[char], index: usize) -> Option<(String, usize)> {
    if index < 2 || chars[index - 1] != ' ' || !matches!(chars[index - 2], 'a'..='z' | ',' | ';' | ':') {
        return None;
    }
    if !chars[index].is_ascii_uppercase() {
        return None;
    }
    let mut end = index + 1;
    while end < chars.len() && chars[end].is_ascii_alphabetic() {
        end += 1;
    }
    if end - index >= 3 && (end >= chars.len() || !is_word(chars[end])) {
        return Some((chars[index..end].iter().collect(), end));
    }
    None
}

fn content_terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in content_words(&text.to_lowercase()) {
        if token.len() > 4 && !out.iter().any(|item| item == &token) {
            out.push(token);
        }
    }
    out
}

fn content_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_lowercase() || (!current.is_empty() && ch.is_ascii_digit()) {
            if current.is_empty() && ch.is_ascii_digit() {
                continue;
            }
            current.push(ch);
        } else if !current.is_empty() {
            if current.len() >= 2 {
                out.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 2 {
        out.push(current);
    }
    out
}

fn session_group(fields: &[(String, FieldValue)]) -> String {
    for field in ["brain_evidence_group", "brain_provenance_episode", "brain_session_id", "brain_provenance"] {
        let values = ref_list(Vault::field(fields, field));
        let value = values.first().map(|item| clean_text(item)).unwrap_or_default();
        if value.is_empty() || value == "unknown" {
            continue;
        }
        if field == "brain_provenance" && !value.starts_with("episode://") && !value.starts_with("session://") {
            continue;
        }
        return value;
    }
    String::new()
}

fn python_text_splitlines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let boundary = matches!(ch, '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}' | '\u{2028}' | '\u{2029}');
        if !boundary {
            current.push(ch);
            continue;
        }
        if ch == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        lines.push(std::mem::take(&mut current));
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn normalised_title(title: &str) -> String {
    Regex::new(r"[a-z0-9]+").unwrap().find_iter(&title.to_lowercase()).map(|item| item.as_str()).collect::<Vec<_>>().join(" ")
}

fn distinct_entities(meta_a: &[(String, FieldValue)], body_a: &str, meta_b: &[(String, FieldValue)], body_b: &str) -> bool {
    let (ids_a, explicit_a) = entity_ids(meta_a, body_a);
    let (ids_b, explicit_b) = entity_ids(meta_b, body_b);
    if explicit_a != explicit_b && (explicit_a || explicit_b) && (ids_a.is_empty() || ids_b.is_empty()) {
        return false;
    }
    !ids_a.is_empty() && !ids_b.is_empty() && ids_a.iter().all(|item| !ids_b.iter().any(|other| other == item))
}

pub(crate) fn entity_ids(fields: &[(String, FieldValue)], body: &str) -> (Vec<String>, bool) {
    let explicit: Vec<String> = ref_list(Vault::field(fields, "brain_entity_id")).into_iter().map(|item| clean_text(&item).to_lowercase()).filter(|item| !item.is_empty()).collect();
    if !explicit.is_empty() {
        return (explicit, true);
    }
    let mut found = Vec::new();
    for pattern in [
        r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b",
        r"\b(?:\d{1,3}\.){3}\d{1,3}\b",
        r"\b[A-Z]{2,6}-\d{2,}\b",
    ] {
        let re = Regex::new(pattern).unwrap();
        for found_match in re.find_iter(body) {
            let value = found_match.as_str().to_lowercase();
            if !found.iter().any(|item| item == &value) {
                found.push(value);
            }
        }
    }
    (found, false)
}

fn contradiction_times(vault: &mut Vault) -> HashMap<String, Vec<i64>> {
    let mut result: HashMap<String, Vec<i64>> = HashMap::new();
    for (_, fields) in vault.frontmatter_dir("review") {
        let kind = clean(Vault::field(&fields, "brain_review_kind"));
        if kind != "reconsolidation" && kind != "conflict" {
            continue;
        }
        if clean(Vault::field(&fields, "brain_review_state")) == "rejected" {
            continue;
        }
        let when = parse_time(Vault::field(&fields, "brain_created_at")).or_else(|| parse_time(Vault::field(&fields, "timestamp")));
        let Some(when) = when else { continue };
        for name in ["brain_recalled_ref", "brain_version_of", "brain_conflicts"] {
            for reference in ref_list(Vault::field(&fields, name)) {
                if let Some(target) = vault.resolver.canonical_ref(&reference) {
                    let rel = vault.rel(&target);
                    let entry = result.entry(rel).or_default();
                    if !entry.contains(&when) {
                        entry.push(when);
                    }
                }
            }
        }
    }
    result
}

pub(crate) fn parse_time_text(value: &str) -> Option<i64> {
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

pub(crate) fn iso(micros: Option<i64>) -> String {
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
pub(crate) struct Usage {
    pub(crate) uses: i64,
    pub(crate) rendered: i64,
    pub(crate) useful: i64,
    pub(crate) partial: i64,
    not_useful: i64,
    supported: i64,
    pub(crate) last_used: Option<i64>,
}

pub(crate) fn usage_table(vault: &Vault) -> (HashMap<String, Usage>, usize) {
    let mut table: HashMap<String, Usage> = HashMap::new();
    let receipts = read_receipts(&vault.resolver.root);
    let access = RankAccess::new(vault);
    for receipt in &receipts {
        let legacy_owner = access.principal.is_empty() && std::env::var("MEMTHENA_STRICT_PRINCIPAL").as_deref() != Ok("1");
        let allowed = legacy_owner || matches!(receipt.principal.as_deref(), Some(p) if !p.is_empty() && p == access.principal);
        if !allowed { continue; }
        let when = receipt.recorded_at;
        let mut selected = receipt.selected.clone();
        selected.sort();
        selected.dedup();
        for reference in selected {
            if !access.record(&reference) {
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
            if access.record(&reference) {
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
    principal: Option<String>,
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
        let principal = match map_get(&fields, "principal") {
            Some(Json::String(p)) if fields.iter().filter(|(k, _)| k == "principal").count() == 1 => Some(p.clone()),
            _ => None,
        };
        rows.push(Receipt { principal, recorded_at, selected, rendered });
    }
    rows
}

fn feedback_rows(vault: &Vault) -> Vec<(String, String, Vec<String>, Option<i64>)> {
    visible_feedback(vault).into_iter().map(|fb| {
        (fb.name, clean(Vault::field(&fb.fields, "brain_usefulness")), fb.refs, parse_time(Vault::field(&fb.fields, "brain_recorded_at")))
    }).collect()
}

fn feedback_used_refs(vault: &Vault) -> HashMap<String, Vec<String>> {
    visible_feedback(vault).into_iter().filter_map(|fb| {
        let used = Vault::field(&fb.fields, "brain_used_refs")?;
        Some((fb.name.clone(), ref_list(Some(used))))
    }).collect()
}


struct RankAccess<'a> {
    root: &'a Path,
    principal: &'a str,
    owner: String,
    agent: String,
    cache: std::cell::RefCell<HashMap<String, bool>>,
}

impl<'a> RankAccess<'a> {
    fn new(vault: &'a Vault) -> Self {
        Self { root: &vault.resolver.root, principal: &vault.resolver.principal,
            owner: std::env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default(),
            agent: std::env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default(), cache: Default::default() }
    }

    fn visible(&self, reference: &str) -> bool {
        if let Some(v) = self.cache.borrow().get(reference) { return *v; }
        let result = self.check(reference).unwrap_or(false);
        self.cache.borrow_mut().insert(reference.to_string(), result);
        result
    }

    fn check(&self, reference: &str) -> Option<bool> {
        if !safe_ref(reference) { return Some(false); }
        let mut path = self.root.to_path_buf();
        for part in Path::new(reference.trim()).components() {
            path.push(part);
            if fs::symlink_metadata(&path).ok()?.file_type().is_symlink() { return Some(false); }
        }
        if !fs::symlink_metadata(&path).ok()?.is_file() { return Some(false); }
        let raw = fs::read(path).ok()?;
        let doc = frontmatter::parse_bytes(&raw).ok()?;
        for key in ["brain_sensitivity", "sensitivity"] {
            if doc.get(key).is_some_and(|v| !matches!(v, FieldValue::Text(s) if s == "internal" || s == "private")) { return Some(false); }
        }
        if doc.get("brain_owner_only").is_some_and(|v| !matches!(clean(Some(v)).to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0")) { return Some(false); }
        let caller = crate::visibility::Caller { principal: self.principal, strict: std::env::var("MEMTHENA_STRICT_PRINCIPAL").as_deref() == Ok("1"), owner: &self.owner, agent: &self.agent };
        Some(crate::visread::file_visible(&raw, &caller))
    }

    fn record(&self, reference: &str) -> bool {
        reference.starts_with("okf/") && self.visible(reference)
    }
}

struct RankFeedback {
    name: String,
    fields: Vec<(String, FieldValue)>,
    refs: Vec<String>,
}

fn visible_feedback(vault: &Vault) -> Vec<RankFeedback> {
    let access = RankAccess::new(vault);
    let mut out = Vec::new();
    for (path, fields) in vault.frontmatter_dir("feedback") {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue; };
        if !access.visible(&format!("feedback/{name}")) || clean(Vault::field(&fields, "type")) != "RetrievalFeedback" { continue; }
        let pack_ref = clean(Vault::field(&fields, "brain_pack_ref"));
        if !access.visible(&pack_ref) { continue; }
        let mut refs = pack_refs(access.root, &pack_ref, &clean(Vault::field(&fields, "brain_pack_hash_sha256")));
        refs.retain(|r| access.record(r));
        out.push(RankFeedback { name: name.to_string(), fields, refs });
    }
    out
}

fn value_rerank_cmd(args: &[String]) -> i32 {
    let mut base = Vec::new();
    let mut ranked = None;
    if args.len() % 2 != 0 { return 2; }
    for pair in args.chunks(2) {
        match pair[0].as_str() {
            "--ranked" => ranked = Some(pair[1].clone()),
            "--project-dir" | "--principal" => base.extend_from_slice(pair),
            _ => return 2,
        }
    }
    let parsed = match parse_base(&base, &[]) { Ok(p) => p, Err(c) => return c };
    let Some(ranked) = ranked else { return 2; };
    let Ok(text) = fs::read_to_string(&ranked) else { eprintln!("value-rerank: cannot read ranked candidates"); return 65; };
    let vault = Vault::new(&parsed.project, &parsed.principal);
    let threshold = |name: &str, default: usize| -> usize {
        let Ok(raw) = std::env::var(name) else { return default; };
        let raw = raw.trim();
        let (negative, digits) = match raw.as_bytes().first() {
            Some(b'-') => (true, &raw[1..]),
            Some(b'+') => (false, &raw[1..]),
            _ => (false, raw),
        };
        if !digits.split('_').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) { return default; }
        if negative { return 1; }
        digits.replace('_', "").parse::<usize>().unwrap_or(usize::MAX).max(1)
    };
    let min_samples = threshold("MEMTHENA_VRA_MIN_SAMPLES", 5);
    let min_packs = threshold("MEMTHENA_VRA_MIN_PACKS", 2);
    let weight = std::env::var("MEMTHENA_VAM_WEIGHT").ok().and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(0.20);
    let weight = if weight.is_finite() { weight.clamp(0.0, 0.50) } else { 0.0 };
    let mut counts: HashMap<String, (usize, f64, HashSet<String>)> = HashMap::new();
    for fb in visible_feedback(&vault) {
        let vote = match clean(Vault::field(&fb.fields, "brain_usefulness")).as_str() {
            "useful" => 1.0, "partial" => 0.5, "not-useful" => -1.0, _ => continue,
        };
        let used = Vault::field(&fb.fields, "brain_used_refs").map(|v| ref_list(Some(v)));
        let reference = clean(Vault::field(&fb.fields, "brain_pack_ref"));
        let hash = clean(Vault::field(&fb.fields, "brain_pack_hash_sha256")).to_lowercase();
        let pack = if !reference.is_empty() && reference != "none" {
            "ref:".to_string() + &reference.split('/').filter(|p| !p.is_empty() && *p != ".").collect::<Vec<_>>().join("/")
        } else if !hash.is_empty() && hash != "none" {
            "sha256:".to_string() + &hash
        } else {
            "feedback:".to_string() + &fb.name
        };
        for r in fb.refs {
            if used.as_ref().is_some_and(|u| !u.contains(&r)) { continue; }
            let entry = counts.entry(r).or_default();
            entry.0 += 1;
            entry.1 += vote;
            entry.2.insert(pack.clone());
        }
    }
    let access = RankAccess::new(&vault);
    let mut rows = Vec::new();
    let mut changed = false;
    for line in python_text_splitlines(&text) {
        if line.trim().is_empty() { continue; }
        let mut parts: Vec<String> = line.split('\t').map(str::to_string).collect();
        if parts.len() < 2 || !access.record(&parts[0]) { continue; }
        let base_score = parts[1].trim().parse::<f64>().unwrap_or(0.0);
        if !base_score.is_finite() { eprintln!("value-rerank: invalid candidate score"); return 65; }
        let mut mult = 1.0;
        if let Some((n, total, packs)) = counts.get(&parts[0]) {
            let signed = total / *n as f64;
            if *n >= min_samples && packs.len() >= min_packs && signed.abs() >= 0.15 {
                let conf = (((*n - min_samples + 1) as f64) / min_samples as f64).min(1.0);
                mult = (0.85f64.max((1.0 + weight * conf * signed).min(1.25)) * 10000.0).round() / 10000.0;
            }
        }
        let score = base_score * mult;
        if mult != 1.0 { changed = true; parts[1] = format!("{score:.6}"); }
        rows.push((score, parts));
    }
    if changed { rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal)); }
    for (_, parts) in rows { println!("{}", parts.join("\t")); }
    0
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

pub(crate) fn json_string(text: &str, out: &mut String) {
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

fn intentions_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut now = String::new();
    let mut task = String::new();
    let mut hints = Vec::new();
    let mut status = "open".to_string();
    let mut due_only = false;
    let mut include_wait = false;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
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
            "--task" => {
                task = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--hint-path" => {
                if let Some(value) = args.get(index + 1) {
                    hints.push(value.clone());
                }
                index += 2;
            }
            "--status" => {
                status = args.get(index + 1).cloned().unwrap_or_default();
                if !matches!(status.as_str(), "open" | "done" | "cancelled" | "all") {
                    return 2;
                }
                index += 2;
            }
            "--due-only" => {
                due_only = true;
                index += 1;
            }
            "--include-wait" => {
                include_wait = true;
                index += 1;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            _ => return 2,
        }
    }
    let Some(project) = project else {
        return 2;
    };
    let now = match now_from(&now) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let hints = hints_from(&task, &hints);
    let mut vault = Vault::new(&project, &principal);
    let mut rows = Vec::new();
    for (path, fields) in vault.frontmatter_dir("intentions") {
        if clean(Vault::field(&fields, "type")) != "Intention" {
            continue;
        }
        let status_value = {
            let value = clean(Vault::field(&fields, "brain_intention_status"));
            if value.is_empty() { "open".to_string() } else { value }
        };
        if status != "all" && status_value != status {
            continue;
        }
        let scope = ref_list(Vault::field(&fields, "brain_principal"));
        if !scope.is_empty() && (principal.is_empty() || !scope.iter().any(|item| item == &principal)) {
            continue;
        }
        let due = if status_value == "open" { intention_due(&mut vault, &fields, now, &task, &hints) } else { String::new() };
        let (decision, why) = if due.is_empty() { (String::new(), String::new()) } else { intention_assess(&mut vault, &fields, now, &task, &due) };
        if due_only && !(decision == "act" || (decision == "wait" && include_wait)) {
            continue;
        }
        let id = {
            let value = clean(Vault::field(&fields, "brain_intention_id"));
            if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
        };
        let action = {
            let value = clean(Vault::field(&fields, "brain_intention_action"));
            if value.is_empty() { clean(Vault::field(&fields, "title")) } else { value }
        };
        rows.push(IntentionRow {
            id,
            status: status_value,
            due: decision == "act",
            reason: {
                let value = if decision == "wait" { why } else { due };
                if value.is_empty() { "-".into() } else { value }
            },
            decision: if decision.is_empty() { "-".into() } else { decision },
            proposed_at: {
                let value = clean(Vault::field(&fields, "brain_last_surfaced_at"));
                if value.is_empty() { "-".into() } else { value }
            },
            trigger_kind: clean(Vault::field(&fields, "brain_trigger_kind")),
            trigger_value: clean(Vault::field(&fields, "brain_trigger_value")),
            action,
            created_at: clean(Vault::field(&fields, "brain_created_at")),
            path: format!("intentions/{}", path.file_name().and_then(|name| name.to_str()).unwrap_or("")),
        });
    }
    rows.sort_by(|a, b| (!a.due).cmp(&(!b.due)).then(a.created_at.cmp(&b.created_at)).then(a.id.cmp(&b.id)));
    if json {
        let mut out = format!("{{\"status\":\"ok\",\"now\":\"{}\",\"intentions\":[", iso(Some(now)));
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"id\":");
            json_string(&row.id, &mut out);
            out.push_str(",\"status\":");
            json_string(&row.status, &mut out);
            out.push_str(",\"due\":");
            out.push_str(if row.due { "true" } else { "false" });
            out.push_str(",\"reason\":");
            json_string(&row.reason, &mut out);
            out.push_str(",\"decision\":");
            json_string(&row.decision, &mut out);
            out.push_str(",\"proposed_at\":");
            json_string(&row.proposed_at, &mut out);
            out.push_str(",\"trigger_kind\":");
            json_string(&row.trigger_kind, &mut out);
            out.push_str(",\"trigger_value\":");
            json_string(&row.trigger_value, &mut out);
            out.push_str(",\"action\":");
            json_string(&row.action, &mut out);
            out.push_str(",\"created_at\":");
            json_string(&row.created_at, &mut out);
            out.push_str(",\"path\":");
            json_string(&row.path, &mut out);
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("id\tstatus\tdue\treason\ttrigger\taction\tpath\tdecision\tproposed_at");
    for row in rows {
        println!(
            "{}\t{}\t{}\t{}\t{}:{}\t{}\t{}\t{}\t{}",
            row.id,
            row.status,
            if row.due { "true" } else { "false" },
            row.reason,
            row.trigger_kind,
            clean_text(&row.trigger_value),
            clean_text(&row.action),
            row.path,
            row.decision,
            row.proposed_at
        );
    }
    0
}

struct IntentionRow {
    id: String,
    status: String,
    due: bool,
    reason: String,
    decision: String,
    proposed_at: String,
    trigger_kind: String,
    trigger_value: String,
    action: String,
    created_at: String,
    path: String,
}

pub(crate) fn intention_due(vault: &mut Vault, fields: &[(String, FieldValue)], now: i64, task: &str, hints: &[String]) -> String {
    if intention_quiet(fields, now) {
        return String::new();
    }
    let kind = clean(Vault::field(fields, "brain_trigger_kind"));
    let value = clean(Vault::field(fields, "brain_trigger_value"));
    if kind == "date" {
        return match parse_time_text(&value) {
            Some(when) if when <= now => format!("date-reached~{value}"),
            _ => String::new(),
        };
    }
    if kind == "path" {
        let mut globs = ref_list(Some(&FieldValue::Text(value.clone())));
        if globs.is_empty() {
            globs.push(value);
        }
        let matched = path_matches(&globs, hints);
        return if matched.is_empty() { String::new() } else { format!("path-named~{matched}") };
    }
    if kind == "keyword" {
        let words: Vec<String> = value.split(',').map(|item| item.trim().to_lowercase()).filter(|item| !item.is_empty()).collect();
        let lowered = task.to_lowercase();
        for word in &words {
            if keyword_named(&lowered, word) {
                return format!("keyword-named~{word}");
            }
        }
        let task_stems: Vec<String> = Regex::new(r"[a-z0-9]+").unwrap().find_iter(&lowered).map(|item| keyword_stem(item.as_str())).collect();
        for word in &words {
            if Regex::new(r"^[a-z0-9]+$").unwrap().is_match(word) {
                let stem = keyword_stem(word);
                if stem.len() >= 5 && task_stems.iter().any(|item| item == &stem) {
                    return format!("keyword-stem~{word}");
                }
            }
        }
        return String::new();
    }
    if kind == "state" {
        let baseline = clean(Vault::field(fields, "brain_trigger_baseline"));
        let current = state_fingerprint(vault, &value, now);
        return if !baseline.is_empty() && current != baseline { format!("state-changed~{value}") } else { String::new() };
    }
    String::new()
}

fn intention_quiet(fields: &[(String, FieldValue)], now: i64) -> bool {
    if let Some(quiet) = parse_time(Vault::field(fields, "brain_quiet_until")) {
        if quiet > now {
            return true;
        }
    }
    clean(Vault::field(fields, "brain_intention_once")).to_lowercase() == "true" && !clean(Vault::field(fields, "brain_last_fired_at")).is_empty()
}

fn intention_assess(vault: &mut Vault, fields: &[(String, FieldValue)], now: i64, task: &str, due: &str) -> (String, String) {
    let condition = clean(Vault::field(fields, "brain_intention_condition"));
    if let Some(rest) = condition.strip_prefix("after:") {
        if let Some(when) = parse_time_text(rest) {
            if when > now {
                return ("wait".into(), format!("condition after:{rest} not reached"));
            }
        }
    } else if let Some(key) = condition.strip_prefix("state:") {
        let baseline = clean(Vault::field(fields, "brain_condition_baseline"));
        if baseline.is_empty() || state_fingerprint(vault, key, now) == baseline {
            return ("wait".into(), format!("condition state:{key} unchanged"));
        }
    }
    if due.starts_with("keyword-named~") || due.starts_with("keyword-stem~") {
        let word = due.split_once('~').map(|(_, rest)| rest).unwrap_or("");
        let stem = keyword_stem(word);
        let defer = Regex::new(r"(?:not yet|don't|do not|hold off|wait(?:ing)? (?:for|on|until)|until|postpone[sd]?|defer(?:red)?|blocked|pending|later|after the|before the|skip)").unwrap();
        for clause in Regex::new(r"[.;:!?\n,]+").unwrap().split(&task.to_lowercase()) {
            let tokens: Vec<&str> = Regex::new(r"[a-z0-9]+").unwrap().find_iter(clause).map(|item| item.as_str()).collect();
            if clause.contains(word) || tokens.iter().any(|token| keyword_stem(token) == stem) {
                if let Some(found) = defer.find_iter(clause).find(|item| boundary_ok(clause, item.start(), item.end(), |ch| ch.is_ascii_lowercase())) {
                    return ("wait".into(), format!("cue says '{}'", found.as_str()));
                }
            }
        }
    }
    ("act".into(), due.to_string())
}

fn keyword_named(task: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = task[start..].find(word) {
        let at = start + offset;
        if boundary_ok(task, at, at + word.len(), |ch| ch.is_ascii_alphanumeric()) {
            return true;
        }
        start = at + 1;
        if start >= task.len() {
            break;
        }
    }
    false
}

fn keyword_stem(word: &str) -> String {
    let word = word.to_lowercase();
    for suffix in ["ations", "ation", "ments", "ment", "ings", "ing", "ers", "er", "ed", "es", "s"] {
        if word.ends_with(suffix) && word.len() - suffix.len() >= 5 {
            return word[..word.len() - suffix.len()].to_string();
        }
    }
    word
}

pub(crate) fn hints_from(query: &str, explicit: &[String]) -> Vec<String> {
    let mut hints = Vec::new();
    for item in explicit {
        let value = normalise_hint(item);
        if !value.is_empty() {
            hints.push(value);
        }
    }
    let re = Regex::new(r"((?:[A-Za-z0-9_.@-]+/)+[A-Za-z0-9_.@*-]+|[A-Za-z0-9_-]+\.(?:py|pyi|js|jsx|ts|tsx|mjs|cjs|go|rs|rb|java|kt|swift|c|h|cc|cpp|hpp|cs|php|sh|bash|zsh|md|json|yaml|yml|toml|ini|cfg|sql|html|css|scss|vue|svelte|lock|tf|gradle|xml))").unwrap();
    for caps in re.captures_iter(query) {
        let Some(found) = caps.get(1) else { continue };
        if !boundary_ok(query, found.start(), found.end(), |ch| ch.is_ascii_alphanumeric() || ch == '_') {
            continue;
        }
        let value = normalise_hint(found.as_str());
        if !value.is_empty() && !value.contains("://") && !hints.iter().any(|item| item == &value) {
            hints.push(value);
        }
    }
    hints
}

fn boundary_ok(text: &str, start: usize, end: usize, word: impl Fn(char) -> bool) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    before.map(|ch| !word(ch)).unwrap_or(true) && after.map(|ch| !word(ch)).unwrap_or(true)
}

pub(crate) fn normalize_yaml_timestamps(raw: &[u8], fields: &mut [(String, FieldValue)]) {
    let Ok(text) = std::str::from_utf8(raw) else { return };
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return;
    }
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        let Some((key, rest)) = line.split_once(':') else { continue };
        if key.starts_with(' ') || key.starts_with('\t') || key.contains(' ') {
            continue;
        }
        let value = rest.trim();
        if value.starts_with('"') || value.starts_with('\'') || value.starts_with('[') || value.starts_with('{') {
            continue;
        }
        let Some(iso) = yaml_timestamp_iso(value) else { continue };
        if let Some((_, field)) = fields.iter_mut().find(|(name, _)| name == key) {
            *field = FieldValue::Text(iso);
        }
    }
}

fn yaml_timestamp_iso(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' && value.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Some(value.to_string());
    }
    let re = Regex::new(r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:[Tt]|[ \t]+)([0-9]{1,2}):([0-9]{2}):([0-9]{2})(\.[0-9]*)?(?:[ \t]*(Z|[-+][0-9]{1,2}(?::[0-9]{2})?))?$").ok()?;
    let caps = re.captures(value)?;
    let year: i32 = caps.get(1)?.as_str().parse().ok()?;
    let month: u32 = caps.get(2)?.as_str().parse().ok()?;
    let day: u32 = caps.get(3)?.as_str().parse().ok()?;
    let hour: u32 = caps.get(4)?.as_str().parse().ok()?;
    let minute: u32 = caps.get(5)?.as_str().parse().ok()?;
    let second: u32 = caps.get(6)?.as_str().parse().ok()?;
    let frac = caps.get(7).map(|item| item.as_str()).unwrap_or("");
    let zone = caps.get(8).map(|item| item.as_str());
    let mut out = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    if !frac.is_empty() {
        let mut digits = frac.trim_start_matches('.').to_string();
        while digits.len() < 6 {
            digits.push('0');
        }
        digits.truncate(6);
        if digits != "000000" {
            out.push('.');
            out.push_str(&digits);
        }
    }
    if let Some(zone) = zone {
        if zone == "Z" || zone == "z" {
            out.push_str("+00:00");
        } else {
            let sign = &zone[..1];
            let rest = &zone[1..];
            let (hh, mm) = if let Some((hh, mm)) = rest.split_once(':') {
                (hh, mm)
            } else {
                (rest, "00")
            };
            let hh: u32 = hh.parse().ok()?;
            let mm: u32 = mm.parse().ok()?;
            out.push_str(&format!("{sign}{hh:02}:{mm:02}"));
        }
    }
    Some(out)
}

fn normalise_hint(hint: &str) -> String {
    let mut text = hint.trim().trim_matches(|ch| "`'\"()[]{}<>,;:".contains(ch)).to_string();
    while let Some(rest) = text.strip_prefix("./") {
        text = rest.to_string();
    }
    text.trim_end_matches('/').to_string()
}

fn path_matches(globs: &[String], hints: &[String]) -> String {
    for pattern in globs {
        if pattern.trim().is_empty() {
            continue;
        }
        let regex = glob_regex(pattern);
        for hint in hints {
            for suffix in path_suffixes(hint) {
                if regex.as_ref().map(|re| re.is_match(&suffix)).unwrap_or(false) || fnmatchcase(&suffix, pattern) {
                    return format!("{pattern}~{hint}");
                }
            }
        }
    }
    String::new()
}

fn glob_regex(pattern: &str) -> Option<Regex> {
    let mut pattern = pattern.trim().to_string();
    while let Some(rest) = pattern.strip_prefix("./") {
        pattern = rest.to_string();
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut result = String::from("^");
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '*' {
            if chars.get(index..index + 3) == Some(&['*', '*', '/'][..]) {
                result.push_str("(?:.*/)?");
                index += 3;
                continue;
            }
            if chars.get(index..index + 2) == Some(&['*', '*'][..]) {
                result.push_str(".*");
                index += 2;
                continue;
            }
            result.push_str("[^/]*");
        } else if ch == '?' {
            result.push_str("[^/]");
        } else {
            result.push_str(&regex::escape(&ch.to_string()));
        }
        index += 1;
    }
    result.push('$');
    Regex::new(&result).ok()
}

fn path_suffixes(hint: &str) -> Vec<String> {
    let parts: Vec<&str> = hint.split('/').filter(|part| !part.is_empty() && *part != "/").collect();
    (0..parts.len()).map(|index| parts[index..].join("/")).collect()
}

fn fnmatchcase(name: &str, pattern: &str) -> bool {
    fnmatch_inner(name.as_bytes(), pattern.as_bytes())
}

fn fnmatch_inner(name: &[u8], pattern: &[u8]) -> bool {
    if pattern.is_empty() {
        return name.is_empty();
    }
    match pattern[0] {
        b'*' => {
            let mut rest = 1;
            while rest < pattern.len() && pattern[rest] == b'*' {
                rest += 1;
            }
            if rest == pattern.len() {
                return true;
            }
            for index in 0..=name.len() {
                if fnmatch_inner(&name[index..], &pattern[rest..]) {
                    return true;
                }
            }
            false
        }
        b'?' => !name.is_empty() && fnmatch_inner(&name[1..], &pattern[1..]),
        b'[' => {
            if name.is_empty() {
                return false;
            }
            let Some(end) = pattern.iter().skip(1).position(|byte| *byte == b']') else {
                return name[0] == b'[' && fnmatch_inner(&name[1..], &pattern[1..]);
            };
            let class = &pattern[1..1 + end];
            let matched = class_match(name[0], class);
            matched && fnmatch_inner(&name[1..], &pattern[2 + end..])
        }
        other => !name.is_empty() && name[0] == other && fnmatch_inner(&name[1..], &pattern[1..]),
    }
}

fn class_match(byte: u8, class: &[u8]) -> bool {
    let (negate, class) = if class.first() == Some(&b'!') { (true, &class[1..]) } else { (false, class) };
    let mut matched = false;
    let mut index = 0;
    while index < class.len() {
        if index + 2 < class.len() && class[index + 1] == b'-' {
            if byte >= class[index] && byte <= class[index + 2] {
                matched = true;
            }
            index += 3;
        } else {
            if byte == class[index] {
                matched = true;
            }
            index += 1;
        }
    }
    matched != negate
}

fn eval_fairness_cmd(args: &[String]) -> i32 {
    let mut cases = None;
    let mut stage = None;
    let mut strategies = None;
    let mut out = None;
    let mut threshold = 0.5f64;
    let mut filtered = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let take = |slot: &mut Option<String>, index: &mut usize| -> bool {
            let Some(value) = args.get(*index + 1) else {
                return false;
            };
            *slot = Some(value.clone());
            *index += 2;
            true
        };
        match arg {
            "--cases" => {
                if !take(&mut cases, &mut index) {
                    return 2;
                }
            }
            "--stage" => {
                if !take(&mut stage, &mut index) {
                    return 2;
                }
            }
            "--strategies" => {
                if !take(&mut strategies, &mut index) {
                    return 2;
                }
            }
            "--out" => {
                if !take(&mut out, &mut index) {
                    return 2;
                }
            }
            "--duplicate-threshold" => {
                let Some(value) = args.get(index + 1) else {
                    return 2;
                };
                let Ok(parsed) = value.parse::<f64>() else {
                    return 2;
                };
                threshold = parsed;
                index += 2;
            }
            _ => {
                if let Some(value) = arg.strip_prefix("--cases=") {
                    cases = Some(value.to_string());
                    index += 1;
                } else if let Some(value) = arg.strip_prefix("--stage=") {
                    stage = Some(value.to_string());
                    index += 1;
                } else if let Some(value) = arg.strip_prefix("--strategies=") {
                    strategies = Some(value.to_string());
                    index += 1;
                } else if let Some(value) = arg.strip_prefix("--out=") {
                    out = Some(value.to_string());
                    index += 1;
                } else if let Some(value) = arg.strip_prefix("--duplicate-threshold=") {
                    let Ok(parsed) = value.parse::<f64>() else {
                        return 2;
                    };
                    threshold = parsed;
                    index += 1;
                } else {
                    filtered.push(args[index].clone());
                    index += 1;
                }
            }
        }
    }
    let parsed = match parse_base(&filtered, &[]) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let (Some(cases), Some(stage), Some(strategies), Some(out)) = (cases, stage, strategies, out) else {
        return 2;
    };
    let Ok(case_text) = fs::read_to_string(&cases) else {
        return 1;
    };
    let mut vault = Vault::new(&parsed.project, &parsed.principal);
    let files = vault.semantic_files();
    let mut groups = HashMap::new();
    let mut words = HashMap::new();
    let mut titles = HashMap::new();
    let mut by_group: HashMap<String, Vec<String>> = HashMap::new();
    for path in &files {
        let rel = vault.rel(path);
        let group = source_group(&mut vault, path);
        by_group.entry(group.clone()).or_default().push(rel.clone());
        let body = vault.body(path);
        let stripped = strip_leading_heading(&body).to_lowercase();
        let tokens = token_words(&stripped);
        words.insert(rel.clone(), shingles(&tokens));
        titles.insert(rel.clone(), normalised_title(&vault.title(path)));
        groups.insert(rel, group);
    }
    let strategies: Vec<String> = strategies.split(',').filter(|item| !item.is_empty()).map(str::to_string).collect();
    let mut rows: Vec<(String, String, String, String, String, String, String)> = Vec::new();
    for line in python_text_splitlines(&case_text) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 3 || cols[0].is_empty() || cols[0] == "case_id" {
            continue;
        }
        let case_id = cols[0].to_string();
        let expected: Vec<String> = cols[2].split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_string).collect();
        let mut case_groups: Vec<String> = expected.iter().map(|rel| groups.get(rel).cloned().unwrap_or_else(|| format!("self:{rel}"))).collect();
        case_groups.sort();
        case_groups.dedup();
        let mut folds = HashSet::new();
        for group in &case_groups {
            let digest = Sha256::digest(group.as_bytes());
            let prefix = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
            folds.insert(if prefix % 2 == 0 { "dev" } else { "test" });
        }
        let fold = if folds.len() == 1 { folds.into_iter().next().unwrap_or("mixed").to_string() } else { "mixed".to_string() };
        let mut leaks = 0i64;
        for rel in &expected {
            let group = groups.get(rel).cloned().unwrap_or_default();
            for other in by_group.get(&group).into_iter().flatten() {
                if expected.iter().any(|item| item == other) {
                    continue;
                }
                let empty = HashSet::new();
                let left = words.get(rel).unwrap_or(&empty);
                let right = words.get(other).unwrap_or(&empty);
                let union = left.union(right).count();
                let same_title = titles.get(rel).map(|title| !title.is_empty() && titles.get(other) == Some(title)).unwrap_or(false);
                let overlap = union > 0 && (left.intersection(right).count() as f64) / (union as f64) >= threshold;
                if same_title || overlap {
                    leaks += 1;
                }
            }
        }
        for strategy in &strategies {
            let search = Path::new(&stage).join(format!("{case_id}.{strategy}.search"));
            let ranked = Path::new(&stage).join(format!("{case_id}.{strategy}.ranked"));
            let order = if ranked.is_file() {
                fs::read_to_string(&ranked).ok().map(|text| python_text_splitlines(&text).into_iter().filter(|row| !row.is_empty()).map(|row| row.split('\t').next().unwrap_or("").to_string()).collect::<Vec<_>>()).unwrap_or_default()
            } else {
                Vec::new()
            };
            let gold_rank = order.iter().position(|rel| expected.iter().any(|item| item == rel)).map(|index| index + 1).unwrap_or(0);
            let mut margin = "-".to_string();
            if search.is_file() {
                if let Ok(text) = fs::read_to_string(&search) {
                    let mut scored = Vec::new();
                    for row in python_text_splitlines(&text).into_iter().skip(1) {
                        let parts: Vec<&str> = row.split('\t').collect();
                        if parts.len() < 2 {
                            continue;
                        }
                        if let Ok(score) = parts[1].parse::<f64>() {
                            scored.push((parts[0].to_string(), score));
                        }
                    }
                    if let Some((_, top)) = scored.first() {
                        let top = *top;
                        if top > 0.0 {
                            if expected.iter().any(|item| item == &scored[0].0) {
                                let next = scored.iter().skip(1).find(|(rel, _)| !expected.iter().any(|item| item == rel)).map(|(_, score)| *score).unwrap_or(0.0);
                                margin = format!("{:.4}", (top - next) / top);
                            } else {
                                let gold = scored.iter().find(|(rel, _)| expected.iter().any(|item| item == rel)).map(|(_, score)| *score).unwrap_or(0.0);
                                margin = format!("{:.4}", (gold - top) / top);
                            }
                        }
                    }
                }
            }
            rows.push((case_id.clone(), strategy.clone(), fold.clone(), if leaks > 0 { "leaky".into() } else { "clean".into() }, leaks.to_string(), gold_rank.to_string(), margin));
        }
    }
    let mut written = String::from("case_id\tstrategy\tfold\tleak\tnear_duplicates\tgold_rank\tmargin\n");
    for row in &rows {
        written.push_str(&format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\n", row.0, row.1, row.2, row.3, row.4, row.5, row.6));
    }
    if fs::write(&out, written).is_err() {
        return 1;
    }
    println!("strategy\tcases\tleak_free_cases\thits\tleak_free_hits\tdev_hits\ttest_hits\tmargin_median\tleak_free_margin_median\tcorpus_records");
    for strategy in &strategies {
        let sub: Vec<_> = rows.iter().filter(|row| row.1 == *strategy).collect();
        let clean_rows: Vec<_> = sub.iter().copied().filter(|row| row.3 == "clean").collect();
        let hits = |items: &[&(String, String, String, String, String, String, String)]| items.iter().filter(|row| row.5 != "0").count();
        let dev: Vec<_> = clean_rows.iter().copied().filter(|row| row.2 == "dev").collect();
        let test: Vec<_> = clean_rows.iter().copied().filter(|row| row.2 == "test").collect();
        let med = median_margin(sub.iter().copied().filter(|row| row.6 != "-").filter_map(|row| row.6.parse().ok()).collect());
        let clean_med = median_margin(clean_rows.iter().copied().filter(|row| row.6 != "-").filter_map(|row| row.6.parse().ok()).collect());
        println!(
            "{strategy}\t{}\t{}\t{}\t{}\t{}/{}\t{}/{}\t{}\t{}\t{}",
            sub.len(),
            clean_rows.len(),
            hits(&sub),
            hits(&clean_rows),
            hits(&dev),
            dev.len(),
            hits(&test),
            test.len(),
            format_margin(med),
            format_margin(clean_med),
            files.len()
        );
    }
    0
}

fn source_group(vault: &mut Vault, path: &Path) -> String {
    let fields = vault.meta(path).to_vec();
    for field in ["brain_evidence_group", "brain_provenance_episode", "brain_source_ref", "brain_source_hash_sha256", "brain_derived_from"] {
        let values = ref_list(Vault::field(&fields, field));
        if let Some(first) = values.first() {
            return format!("{}:{}", field.strip_prefix("brain_").unwrap_or(field), clean_text(first));
        }
    }
    if let Some(FieldValue::List(items)) = Vault::field(&fields, "sources") {
        for item in items {
            let name = match item {
                FieldValue::Map(map) => {
                    let get = |key: &str| map.iter().find(|(found, _)| found == key).map(|(_, value)| value);
                    let resource = clean(get("resource"));
                    if !resource.is_empty() {
                        resource
                    } else {
                        let reference = clean(get("ref"));
                        if !reference.is_empty() { reference } else { clean(get("url")) }
                    }
                }
                other => clean(Some(other)),
            };
            if !name.is_empty() {
                return format!("source:{name}");
            }
        }
    }
    format!("self:{}", vault.rel(path))
}

fn strip_leading_heading(body: &str) -> String {
    let re = Regex::new(r"(?s)\A\s*# [^\n]*\n").unwrap();
    re.replace(body, "").into_owned()
}

pub(crate) fn token_words(text: &str) -> Vec<String> {
    Regex::new(r"[a-z0-9]+").unwrap().find_iter(text).map(|item| item.as_str().to_string()).collect()
}

pub(crate) fn shingles(words: &[String]) -> HashSet<String> {
    if words.len() < 3 {
        if words.is_empty() {
            HashSet::new()
        } else {
            HashSet::from([words.join(" ")])
        }
    } else {
        (0..=words.len() - 3).map(|index| words[index..index + 3].join(" ")).collect()
    }
}

fn median_margin(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some((values[mid - 1] + values[mid]) / 2.0)
    }
}

fn format_margin(value: Option<f64>) -> String {
    match value {
        None => "-".to_string(),
        Some(value) => format!("{value:.4}"),
    }
}

fn audit_replay_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut max_events = 0i64;
    let mut index_root = String::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--project-dir" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                project = Some(value.clone());
                index += 2;
            }
            "--max-events" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i64>() else { return 2; };
                max_events = parsed;
                index += 2;
            }
            "--index-root" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                index_root = value.clone();
                index += 2;
            }
            "--no-cache" => index += 1,
            _ => {
                if let Some(value) = arg.strip_prefix("--project-dir=") {
                    project = Some(value.to_string());
                    index += 1;
                } else if let Some(value) = arg.strip_prefix("--max-events=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    max_events = parsed;
                    index += 1;
                } else if let Some(value) = arg.strip_prefix("--index-root=") {
                    index_root = value.to_string();
                    index += 1;
                } else {
                    return 2;
                }
            }
        }
    }
    let Some(project) = project else { return 2; };
    let project_path = PathBuf::from(&project);
    let audit = project_path.join("audit.v2.tsv");
    if !audit.is_file() {
        println!("summary\tevents=0\trecords=0\tmismatches=0\tnotes=0\taudit=missing");
        return 0;
    }
    let Ok(raw_audit) = fs::read(&audit) else { return 1; };
    let mut lines: Vec<&[u8]> = raw_audit.split(|byte| *byte == b'\n').collect();
    if raw_audit.ends_with(b"\n") {
        lines.pop();
    }
    let mut lines = lines.into_iter();
    let _ = lines.next();
    let mut life: HashMap<String, (String, i64)> = HashMap::new();
    let mut stale: HashMap<String, (String, i64)> = HashMap::new();
    let mut sweep_admitted = HashSet::new();
    let mut index_events: HashMap<String, i64> = HashMap::new();
    let mut events = 0i64;
    let mut truncated = false;
    let mut seq = 0i64;
    for line in lines {
        seq += 1;
        if max_events > 0 && seq > max_events {
            truncated = true;
            break;
        }
        let mut end = line.len();
        while end > 0 && (line[end - 1] == b'\r' || line[end - 1] == b'\n') {
            end -= 1;
        }
        let text = String::from_utf8_lossy(&line[..end]);
        let parts: Vec<&str> = text.split('\t').collect();
        if parts.len() < 11 {
            continue;
        }
        events = seq;
        let action = parts[2];
        let object_id = parts[4];
        let new_state = parts[6];
        let details = parts[8];
        if !audit_object_id(object_id) && action != "index-build" {
            continue;
        }
        if matches!(action, "review-promote" | "migration-promote-context-architecture" | "topic-add") {
            life.insert(object_id.to_string(), ("admitted".into(), seq));
        } else if action == "review-sweep" && new_state == "approved" && details.contains("tier=AUTO") {
            life.insert(object_id.to_string(), ("admitted".into(), seq));
            sweep_admitted.insert(object_id.to_string());
        } else if action == "review-sweep-undo" && sweep_admitted.contains(object_id) && life.get(object_id).map(|item| item.0.as_str()) == Some("admitted") {
            life.insert(object_id.to_string(), ("retracted".into(), seq));
        } else if action == "retract" {
            life.insert(object_id.to_string(), ("retracted".into(), seq));
        } else if action == "stability-apply" {
            stale.insert(object_id.to_string(), (new_state.to_string(), seq));
        } else if action == "index-build" {
            if let Some(name) = object_id.strip_prefix("indexes/") {
                index_events.insert(name.to_string(), seq);
            }
        }
    }
    if truncated {
        println!("summary\tevents={events}\trecords=0\tmismatches=0\tnotes=0\ttruncated=yes");
        return 0;
    }
    let mut generation = String::new();
    let mut index_dir: Option<PathBuf> = None;
    if !index_root.is_empty() {
        let root = PathBuf::from(&index_root);
        generation = if root.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()) == Some("generations") {
            root.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string()
        } else {
            String::new()
        };
        index_dir = Some(root);
    } else if let Ok(text) = fs::read_to_string(project_path.join("indexes").join("current")) {
        generation = text.lines().next().unwrap_or("").trim().to_string();
        let candidate = project_path.join("indexes").join("generations").join(&generation);
        if generation.is_empty() || generation == "." || generation == ".." || generation.contains("..") || !generation.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')) || !candidate.is_dir() {
            generation.clear();
        } else {
            index_dir = Some(candidate);
        }
    }
    if generation.is_empty() || index_dir.as_ref().map(|path| !path.is_dir()).unwrap_or(true) {
        generation.clear();
    }
    let mut index_seq = if generation.is_empty() { 0 } else { *index_events.get(&generation).unwrap_or(&0) };
    if !generation.is_empty() {
        if let Some(root) = index_dir.as_ref() {
            if let Ok(recorded) = fs::read_to_string(root.join("audit-seq")) {
                let recorded = recorded.trim();
                if !recorded.is_empty() && recorded.chars().all(|ch| ch.is_ascii_digit()) {
                    if let Ok(parsed) = recorded.parse::<i64>() {
                        index_seq = parsed;
                    }
                }
            }
        }
    }
    let mut index_rows: Option<HashMap<String, Vec<String>>> = None;
    if !generation.is_empty() {
        if let Some(root) = index_dir.as_ref() {
            match fs::read(root.join("documents.tsv")) {
                Ok(raw) => {
                    let text = String::from_utf8_lossy(&raw);
                    let mut rows = HashMap::new();
                    let mut doc_lines: Vec<&str> = text.split('\n').collect();
                    if text.ends_with('\n') {
                        doc_lines.pop();
                    }
                    for line in doc_lines.into_iter().skip(1) {
                        let line = line.trim_end_matches('\n');
                        let fields: Vec<String> = line.split('\t').map(str::to_string).collect();
                        if fields.first().map(|item| !item.is_empty()).unwrap_or(false) {
                            rows.insert(fields[0].clone(), fields);
                        }
                    }
                    index_rows = Some(rows);
                }
                Err(_) => index_rows = None,
            }
        }
    }
    let retracted = retraction_names(&project_path);
    let mut findings = Vec::new();
    let mut notes = Vec::new();
    let mut checked = 0i64;
    let mut ids: Vec<String> = life.keys().chain(stale.keys()).cloned().collect();
    ids.sort();
    ids.dedup();
    let mut unsure = false;
    for object_id in ids {
        let located = audit_canonical(&project_path, &object_id);
        let expected_life = life.get(&object_id).cloned();
        let Some((rel, path)) = located else {
            if expected_life.as_ref().map(|item| item.0.as_str()) == Some("admitted") {
                findings.push(("mismatch", "missing", object_id, "admitted".into(), "no-canonical-file".into()));
            }
            continue;
        };
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(_) => {
                findings.push(("mismatch", "unreadable", rel, "readable".into(), "error".into()));
                continue;
            }
        };
        checked += 1;
        let sha = hex_sha(&raw);
        let is_retracted = retracted.contains(&object_id.to_lowercase());
        let effective = match plain_effective(&raw, &path, &retracted) {
            Ok(value) => value,
            Err(()) => {
                unsure = true;
                break;
            }
        };
        let state = match awk_field_plain(&raw, b"brain_review_state", b"review_state") {
            Ok(value) => {
                let text = String::from_utf8_lossy(&value).into_owned();
                if text.is_empty() { "none".into() } else { text }
            }
            Err(()) => {
                unsure = true;
                break;
            }
        };
        let status = match awk_field_plain(&raw, b"status", b"") {
            Ok(value) => {
                let text = String::from_utf8_lossy(&value).into_owned();
                if text.is_empty() { "stable".into() } else { text }
            }
            Err(()) => {
                unsure = true;
                break;
            }
        };
        if let Some((verdict, seq)) = expected_life {
            if verdict == "retracted" {
                if !is_retracted {
                    findings.push(("mismatch", "lifecycle", rel.clone(), "retracted".into(), "no-retraction-file".into()));
                }
                if effective {
                    findings.push(("mismatch", "admission", rel.clone(), "not-admitted".into(), format!("admitted(state={state},status={status})")));
                }
            } else if is_retracted {
                notes.push(("note", "unaudited-retraction", rel.clone(), "admitted".into(), "retraction-file".into()));
            } else if (state != "approved" && state != "none") || status == "deprecated" {
                findings.push(("mismatch", "lifecycle", rel.clone(), "approved".into(), format!("state={state},status={status}")));
            }
            if let Some(rows) = index_rows.as_ref() {
                if seq > index_seq {
                    notes.push(("note", "index-behind", rel.clone(), format!("event={seq}"), format!("index-build={}", if index_seq == 0 { "none".into() } else { index_seq.to_string() })));
                } else if verdict == "retracted" && rows.contains_key(&rel) {
                    findings.push(("mismatch", "index", rel.clone(), "not-indexed".into(), "indexed".into()));
                } else if verdict == "admitted" && effective && !rows.contains_key(&rel) {
                    findings.push(("mismatch", "index", rel.clone(), "indexed".into(), "not-indexed".into()));
                } else if verdict == "admitted" {
                    if let Some(fields) = rows.get(&rel) {
                        let want = if state == "none" { "" } else { state.as_str() };
                        if fields.len() > 4 && fields[1] == sha && fields[4] != want {
                            findings.push(("mismatch", "index", rel.clone(), format!("state={state}"), format!("state={}", if fields[4].is_empty() { "none" } else { fields[4].as_str() })));
                        }
                    }
                }
            }
        }
        if let Some((wanted, seq)) = stale.get(&object_id) {
            let found = match awk_field_plain(&raw, b"stale_after", b"") {
                Ok(value) => {
                    let text = String::from_utf8_lossy(&value).into_owned();
                    let trimmed = text.trim_matches(|ch| ch == '"' || ch == '\'').to_string();
                    if trimmed.is_empty() { "none".into() } else { trimmed }
                }
                Err(()) => {
                    unsure = true;
                    break;
                }
            };
            if found != *wanted {
                findings.push(("mismatch", "validity", rel.clone(), format!("stale_after={wanted}"), format!("stale_after={found}")));
            } else if let Some(rows) = index_rows.as_ref() {
                if *seq <= index_seq {
                    if let Some(fields) = rows.get(&rel) {
                        if fields.len() > 12 && fields[1] == sha {
                            let indexed = fields[12].trim_matches(|ch| ch == '"' || ch == '\'').to_string();
                            let indexed = if indexed.is_empty() { "none".to_string() } else { indexed };
                            if indexed != *wanted {
                                findings.push(("mismatch", "index", rel, format!("stale_after={wanted}"), format!("stale_after={indexed}")));
                            }
                        }
                    }
                }
            }
        }
    }
    if unsure {
        println!("note\tunavailable\t-\t-\t_Unsure");
    }
    for row in findings.iter().chain(notes.iter()) {
        println!("{}", [row.0, row.1, row.2.as_str(), row.3.as_str(), row.4.as_str()].iter().map(|value| value.replace('\t', " ").replace('\n', " ")).collect::<Vec<_>>().join("\t"));
    }
    println!("summary\tevents={events}\trecords={checked}\tmismatches={}\tnotes={}\ttruncated=no", findings.len(), notes.len());
    0
}

fn audit_object_id(value: &str) -> bool {
    let len = value.chars().count();
    (1..=200).contains(&len) && value.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '@' | '-'))
}

fn audit_canonical(project: &Path, object_id: &str) -> Option<(String, PathBuf)> {
    for folder in ["claims", "procedures", "references", "topics"] {
        let path = project.join("okf").join(folder).join(format!("{object_id}.md"));
        if path.is_file() && !path.is_symlink() {
            return Some((format!("okf/{folder}/{object_id}.md"), path));
        }
    }
    None
}

fn retraction_names(project: &Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let directory = project.join("okf").join("retractions");
    let Ok(entries) = fs::read_dir(&directory) else {
        return names;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue; };
        if name.ends_with(".md") && entry.path().is_file() {
            names.insert(name[..name.len() - 3].to_lowercase());
        }
    }
    names
}

fn awk_field_plain(raw: &[u8], key: &[u8], aliases: &[u8]) -> Result<Vec<u8>, ()> {
    let mut lines: Vec<&[u8]> = raw.split(|byte| *byte == b'\n').collect();
    if raw.ends_with(b"\n") {
        lines.pop();
    }
    if lines.first().copied() != Some(b"---".as_slice()) {
        return Ok(Vec::new());
    }
    let mut wanted = vec![b','];
    wanted.extend_from_slice(key);
    wanted.push(b',');
    wanted.extend_from_slice(aliases);
    wanted.push(b',');
    for line in lines.into_iter().skip(1) {
        if line == b"---" {
            break;
        }
        if line.contains(&0) {
            return Err(());
        }
        let field = line.split(|byte| *byte == b':').next().unwrap_or(line);
        let mut needle = vec![b','];
        needle.extend_from_slice(field);
        needle.push(b',');
        if !contains_bytes(&wanted, &needle) {
            continue;
        }
        let value = if let Some(colon) = line.iter().position(|byte| *byte == b':') { &line[colon + 1..] } else { line };
        let mut value = trim_awk(value);
        if value.starts_with(b"\"") {
            value = &value[1..];
        }
        if value.ends_with(b"\"") {
            value = &value[..value.len() - 1];
        }
        if !value.is_empty() && (value[0] >= 0x80 || value[value.len() - 1] >= 0x80) {
            return Err(());
        }
        return Ok(value.to_vec());
    }
    Ok(Vec::new())
}

fn plain_effective(raw: &[u8], path: &Path, retracted: &HashSet<String>) -> Result<bool, ()> {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
    let id = name.strip_suffix(".md").unwrap_or(name);
    if retracted.contains(&id.to_lowercase()) {
        return Ok(false);
    }
    let state = awk_field_plain(raw, b"brain_review_state", b"review_state")?;
    let status = String::from_utf8_lossy(&awk_field_plain(raw, b"status", b"")?).trim().to_ascii_lowercase();
    if status == "deprecated" {
        return Ok(false);
    }
    if !status.is_empty() && status != "draft" && status != "stable" {
        return Ok(false);
    }
    if !state.is_empty() {
        if state != b"approved" {
            return Ok(false);
        }
    } else if (if status.is_empty() { "stable" } else { status.as_str() }) != "stable" {
        return Ok(false);
    }
    let sensitivity = awk_field_plain(raw, b"brain_sensitivity", b"sensitivity")?;
    let sensitivity = if sensitivity.is_empty() { b"internal".as_slice() } else { sensitivity.as_slice() };
    Ok(sensitivity != b"restricted")
}

fn trim_awk(value: &[u8]) -> &[u8] {
    let space = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = value.iter().position(|byte| !space(*byte)).unwrap_or(value.len());
    let end = value.iter().rposition(|byte| !space(*byte)).map(|index| index + 1).unwrap_or(start);
    &value[start..end]
}

fn contains_bytes(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|window| window == needle)
}

#[derive(Clone)]
pub(crate) struct Notice {
    pub(crate) kind: String,
    pub(crate) date: String,
    pub(crate) reference: String,
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) replaces: String,
}

fn notices_cmd(args: &[String]) -> i32 {
    let mut task = String::new();
    let mut limit = 6i64;
    let mut filtered = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--task" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                task = value.clone();
                index += 2;
            }
            "--limit" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i64>() else { return 2; };
                limit = parsed;
                index += 2;
            }
            other => {
                if let Some(value) = other.strip_prefix("--task=") {
                    task = value.to_string();
                    index += 1;
                } else if let Some(value) = other.strip_prefix("--limit=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    limit = parsed;
                    index += 1;
                } else {
                    filtered.push(args[index].clone());
                    index += 1;
                }
            }
        }
    }
    let parsed = match parse_base(&filtered, &["--json"]) {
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
    let items = lifecycle_notices(&mut vault, now, &task, limit);
    if parsed.flags.iter().any(|flag| flag == "--json") {
        let mut out = format!("{{\"status\":\"ok\",\"now\":\"{}\",\"notices\":[", iso(Some(now)));
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"kind\":");
            json_string(&item.kind, &mut out);
            out.push_str(",\"date\":");
            json_string(&item.date, &mut out);
            out.push_str(",\"ref\":");
            json_string(&item.reference, &mut out);
            out.push_str(",\"title\":");
            json_string(&item.title, &mut out);
            out.push_str(",\"text\":");
            json_string(&item.text, &mut out);
            out.push_str(",\"replaces\":");
            json_string(&item.replaces, &mut out);
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    for item in &items {
        println!("{}", one_line(&notice_line(item)));
    }
    0
}

pub(crate) fn lifecycle_notices(vault: &mut Vault, now: i64, task: &str, limit: i64) -> Vec<Notice> {
    let mut notices = Vec::new();
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, false) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        let mut targets = Vec::new();
        for reference in ref_list(Vault::field(&fields, "brain_supersedes")) {
            let Some(target) = vault.resolver.canonical_ref(&reference) else { continue; };
            if target == path || !vault.resolver.visible(&target, true) {
                continue;
            }
            targets.push(target);
        }
        if targets.is_empty() {
            continue;
        }
        let when = parse_time(Vault::field(&fields, "brain_observed_at")).or_else(|| record_created(&fields));
        if when.map(|value| value > now).unwrap_or(false) {
            continue;
        }
        let mut replaced = Vec::new();
        for target in &targets {
            let target_fields = vault.meta(target).to_vec();
            let observed = parse_time(Vault::field(&target_fields, "brain_observed_at")).or_else(|| record_created(&target_fields));
            let mut label = vault.title(target);
            if let Some(observed) = observed {
                label.push_str(&format!(" ({})", &iso(Some(observed))[..10]));
            }
            replaced.push(label);
        }
        notices.push(Notice {
            kind: "correction".into(),
            date: when.map(|value| iso(Some(value))).unwrap_or_default(),
            reference: vault.rel(&path),
            title: vault.title(&path),
            text: one_line(&lead_sentences(&vault.body(&path), 280)),
            replaces: replaced.join("; "),
        });
    }
    let retraction_dir = vault.resolver.root.join("okf").join("retractions");
    if retraction_dir.is_dir() {
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(&retraction_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                    paths.push(path);
                }
            }
        }
        paths.sort_by(|left, right| vault::path_parts(left).cmp(&vault::path_parts(right)));
        for path in paths {
            let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            let Ok(raw) = fs::read(&path) else { continue; };
            let Ok(doc) = frontmatter::parse_bytes(&raw) else { continue; };
            let mut fields = doc.fields;
            normalize_yaml_timestamps(&raw, &mut fields);
            let reference = clean(Vault::field(&fields, "brain_retracts"));
            let Some(target) = (if reference.is_empty() { None } else { vault.resolver.canonical_ref(&reference) }) else { continue; };
            if !vault.resolver.visible(&target, true) {
                continue;
            }
            let generated = Vault::field(&fields, "generated");
            let when = parse_time(map_field(generated, "at"));
            if when.map(|value| value > now).unwrap_or(false) {
                continue;
            }
            notices.push(Notice {
                kind: "retraction".into(),
                date: when.map(|value| iso(Some(value))).unwrap_or_default(),
                reference: vault.rel(&target),
                title: vault.title(&target),
                text: one_line(&lead_sentences(&doc.body, 280)),
                replaces: String::new(),
            });
        }
    }
    let terms: HashSet<String> = token_words(&task.to_lowercase()).into_iter().filter(|term| term.len() > 2).map(|term| keyword_stem(&term)).collect();
    let overlap = |item: &Notice| {
        let text = format!("{} {} {}", item.title, item.text, item.replaces).to_lowercase();
        let words: HashSet<String> = token_words(&text).into_iter().map(|term| keyword_stem(&term)).collect();
        terms.intersection(&words).count()
    };
    notices.sort_by(|left, right| left.reference.cmp(&right.reference));
    notices.sort_by(|left, right| right.date.cmp(&left.date));
    notices.sort_by(|left, right| overlap(right).cmp(&overlap(left)));
    notices.truncate(limit.max(0) as usize);
    notices
}

pub(crate) fn notice_line(item: &Notice) -> String {
    let date = if item.date.is_empty() { String::new() } else { format!(" ({})", &item.date[..item.date.len().min(10)]) };
    if item.kind == "correction" {
        let mut line = format!("Correction{date} — {}: {}", item.title, item.text);
        if !item.replaces.is_empty() {
            line.push_str(&format!(" Replaces: {}.", item.replaces));
        }
        line.push_str(&format!(" [{}]", item.reference));
        line
    } else {
        format!("Retraction{date} — {} is retracted: {} [{}]", item.title, item.text, item.reference)
    }
}

pub(crate) fn one_line(text: &str) -> String {
    let mut out = String::new();
    let mut spaced = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            spaced = !out.is_empty();
            continue;
        }
        if spaced {
            out.push(' ');
            spaced = false;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn lead_sentences(body: &str, limit: usize) -> String {
    let mut lines = Vec::new();
    for line in python_text_splitlines(body) {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') || text.starts_with("```") {
            continue;
        }
        lines.push(text.trim_start_matches(|ch| "-*+ ".contains(ch)).trim().to_string());
        if lines.iter().map(|item| item.chars().count()).sum::<usize>() > limit * 2 {
            break;
        }
    }
    let text = lines.join(" ");
    let mut result = String::new();
    for sentence in split_sentences(&text) {
        let candidate = format!("{} {}", result, sentence.trim()).trim().to_string();
        if candidate.chars().count() > limit {
            break;
        }
        result = candidate;
    }
    if result.is_empty() {
        first_sentence(body, limit)
    } else {
        result
    }
}

fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let start = index;
        let mut found = None;
        let mut cursor = index;
        while cursor < chars.len() {
            if matches!(chars[cursor], '.' | '!' | '?') && cursor > start {
                let next = chars.get(cursor + 1).copied();
                if next.is_none() || next.map(|ch| ch.is_whitespace()).unwrap_or(false) {
                    found = Some(cursor + 1);
                    break;
                }
            }
            cursor += 1;
        }
        if let Some(end) = found {
            out.push(chars[start..end].iter().collect());
            index = end;
        } else if start < chars.len() {
            out.push(chars[start..].iter().collect());
            break;
        } else {
            break;
        }
    }
    out
}

pub(crate) fn first_sentence(body: &str, limit: usize) -> String {
    let mut lines = Vec::new();
    for line in python_text_splitlines(body) {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') || text.starts_with("```") {
            continue;
        }
        lines.push(text.trim_start_matches(|ch| "-*+ ".contains(ch)).trim().to_string());
        if lines.iter().map(|item| item.chars().count()).sum::<usize>() > limit {
            break;
        }
    }
    let mut text = lines.join(" ");
    if let Some(end) = first_sentence_end(&text) {
        let sentence: String = text.chars().take(end).collect();
        if sentence.chars().count() <= limit {
            text = sentence;
        }
    }
    if text.chars().count() > limit {
        let clipped: String = text.chars().take(limit.saturating_sub(1)).collect();
        text = format!("{}…", clipped.trim_end());
    }
    text
}

fn maintenance_cmd(args: &[String]) -> i32 {
    let mut source_root = String::new();
    let mut grace_days = 30i64;
    let mut idle_days = 180i64;
    let mut max_bytes = 16384i64;
    let mut threshold = 0.85f64;
    let mut filtered = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--source-root" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                source_root = value.clone();
                index += 2;
            }
            "--grace-days" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i64>() else { return 2; };
                grace_days = parsed;
                index += 2;
            }
            "--idle-days" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i64>() else { return 2; };
                idle_days = parsed;
                index += 2;
            }
            "--max-bytes" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i64>() else { return 2; };
                max_bytes = parsed;
                index += 2;
            }
            "--duplicate-threshold" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<f64>() else { return 2; };
                threshold = parsed;
                index += 2;
            }
            other => {
                if let Some(value) = other.strip_prefix("--source-root=") {
                    source_root = value.to_string();
                    index += 1;
                } else if let Some(value) = other.strip_prefix("--grace-days=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    grace_days = parsed;
                    index += 1;
                } else if let Some(value) = other.strip_prefix("--idle-days=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    idle_days = parsed;
                    index += 1;
                } else if let Some(value) = other.strip_prefix("--max-bytes=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    max_bytes = parsed;
                    index += 1;
                } else if let Some(value) = other.strip_prefix("--duplicate-threshold=") {
                    let Ok(parsed) = value.parse::<f64>() else { return 2; };
                    threshold = parsed;
                    index += 1;
                } else {
                    filtered.push(args[index].clone());
                    index += 1;
                }
            }
        }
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
    let mut rows = retention_signals(&mut vault, now, grace_days, idle_days);
    rows.extend(doctor_findings(&mut vault, now, max_bytes, threshold));
    rows.extend(anchor_finding_rows(&mut vault, now, &source_root));
    rows.extend(stability_findings(&mut vault, now));
    rows.sort();
    rows.dedup();
    for row in rows {
        println!("{}", row.iter().map(|value| clean_text(value).replace('|', "-")).collect::<Vec<_>>().join("\t"));
    }
    0
}

fn retention_signals(vault: &mut Vault, now: i64, grace_days: i64, idle_days: i64) -> Vec<[String; 6]> {
    let (table, receipt_count) = usage_table(vault);
    let used = table.values().any(|entry| entry.useful + entry.partial + entry.not_useful > 0);
    if receipt_count == 0 && !used {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let rel = vault.rel(&path);
        let entry = table.get(&rel).cloned().unwrap_or_default();
        let created = record_created(vault.meta(&path));
        let old_enough = created.map(|when| (now - when).div_euclid(86_400_000_000) >= grace_days).unwrap_or(true);
        let title = vault.title(&path);
        if entry.uses == 0 && entry.useful + entry.partial + entry.not_useful == 0 {
            if old_enough {
                rows.push(row6("retention-signal", &rel, &title, "never-used", &format!("unused-across-{receipt_count}-receipts"), "review-retention"));
            }
            continue;
        }
        if entry.not_useful >= 2 && entry.useful == 0 {
            rows.push(row6("retention-signal", &rel, &title, "mostly-not-useful", &format!("not-useful={}", entry.not_useful), "review-retention"));
        } else if let Some(last) = entry.last_used {
            if (now - last).div_euclid(86_400_000_000) >= idle_days {
                rows.push(row6("retention-signal", &rel, &title, "idle", &format!("last-used={}", iso(Some(last))), "review-retention"));
            }
        }
    }
    rows
}

fn anchor_finding_rows(vault: &mut Vault, now: i64, source_root: &str) -> Vec<[String; 6]> {
    let root = if source_root.is_empty() { None } else { Some(PathBuf::from(source_root)) };
    let git_ok = anchor_git_ok(root.as_deref());
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let anchors = ref_list(Vault::field(vault.meta(&path), "brain_code_anchors"));
        if anchors.is_empty() {
            continue;
        }
        let rel = vault.rel(&path);
        let title = vault.title(&path);
        for item in record_anchor_findings(&anchors, &rel, &title, root.as_deref(), git_ok) {
            rows.push([item.0, item.1, item.2, item.3, item.4, item.5]);
        }
    }
    rows
}

fn stability_findings(vault: &mut Vault, now: i64) -> Vec<[String; 6]> {
    let today = iso(Some(now));
    let today = &today[..10.min(today.len())];
    let mut findings = Vec::new();
    for row in stability_rows(vault, now) {
        if row.verified + row.useful + row.contradicted == 0 {
            continue;
        }
        if row.last_event == "contradicted" && (row.stale_after.is_empty() || row.suggested.as_str() < row.stale_after.as_str()) {
            findings.push(row6("spaced-review", &row.rel, &row.title, "review-sooner", &format!("contradicted~next-review={}", row.suggested), "reverify"));
        } else if row.state == "due" && (row.stale_after.is_empty() || row.stale_after.as_str() > today) {
            findings.push(row6("spaced-review", &row.rel, &row.title, "due", &format!("next-review={}~stability={}d", row.suggested, row.stability_days), "reverify"));
        }
    }
    findings
}

fn doctor_cmd(args: &[String]) -> i32 {
    let mut max_bytes = 16384i64;
    let mut threshold = 0.85f64;
    let mut filtered = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--max-bytes" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<i64>() else { return 2; };
                max_bytes = parsed;
                index += 2;
            }
            "--duplicate-threshold" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                let Ok(parsed) = value.parse::<f64>() else { return 2; };
                threshold = parsed;
                index += 2;
            }
            other => {
                if let Some(value) = other.strip_prefix("--max-bytes=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    max_bytes = parsed;
                    index += 1;
                } else if let Some(value) = other.strip_prefix("--duplicate-threshold=") {
                    let Ok(parsed) = value.parse::<f64>() else { return 2; };
                    threshold = parsed;
                    index += 1;
                } else {
                    filtered.push(args[index].clone());
                    index += 1;
                }
            }
        }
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
    println!("category\tref\ttitle\tstate\treason\trecommendation");
    let mut rows = doctor_findings(&mut vault, now, max_bytes, threshold);
    rows.sort();
    rows.dedup();
    for row in rows {
        println!("{}", row.iter().map(|value| clean_text(value)).collect::<Vec<_>>().join("\t"));
    }
    0
}

fn doctor_findings(vault: &mut Vault, now: i64, max_bytes: i64, threshold: f64) -> Vec<[String; 6]> {
    let files: Vec<PathBuf> = vault.semantic_files().into_iter().filter(|path| vault.eligible(path, now, true)).collect();
    let mut outgoing: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for path in &files {
        outgoing.insert(path.clone(), link_targets(vault, path));
    }
    let mut incoming: HashMap<PathBuf, i64> = HashMap::new();
    for targets in outgoing.values() {
        for target in targets {
            *incoming.entry(target.clone()).or_insert(0) += 1;
        }
    }
    let mut associated = HashSet::new();
    for (_, fields) in vault.frontmatter_dir("projections") {
        if clean(Vault::field(&fields, "type")) == "AssociativeProjection" && clean(Vault::field(&fields, "brain_projection_state")) == "active" {
            associated.insert(clean(Vault::field(&fields, "brain_association_a")));
            associated.insert(clean(Vault::field(&fields, "brain_association_b")));
        }
    }
    let mut findings = Vec::new();
    for path in &files {
        let fields = vault.meta(path).to_vec();
        let rel = vault.rel(path);
        let title = vault.title(path);
        let links = outgoing.get(path).map(Vec::len).unwrap_or(0);
        let inbound = *incoming.get(path).unwrap_or(&0);
        if clean(Vault::field(&fields, "type")) != "Topic" && links == 0 && inbound == 0 && !associated.contains(&rel) && clean(Vault::field(&fields, "brain_topic_id")).is_empty() && clean(Vault::field(&fields, "brain_state_key")).is_empty() {
            findings.push(row6("memory-doctor", &rel, &title, "orphan", "no-links-topic-state-key-or-association", "link-or-review"));
        }
        let size = vault.body(path).len() as i64;
        if size > max_bytes {
            findings.push(row6("memory-doctor", &rel, &title, "oversized", &format!("body-bytes={size}>{max_bytes}"), "split-or-summarise"));
        }
    }
    let mut related = HashSet::new();
    for path in &files {
        for target in outgoing.get(path).into_iter().flatten() {
            related.insert((path.clone(), target.clone()));
            related.insert((target.clone(), path.clone()));
        }
    }
    let mut by_title: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for path in &files {
        let key = normalised_title(&vault.title(path));
        if !key.is_empty() {
            by_title.entry(key).or_default().push(path.clone());
        }
    }
    let mut pairs: HashMap<(PathBuf, PathBuf), String> = HashMap::new();
    for mut group in by_title.into_values() {
        group.sort_by(|left, right| vault.rel(left).cmp(&vault.rel(right)));
        for (index, left) in group.iter().enumerate() {
            for right in group.iter().skip(index + 1) {
                if !related.contains(&(left.clone(), right.clone())) {
                    pairs.insert((left.clone(), right.clone()), "same-title".into());
                }
            }
        }
    }
    let mut shingle_sets: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    for path in &files {
        let body = vault.body(path);
        let stripped = strip_leading_heading(&body).to_lowercase();
        shingle_sets.insert(path.clone(), shingles(&token_words(&stripped)));
    }
    let mut ordered = files.clone();
    ordered.sort_by(|left, right| vault.rel(left).cmp(&vault.rel(right)));
    let mut posting: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for path in &ordered {
        if shingle_sets.get(path).map(HashSet::len).unwrap_or(0) >= 8 {
            for item in shingle_sets.get(path).into_iter().flatten() {
                posting.entry(item.clone()).or_default().push(path.clone());
            }
        }
    }
    let mut candidates = HashSet::new();
    for members in posting.values() {
        if members.len() > 50 {
            continue;
        }
        for (index, left) in members.iter().enumerate() {
            for right in members.iter().skip(index + 1) {
                if vault.rel(left) < vault.rel(right) {
                    candidates.insert((left.clone(), right.clone()));
                } else {
                    candidates.insert((right.clone(), left.clone()));
                }
            }
        }
    }
    let mut candidate_list: Vec<(PathBuf, PathBuf)> = candidates.into_iter().collect();
    candidate_list.sort_by(|left, right| vault.rel(&left.0).cmp(&vault.rel(&right.0)).then(vault.rel(&left.1).cmp(&vault.rel(&right.1))));
    for (left, right) in candidate_list {
        if related.contains(&(left.clone(), right.clone())) || pairs.contains_key(&(left.clone(), right.clone())) {
            continue;
        }
        let empty = HashSet::new();
        let a = shingle_sets.get(&left).unwrap_or(&empty);
        let b = shingle_sets.get(&right).unwrap_or(&empty);
        let union = a.union(b).count();
        if union > 0 && (a.intersection(b).count() as f64) / (union as f64) >= threshold {
            pairs.insert((left, right), format!("body-overlap={:.2}", (a.intersection(b).count() as f64) / (union as f64)));
        }
    }
    let mut pair_list: Vec<((PathBuf, PathBuf), String)> = pairs.into_iter().collect();
    pair_list.sort_by(|left, right| vault.rel(&left.0 .0).cmp(&vault.rel(&right.0 .0)).then(vault.rel(&left.0 .1).cmp(&vault.rel(&right.0 .1))));
    for ((left, right), reason) in pair_list {
        if !files.iter().any(|path| path == &left) || !files.iter().any(|path| path == &right) {
            continue;
        }
        let left_fields = vault.meta(&left).to_vec();
        let right_fields = vault.meta(&right).to_vec();
        let left_body = vault.body(&left);
        let right_body = vault.body(&right);
        let (distinct, ids) = distinct_entity_ids(&left_fields, &left_body, &right_fields, &right_body);
        if distinct {
            findings.push(row6("memory-doctor", &vault.rel(&left), &vault.title(&left), "namesake-distinct", &format!("{reason}~{} ids={ids}", vault.rel(&right)), "keep-apart"));
            continue;
        }
        findings.push(row6("memory-doctor", &vault.rel(&left), &vault.title(&left), "likely-duplicate", &format!("{reason}~{}", vault.rel(&right)), "merge-or-supersede"));
    }
    findings
}

fn row6(a: &str, b: &str, c: &str, d: &str, e: &str, f: &str) -> [String; 6] {
    [a.into(), b.into(), c.into(), d.into(), e.into(), f.into()]
}

fn link_targets(vault: &mut Vault, path: &Path) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    let fields = vault.meta(path).to_vec();
    for field in ["brain_supports", "brain_conflicts", "brain_supersedes", "brain_version_of", "brain_depends_on", "brain_derived_from"] {
        for reference in ref_list(Vault::field(&fields, field)) {
            if let Some(target) = vault.resolver.canonical_ref(&reference) {
                if target != path && !targets.iter().any(|item| item == &target) {
                    targets.push(target);
                }
            }
        }
    }
    let body = vault.body(path);
    let re = Regex::new(r"\[\[([^\]]+)\]\]|\[[^\]]+\]\(([^)\s]+)\)").unwrap();
    for found in re.captures_iter(&body) {
        let reference = found.get(1).or_else(|| found.get(2)).map(|item| item.as_str().trim()).unwrap_or("");
        if reference.is_empty() || reference.contains("://") {
            continue;
        }
        let bare = reference.split('#').next().unwrap_or(reference);
        let mut target = vault.resolver.canonical_ref(bare);
        if target.is_none() {
            for candidate in vault.resolver.files.clone() {
                if vault.title(&candidate) == reference {
                    target = Some(candidate);
                    break;
                }
            }
        }
        if let Some(target) = target {
            if target != path && !targets.iter().any(|item| item == &target) {
                targets.push(target);
            }
        }
    }
    targets
}

pub(crate) fn distinct_entity_ids(meta_a: &[(String, FieldValue)], body_a: &str, meta_b: &[(String, FieldValue)], body_b: &str) -> (bool, String) {
    let (mut ids_a, explicit_a) = entity_ids(meta_a, body_a);
    let (mut ids_b, explicit_b) = entity_ids(meta_b, body_b);
    if explicit_a != explicit_b && (explicit_a || explicit_b) && (ids_a.is_empty() || ids_b.is_empty()) {
        return (false, String::new());
    }
    if !ids_a.is_empty() && !ids_b.is_empty() && ids_a.iter().all(|item| !ids_b.iter().any(|other| other == item)) {
        ids_a.sort();
        ids_b.sort();
        let left: String = ids_a.join(",").chars().take(80).collect();
        let right: String = ids_b.join(",").chars().take(80).collect();
        return (true, format!("{left} vs {right}"));
    }
    (false, String::new())
}

fn first_sentence_end(text: &str) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    let anchored = !text.contains('\n');
    let starts: Vec<usize> = if anchored { vec![0] } else { (0..chars.len()).collect() };
    for start in starts {
        let mut cursor = start;
        while cursor < chars.len() {
            if matches!(chars[cursor], '.' | '!' | '?') && cursor > start {
                let next = chars.get(cursor + 1).copied();
                if next.is_none() || next.map(|ch| ch.is_whitespace()).unwrap_or(false) {
                    return Some(cursor + 1);
                }
            }
            cursor += 1;
        }
        if anchored {
            break;
        }
    }
    None
}
