//! Tiered review policy and backlog sweep.
//! Output is counts and opaque ids only. Secret-like files stay byte-for-byte.

use crate::frontmatter;
use crate::snapshot;
use crate::vault;
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const TIERS: [&str; 10] = [
    "CLOSE-custody",
    "CLOSE-legacy",
    "CLOSE-duplicate",
    "AUTO-cooloff",
    "AUTO-private",
    "PARK",
    "HOLD",
    "FLAG-secret",
    "FLAG-redaction",
    "WAIT",
];
const OPEN_STATES: [&str; 3] = ["proposed", "needs-validation", "draft"];
const TRUSTED: [&str; 4] = [
    "human-directive",
    "repository",
    "runtime-proof",
    "approved-canonical",
];
const HELD_REASONS: [&str; 2] = ["redacted-secret", "review-sweep-undo-redaction-kept"];
const SCAN_MAX_BYTES: u64 = 32 * 1024 * 1024;

struct Settings {
    cooloff_hours: f64,
    min_confidence: f64,
    park_days: f64,
    personal: String,
}

struct Item {
    path: PathBuf,
    id: String,
    raw: Vec<u8>,
    text: String,
    body: String,
    valid: bool,
    meta: HashMap<String, String>,
    kind: String,
    state: String,
    body_hash: String,
}

struct Project {
    dir: PathBuf,
    episodes: Option<HashMap<String, HashMap<String, String>>>,
    canonical: Option<HashSet<String>>,
}

pub fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(code) => code,
        Err(Fail::Usage(msg)) => {
            eprintln!("{msg}");
            2
        }
        Err(Fail::Exit(msg)) => {
            eprintln!("{msg}");
            1
        }
        Err(Fail::Io(msg)) => {
            eprintln!("{msg}");
            1
        }
    }
}

enum Fail {
    Usage(String),
    Exit(String),
    Io(String),
}

fn run_inner(args: &[String]) -> Result<i32, Fail> {
    let mut command = String::new();
    let mut root = String::new();
    let mut project = String::new();
    let mut run_id = String::new();
    let mut actor = "policy:review-sweep".to_string();
    let mut since = String::new();
    let mut promote_list = String::new();
    let mut review_id = String::new();
    let mut tier = String::new();
    let mut canonical = String::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                root = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--project" => {
                project = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--run-id" => {
                run_id = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--actor" => {
                actor = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--since" => {
                since = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--promote-list" => {
                promote_list = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--review-id" => {
                review_id = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--tier" => {
                tier = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--canonical" => {
                canonical = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            other if command.is_empty() && !other.starts_with('-') => {
                command = other.to_string();
                i += 1;
            }
            other => {
                return Err(Fail::Usage(format!(
                    "usage: memthena-core review-policy dry-run|apply|record-promotion|undo|classify|scan-sources --root ROOT\nunknown argument {other}"
                )));
            }
        }
    }
    if command.is_empty() || root.is_empty() {
        return Err(Fail::Usage(
            "usage: memthena-core review-policy dry-run|apply|record-promotion|undo|classify|scan-sources --root ROOT".into(),
        ));
    }
    if !matches!(
        command.as_str(),
        "dry-run" | "apply" | "record-promotion" | "undo" | "classify" | "scan-sources"
    ) {
        return Err(Fail::Usage(format!("invalid command {command}")));
    }
    let settings = Settings::from_env()?;
    if command == "scan-sources" {
        let counts = scan_sources(Path::new(&root), &project)?;
        print!("scan");
        for (key, value) in counts {
            print!("\t{key}={value}");
        }
        println!();
        return Ok(0);
    }
    if project.is_empty() {
        return Err(Fail::Exit("--project is required".into()));
    }
    let project_dir = project_dir_checked(Path::new(&root), &project)?;
    let mut proj = Project::new(project_dir);
    if matches!(command.as_str(), "apply" | "record-promotion" | "undo") && !run_id_ok(&run_id) {
        return Err(Fail::Exit("invalid run id".into()));
    }
    let since_opt = if since.is_empty() { None } else { Some(since.as_str()) };
    match command.as_str() {
        "classify" => {
            for (item, tier, reason) in plan(&mut proj, &settings, since_opt)? {
                println!("{}\t{tier}\t{reason}", item.id);
            }
            Ok(0)
        }
        "dry-run" => {
            let mut counts: BTreeMap<&str, i32> = TIERS.iter().map(|tier| (*tier, 0)).collect();
            let mut reasons: BTreeMap<String, i32> = BTreeMap::new();
            for (_, tier, reason) in plan(&mut proj, &settings, since_opt)? {
                *counts.get_mut(tier.as_str()).unwrap() += 1;
                *reasons.entry(format!("{tier}|{reason}")).or_insert(0) += 1;
            }
            print!("counts");
            for tier in TIERS {
                print!("\t{tier}={}", counts[tier]);
            }
            println!();
            print!("reasons");
            for (key, value) in reasons {
                print!("\t{key}={value}");
            }
            println!();
            Ok(0)
        }
        "apply" => {
            let list = if promote_list.is_empty() {
                None
            } else {
                Some(PathBuf::from(promote_list))
            };
            let counts = apply(&mut proj, &settings, &run_id, &actor, since_opt, list.as_deref())?;
            print!("counts");
            for tier in TIERS {
                print!("\t{tier}={}", counts.get(tier).copied().unwrap_or(0));
            }
            println!();
            Ok(0)
        }
        "record-promotion" => {
            record_promotion(&proj, &run_id, &review_id, &tier, &canonical, &actor)?;
            Ok(0)
        }
        "undo" => {
            let counts = undo(&proj, &run_id, &actor)?;
            print!("undo");
            for (key, value) in counts {
                print!("\t{key}={value}");
            }
            println!();
            Ok(0)
        }
        _ => Ok(64),
    }
}

impl Settings {
    fn from_env() -> Result<Self, Fail> {
        let policy = env::var("MEMTHENA_REVIEW_POLICY").unwrap_or_else(|_| "tiered".into());
        if policy != "tiered" && policy != "strict" {
            return Err(Fail::Exit("MEMTHENA_REVIEW_POLICY must be tiered or strict".into()));
        }
        let personal = env::var("MEMTHENA_REVIEW_PERSONAL").unwrap_or_else(|_| "private".into());
        if personal != "private" && personal != "hold" {
            return Err(Fail::Exit("MEMTHENA_REVIEW_PERSONAL must be private or hold".into()));
        }
        Ok(Self {
            cooloff_hours: number_env("MEMTHENA_REVIEW_COOLOFF_HOURS", 24.0, 0.0, 24.0 * 365.0)?,
            min_confidence: number_env("MEMTHENA_REVIEW_MIN_CONFIDENCE", 0.80, 0.5, 1.0)?,
            park_days: number_env("MEMTHENA_REVIEW_PARK_DAYS", 90.0, 1.0, 3650.0)?,
            personal,
        })
    }
}

fn number_env(key: &str, default: f64, low: f64, high: f64) -> Result<f64, Fail> {
    let raw = env::var(key).unwrap_or_default();
    if raw.is_empty() {
        return Ok(default);
    }
    let value: f64 = raw.parse().map_err(|_| Fail::Exit(format!("{key} must be a number")))?;
    if !(low <= value && value <= high) || value.is_nan() {
        return Err(Fail::Exit(format!("{key} must be between {} and {}", trim_num(low), trim_num(high))));
    }
    Ok(value)
}

fn trim_num(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

impl Project {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            episodes: None,
            canonical: None,
        }
    }

    fn episodes(&mut self) -> &HashMap<String, HashMap<String, String>> {
        if self.episodes.is_none() {
            let mut found = HashMap::new();
            let base = self.dir.join("episodes");
            if base.is_dir() {
                for path in rglob_md(&base) {
                    if path.is_symlink() {
                        continue;
                    }
                    let Ok(text) = fs::read_to_string(&path).or_else(|_| {
                        fs::read(&path).map(|raw| String::from_utf8_lossy(&raw).into_owned())
                    }) else {
                        continue;
                    };
                    let head: String = text.chars().take(4096).collect();
                    let Some((meta, _)) = split_frontmatter(&head) else {
                        continue;
                    };
                    if let Some(id) = meta.get("brain_episode_id") {
                        if !id.is_empty() {
                            found.entry(id.clone()).or_insert(meta);
                        }
                    }
                }
            }
            self.episodes = Some(found);
        }
        self.episodes.as_ref().unwrap()
    }

    fn canonical(&mut self) -> &HashSet<String> {
        if self.canonical.is_none() {
            let mut found = HashSet::new();
            for sub in ["claims", "computations", "procedures", "references", "topics"] {
                let base = self.dir.join("okf").join(sub);
                if !base.is_dir() {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&base) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                        continue;
                    }
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if !self.dir.join("okf").join("retractions").join(name).exists() {
                        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        found.insert(format!("{sub}/{stem}"));
                    }
                }
            }
            self.canonical = Some(found);
        }
        self.canonical.as_ref().unwrap()
    }

    fn provenance_resolves(&mut self, meta: &HashMap<String, String>) -> bool {
        let provenance = meta.get("brain_provenance").cloned().unwrap_or_default();
        let authority = meta.get("brain_source_authority").cloned().unwrap_or_default();
        if let Some(episode_id) = provenance.strip_prefix("episode://") {
            let episode = self.episodes().get(episode_id).cloned();
            let Some(episode) = episode else {
                return false;
            };
            let reference = episode.get("brain_source_ref").cloned().unwrap_or_default();
            let expected = episode
                .get("brain_source_hash_sha256")
                .filter(|value| !value.is_empty())
                .cloned()
                .or_else(|| episode.get("brain_source_hash").cloned())
                .unwrap_or_default();
            if !reference.starts_with("sources/") || reference.contains("..") {
                return false;
            }
            let source = self.dir.join(&reference);
            let sidecar = PathBuf::from(format!("{}.sha256", source.display()));
            if !source.is_file() || !sidecar.is_file() {
                return false;
            }
            let Ok(bytes) = fs::read(&source) else {
                return false;
            };
            let Ok(recorded_text) = fs::read_to_string(&sidecar) else {
                return false;
            };
            let Some(recorded) = recorded_text.split_whitespace().next() else {
                return false;
            };
            let actual = vault::hex_sha256(&bytes);
            return actual == expected && recorded == expected;
        }
        if let Some(rel) = provenance.strip_prefix("okf://") {
            return self.canonical().contains(rel);
        }
        if provenance.starts_with("human://") || provenance.starts_with("runtime://") {
            return authority == "human-directive" || authority == "runtime-proof";
        }
        false
    }
}

fn split_frontmatter(text: &str) -> Option<(HashMap<String, String>, String)> {
    if !text.starts_with("---") {
        return None;
    }
    let raw = text.as_bytes();
    let doc = frontmatter::parse_bytes(raw).ok()?;
    let lines = frontmatter::field_lines(raw).ok()?;
    let mut meta = HashMap::new();
    for (key, value) in lines {
        meta.insert(key, value);
    }
    Some((meta, doc.body))
}

fn refused_state(text: &str) -> HashMap<String, String> {
    let mut meta = HashMap::new();
    let mut lines = text.split('\n');
    if lines.next() != Some("---") {
        return meta;
    }
    for line in lines {
        if line == "---" {
            break;
        }
        if line.starts_with("brain_review_state:")
            || line.starts_with("review_state:")
            || line.starts_with("brain_review_kind:")
        {
            if let Some((key, value)) = line.split_once(':') {
                meta.entry(key.to_string())
                    .or_insert_with(|| value.trim().trim_matches('"').to_string());
            }
        }
    }
    meta
}

fn load_item(path: &Path) -> Option<Item> {
    let raw = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let parsed = split_frontmatter(&text);
    let valid = parsed.is_some();
    let (meta, body) = match parsed {
        Some((meta, body)) => (meta, body),
        None => (refused_state(&text), text.clone()),
    };
    let state = meta
        .get("brain_review_state")
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| meta.get("review_state").cloned())
        .unwrap_or_else(|| "none".into());
    let kind = meta
        .get("brain_review_kind")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| "none".into());
    let normal = heading_re().replace_all(&body, "");
    let collapsed = space_re().replace_all(&normal, " ");
    let body_hash = vault::hex_sha256(collapsed.trim().to_lowercase().as_bytes());
    Some(Item {
        id: path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        path: path.to_path_buf(),
        raw,
        text,
        body,
        valid,
        meta,
        kind,
        state,
        body_hash,
    })
}

fn load_items(project: &Path) -> Vec<Item> {
    let review = project.join("review");
    if !review.is_dir() || review.is_symlink() {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(&review)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md"))
        .collect();
    paths.sort();
    let mut items = Vec::new();
    for path in paths {
        if path.is_symlink() || !path.is_file() {
            continue;
        }
        if let Some(item) = load_item(&path) {
            items.push(item);
        }
    }
    items
}

fn plan(project: &mut Project, settings: &Settings, since: Option<&str>) -> Result<Vec<(Item, String, String)>, Fail> {
    let now = now_secs();
    let mut items: Vec<Item> = load_items(&project.dir)
        .into_iter()
        .filter(|item| OPEN_STATES.contains(&item.state.as_str()))
        .collect();
    if let Some(since) = since {
        items.retain(|item| {
            let stamp = item
                .meta
                .get("brain_received_at")
                .filter(|value| !value.is_empty())
                .cloned()
                .or_else(|| item.meta.get("timestamp").cloned())
                .unwrap_or_default();
            stamp.as_str() >= since
        });
    }
    let mut ordered: Vec<usize> = (0..items.len()).collect();
    ordered.sort_by(|&a, &b| items[a].id.cmp(&items[b].id));
    let mut first_body: HashMap<String, String> = HashMap::new();
    for index in ordered {
        let item = &items[index];
        if matches!(item.kind.as_str(), "claim" | "procedure" | "reference")
            && !scaffold_re().is_match(&item.body)
            && !item.body.trim().is_empty()
        {
            first_body.entry(item.body_hash.clone()).or_insert_with(|| item.id.clone());
        }
    }
    let contested: HashSet<String> = items
        .iter()
        .filter(|item| item.meta.get("brain_review_reason").map(String::as_str) == Some("contested-state-key"))
        .map(|item| item.body_hash.clone())
        .collect();
    let mut planned = Vec::new();
    for item in items {
        let (tier, reason) = classify(&item, project, settings, now, &first_body, &contested);
        planned.push((item, tier, reason));
    }
    s1_adjust(&project.dir, &mut planned);
    Ok(planned)
}

fn classify(
    item: &Item,
    project: &mut Project,
    settings: &Settings,
    now: i64,
    first_body: &HashMap<String, String>,
    contested: &HashSet<String>,
) -> (String, String) {
    let meta = &item.meta;
    if !item.valid {
        return ("HOLD".into(), "malformed-frontmatter".into());
    }
    if secret_search(&item.text) {
        return ("FLAG-secret".into(), "secret-like".into());
    }
    if item.kind == "redaction" {
        return ("FLAG-redaction".into(), "redaction".into());
    }
    let reason = meta.get("brain_review_reason").cloned().unwrap_or_default();
    if HELD_REASONS.contains(&reason.as_str()) || redacted_re().is_match(&item.text) {
        return ("FLAG-secret".into(), "redacted-held".into());
    }
    if item.kind == "source-ingest" {
        return ("CLOSE-custody".into(), "custody-marker".into());
    }
    if matches!(item.kind.as_str(), "claim" | "procedure") && scaffold_re().is_match(&item.body) {
        return ("CLOSE-legacy".into(), "legacy-scaffold".into());
    }
    if !matches!(item.kind.as_str(), "claim" | "procedure" | "reference") {
        let slug: String = item
            .kind
            .to_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' { ch } else { '-' })
            .take(32)
            .collect();
        return ("HOLD".into(), format!("kind-{slug}"));
    }
    if let Some(first) = first_body.get(&item.body_hash) {
        let state_key = meta.get("brain_state_key").map(|value| !value.is_empty()).unwrap_or(false);
        if first != &item.id && !(state_key && contested.contains(&item.body_hash)) {
            return ("CLOSE-duplicate".into(), "duplicate".into());
        }
    }
    let tag = meta.get("brain_capture_tag").cloned().unwrap_or_default();
    if tag == "hypothetical" || tag == "proposal" {
        return ("PARK".into(), format!("tag-{tag}"));
    }
    if nonempty(meta, "brain_supersedes") || nonempty(meta, "brain_version_of") {
        return ("HOLD".into(), "supersession".into());
    }
    if nonempty(meta, "brain_conflicts") {
        return ("HOLD".into(), "conflict".into());
    }
    if reason.starts_with("belief-hold") {
        return ("HOLD".into(), "belief-outlier".into());
    }
    let sensitivity = meta
        .get("brain_sensitivity")
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| meta.get("sensitivity").cloned())
        .unwrap_or_else(|| "internal".into());
    if sensitivity == "restricted" {
        return ("HOLD".into(), "restricted".into());
    }
    let lowered = item.text.to_lowercase();
    if hold_anywhere_re().is_match(&lowered) || hold_topic_re().is_match(&topic_text(meta)) {
        return ("HOLD".into(), "security-or-ops-topic".into());
    }
    let origin = meta.get("brain_authority_origin").cloned().unwrap_or_default();
    let authority = meta.get("brain_source_authority").cloned().unwrap_or_default();
    if origin == "external-observation" {
        return ("HOLD".into(), "external-origin".into());
    }
    if origin == "provider" && TRUSTED.contains(&authority.as_str()) {
        return ("HOLD".into(), "authority-uplift".into());
    }
    let stamp = meta
        .get("brain_received_at")
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| meta.get("timestamp").cloned())
        .unwrap_or_default();
    let age = age_days(&stamp, now);
    let unverifiable = !candidate_authority(&authority)
        || !nonempty(meta, "brain_provider_id")
        || !nonempty(meta, "brain_provider_version")
        || !project.provenance_resolves(meta);
    if unverifiable {
        return ("PARK".into(), "unverifiable".into());
    }
    let confidence_raw = meta
        .get("brain_confidence")
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| meta.get("confidence").cloned())
        .unwrap_or_else(|| "nan".into());
    let confidence = confidence_raw.parse::<f64>().unwrap_or(f64::NAN);
    let risk = meta.get("brain_risk").cloned().unwrap_or_default();
    let rule_match = tag == "fact"
        && confidence == confidence
        && confidence >= settings.min_confidence
        && (risk == "low" || risk == "medium")
        && (sensitivity == "public" || sensitivity == "internal");
    if !rule_match {
        if let Some(age) = age {
            if age >= settings.park_days {
                return ("PARK".into(), "no-rule-match-aged".into());
            }
        }
        return ("WAIT".into(), "no-rule-match".into());
    }
    if age.is_none() || age.unwrap() * 24.0 < settings.cooloff_hours {
        return ("WAIT".into(), "cooloff".into());
    }
    if personal_re().is_match(&topic_text(meta)) || personal_re().is_match(&lowered) {
        if settings.personal == "private" {
            return ("AUTO-private".into(), "personal-topic".into());
        }
        return ("HOLD".into(), "personal-topic".into());
    }
    ("AUTO-cooloff".into(), "auto-cooloff".into())
}

fn candidate_authority(authority: &str) -> bool {
    TRUSTED.contains(&authority) || authority == "source" || authority == "provider"
}

fn nonempty(meta: &HashMap<String, String>, key: &str) -> bool {
    meta.get(key).map(|value| !value.is_empty()).unwrap_or(false)
}

fn topic_text(meta: &HashMap<String, String>) -> String {
    ["title", "brain_topic", "brain_topic_labels", "brain_labels", "brain_tags", "tags"]
        .iter()
        .map(|key| meta.get(*key).cloned().unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn apply(
    project: &mut Project,
    settings: &Settings,
    run_id: &str,
    actor: &str,
    since: Option<&str>,
    promote_list: Option<&Path>,
) -> Result<HashMap<String, i32>, Fail> {
    let mut counts: HashMap<String, i32> = TIERS.iter().map(|tier| ((*tier).to_string(), 0)).collect();
    let planned = plan(project, settings, since)?;
    let directory = project.dir.join("migrations").join("review-sweep").join(run_id);
    let mut manifest_rows = Vec::new();
    let mut promotions = Vec::new();
    let stamp = snapshot::utc_now();
    for (item, tier, reason) in &planned {
        *counts.get_mut(tier).unwrap() += 1;
        if matches!(tier.as_str(), "HOLD" | "WAIT" | "FLAG-redaction" | "FLAG-secret") {
            continue;
        }
        if !directory.exists() {
            fs::create_dir_all(directory.join("prior")).map_err(|err| Fail::Io(err.to_string()))?;
        }
        let prior_hash = vault::hex_sha256(&item.raw);
        if tier == "AUTO-cooloff" || tier == "AUTO-private" {
            fs::write(directory.join("prior").join(format!("{}.md", item.id)), &item.raw)
                .map_err(|err| Fail::Io(err.to_string()))?;
            manifest_rows.push(format!(
                "promote-pending\t{}\t{tier}\t{reason}\t{}\tapproved\t{prior_hash}\t",
                item.id, item.state
            ));
            promotions.push(format!("{}\t{tier}", item.id));
            continue;
        }
        let (new_state, fixed_reason) = action_for(tier);
        let mut fields = vec![
            ("brain_review_state".into(), new_state.to_string()),
            ("brain_reviewed_by".into(), format!("policy:{tier}")),
            (
                "brain_review_reason".into(),
                fixed_reason.unwrap_or(reason).to_string(),
            ),
            ("brain_reviewed_at".into(), stamp.clone()),
            ("brain_prev_state".into(), item.state.clone()),
            ("brain_review_sweep_run".into(), run_id.to_string()),
        ];
        if tier == "CLOSE-duplicate" {
            fields.push((
                "brain_duplicate_of".into(),
                format!("review://{}", first_duplicate(&planned, item)),
            ));
        }
        let new = set_fields(&item.text, &fields)?.into_bytes();
        fs::write(directory.join("prior").join(format!("{}.md", item.id)), &item.raw)
            .map_err(|err| Fail::Io(err.to_string()))?;
        atomic_write(&item.path, &new)?;
        let new_hash = vault::hex_sha256(&new);
        manifest_rows.push(format!(
            "edit\t{}\t{tier}\t{}\t{}\t{new_state}\t{prior_hash}\t{new_hash}",
            item.id,
            fixed_reason.unwrap_or(reason),
            item.state
        ));
        audit_row(
            &project.dir,
            actor,
            "review-sweep",
            &item.id,
            &item.state,
            new_state,
            &new_hash,
            &format!("tier={tier} run={run_id}"),
        )?;
    }
    if !manifest_rows.is_empty() {
        let manifest = directory.join("manifest.tsv");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&manifest)
            .map_err(|err| Fail::Io(err.to_string()))?;
        if file.metadata().map(|meta| meta.len()).unwrap_or(0) == 0 {
            writeln!(
                file,
                "action\treview_id\ttier\treason\tprev_state\tnew_state\tprev_sha256\tnew_sha256"
            )
            .map_err(|err| Fail::Io(err.to_string()))?;
        }
        writeln!(file, "{}", manifest_rows.join("\n")).map_err(|err| Fail::Io(err.to_string()))?;
    }
    if let Some(path) = promote_list {
        let mut body = String::new();
        for row in promotions {
            body.push_str(&row);
            body.push('\n');
        }
        fs::write(path, body).map_err(|err| Fail::Io(err.to_string()))?;
    }
    Ok(counts)
}

fn action_for(tier: &str) -> (&'static str, Option<&'static str>) {
    match tier {
        "CLOSE-custody" => ("captured", Some("custody-marker")),
        "CLOSE-legacy" => ("superseded", Some("legacy-scaffold")),
        "CLOSE-duplicate" => ("superseded", Some("duplicate")),
        "PARK" => ("parked", None),
        _ => ("", None),
    }
}

fn first_duplicate(planned: &[(Item, String, String)], item: &Item) -> String {
    let mut ids: Vec<&str> = planned
        .iter()
        .filter(|(other, _, _)| other.body_hash == item.body_hash)
        .map(|(other, _, _)| other.id.as_str())
        .collect();
    ids.sort();
    ids.first().copied().unwrap_or("").to_string()
}

fn record_promotion(
    project: &Project,
    run_id: &str,
    review_id: &str,
    tier: &str,
    canonical_rel: &str,
    actor: &str,
) -> Result<(), Fail> {
    let directory = project.dir.join("migrations").join("review-sweep").join(run_id);
    let review = project.dir.join("review").join(format!("{review_id}.md"));
    let canonical = project.dir.join(canonical_rel);
    let project_real = PathBuf::from(vault::vault_real_python(&project.dir));
    let canonical_real = PathBuf::from(vault::vault_real_python(&canonical));
    let okf_real = project_real.join("okf");
    if !canonical_real.starts_with(&okf_real) {
        return Err(Fail::Exit("canonical outside project okf/".into()));
    }
    let stamp = snapshot::utc_now();
    let review_text = fs::read_to_string(&review).map_err(|err| Fail::Io(err.to_string()))?;
    let prior_path = directory.join("prior").join(format!("{review_id}.md"));
    let prev_state = String::from_utf8_lossy(&fs::read(&prior_path).map_err(|err| Fail::Io(err.to_string()))?).into_owned();
    let prev_meta = split_frontmatter(&prev_state).map(|(meta, _)| meta).unwrap_or_default();
    let prev = prev_meta
        .get("brain_review_state")
        .cloned()
        .unwrap_or_else(|| "proposed".into());
    let updated = set_fields(
        &review_text,
        &[
            ("brain_reviewed_by".into(), format!("policy:{tier}")),
            ("brain_review_reason".into(), tier.to_lowercase()),
            ("brain_reviewed_at".into(), stamp),
            ("brain_prev_state".into(), prev.clone()),
            ("brain_review_sweep_run".into(), run_id.to_string()),
        ],
    )?;
    atomic_write(&review, updated.as_bytes())?;
    if tier == "AUTO-private" {
        let mut fields = vec![("brain_sensitivity".into(), "private".into())];
        let owner = env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default();
        if !owner.is_empty() && owner_ok(&owner) {
            fields.push(("brain_principal".into(), owner));
        }
        let canonical_text = fs::read_to_string(&canonical).map_err(|err| Fail::Io(err.to_string()))?;
        atomic_write(&canonical, set_fields(&canonical_text, &fields)?.as_bytes())?;
    }
    let review_hash = vault::hex_sha256(&fs::read(&review).map_err(|err| Fail::Io(err.to_string()))?);
    let prior_hash = vault::hex_sha256(&fs::read(&prior_path).map_err(|err| Fail::Io(err.to_string()))?);
    let mut file = OpenOptions::new()
        .append(true)
        .open(directory.join("manifest.tsv"))
        .map_err(|err| Fail::Io(err.to_string()))?;
    writeln!(
        file,
        "promote\t{review_id}\t{tier}\t{}\t{prev}\tapproved\t{prior_hash}\t{review_hash}\t{canonical_rel}",
        tier.to_lowercase()
    )
    .map_err(|err| Fail::Io(err.to_string()))?;
    let canonical_hash = vault::hex_sha256(&fs::read(&canonical).map_err(|err| Fail::Io(err.to_string()))?);
    audit_row(
        &project.dir,
        actor,
        "review-sweep",
        review_id,
        &prev,
        "approved",
        &canonical_hash,
        &format!("tier={tier} run={run_id}"),
    )
}

fn undo(project: &Project, run_id: &str, actor: &str) -> Result<Vec<(String, i32)>, Fail> {
    let mut counts = vec![
        ("restored".into(), 0),
        ("retracted".into(), 0),
        ("skipped-changed".into(), 0),
        ("skipped-missing".into(), 0),
    ];
    let directory = project.dir.join("migrations").join("review-sweep").join(run_id);
    let manifest = directory.join("manifest.tsv");
    if !manifest.is_file() {
        return Ok(counts);
    }
    if directory.join("undone").exists() {
        return Err(Fail::Exit("review sweep run already undone".into()));
    }
    let text = fs::read_to_string(&manifest).map_err(|err| Fail::Io(err.to_string()))?;
    let rows: Vec<Vec<String>> = text
        .lines()
        .skip(1)
        .filter(|line| !line.is_empty())
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect();
    for row in rows.iter().rev() {
        let action = row.first().map(String::as_str).unwrap_or("");
        let review_id = row.get(1).map(String::as_str).unwrap_or("");
        if action == "promote-pending" {
            continue;
        }
        let review = project.dir.join("review").join(format!("{review_id}.md"));
        if !review.is_file() {
            bump(&mut counts, "skipped-missing");
            continue;
        }
        let current = fs::read(&review).map_err(|err| Fail::Io(err.to_string()))?;
        if vault::hex_sha256(&current) != row.get(7).cloned().unwrap_or_default() {
            bump(&mut counts, "skipped-changed");
            continue;
        }
        if action == "edit" || action == "promote" {
            let prior = fs::read(directory.join("prior").join(format!("{review_id}.md")))
                .map_err(|err| Fail::Io(err.to_string()))?;
            atomic_write(&review, &prior)?;
            bump(&mut counts, "restored");
            if action == "promote" && row.len() > 8 {
                let canonical = project.dir.join(&row[8]);
                let retraction = project.dir.join("okf").join("retractions").join(format!("{review_id}.md"));
                if canonical.is_file() && !retraction.exists() {
                    fs::create_dir_all(retraction.parent().unwrap()).map_err(|err| Fail::Io(err.to_string()))?;
                    let body = format!(
                        "---\ntype: Retraction\nbrain_project_id: {}\nbrain_retracts: {review_id}\nbrain_review_state: superseded\nbrain_review_reason: review-sweep-undo\nbrain_review_sweep_run: {run_id}\nbrain_schema_version: 3\ntimestamp: \"{}\"\n---\n# Review sweep undo for {review_id}\n\nUndo of policy promotion run {run_id}; the canonical file is kept for audit.\n",
                        project.dir.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                        snapshot::utc_now()
                    );
                    atomic_write(&retraction, body.as_bytes())?;
                    bump(&mut counts, "retracted");
                }
            }
            audit_row(
                &project.dir,
                actor,
                "review-sweep-undo",
                review_id,
                row.get(5).map(String::as_str).unwrap_or(""),
                row.get(4).map(String::as_str).unwrap_or(""),
                &vault::hex_sha256(&prior),
                &format!("run={run_id}"),
            )?;
        }
    }
    fs::write(directory.join("undone"), format!("undone_at={}\n", snapshot::utc_now()))
        .map_err(|err| Fail::Io(err.to_string()))?;
    Ok(counts)
}

fn bump(counts: &mut [(String, i32)], key: &str) {
    if let Some((_, value)) = counts.iter_mut().find(|(name, _)| name == key) {
        *value += 1;
    }
}

fn scan_sources(root: &Path, project: &str) -> Result<BTreeMap<String, i32>, Fail> {
    let root = PathBuf::from(vault::vault_real_python(root));
    let mut counts: BTreeMap<String, i32> = BTreeMap::new();
    let mut detectors: BTreeMap<String, i32> = BTreeMap::new();
    let projects_dir = root.join("projects");
    let project_dirs = if !project.is_empty() {
        vec![project_dir_checked(&root, project)?]
    } else if projects_dir.is_dir() {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&projects_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && !path.is_symlink() && !path.file_name().and_then(|n| n.to_str()).unwrap_or("").starts_with('.'))
            .collect();
        dirs.sort();
        dirs
    } else {
        Vec::new()
    };
    let mut nested = 0;
    if project.is_empty() {
        walk_root(&root, &root, &mut counts, &mut detectors, &mut nested);
    }
    counts.insert("nested-roots-skipped".into(), nested);
    for project_dir in project_dirs {
        *counts.entry("projects".into()).or_insert(0) += 1;
        let mut secret_files = HashSet::new();
        walk_project(&project_dir, &project_dir, &mut counts, &mut detectors, &mut secret_files);
        let mut proj = Project::new(project_dir.clone());
        let mut episode_paths = HashMap::new();
        let episodes = project_dir.join("episodes");
        if episodes.is_dir() {
            for path in rglob_md(&episodes) {
                if path.is_symlink() {
                    continue;
                }
                let Ok(raw) = fs::read(&path) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&raw);
                let head: String = text.chars().take(4096).collect();
                let Some((meta, _)) = split_frontmatter(&head) else {
                    continue;
                };
                if let Some(id) = meta.get("brain_episode_id") {
                    episode_paths.entry(id.clone()).or_insert(path);
                }
            }
        }
        for item in load_items(&project_dir) {
            let reason = item.meta.get("brain_review_reason").cloned().unwrap_or_default();
            let held = secret_search(&item.text) || HELD_REASONS.contains(&reason.as_str()) || redacted_re().is_match(&item.text);
            if !held {
                continue;
            }
            *counts.entry("custody:items".into()).or_insert(0) += 1;
            let provenance = item.meta.get("brain_provenance").cloned().unwrap_or_default();
            if !provenance.starts_with("episode://") {
                let key = if provenance.is_empty() {
                    "custody:no-provenance"
                } else {
                    "custody:other-provenance"
                };
                *counts.entry(key.into()).or_insert(0) += 1;
                continue;
            }
            let episode_id = &provenance["episode://".len()..];
            let Some(episode) = episode_paths.get(episode_id) else {
                *counts.entry("custody:episode-missing".into()).or_insert(0) += 1;
                continue;
            };
            if secret_files.contains(&PathBuf::from(vault::vault_real_python(episode))) {
                *counts.entry("custody:episode-with-secret".into()).or_insert(0) += 1;
            }
            let reference = proj
                .episodes()
                .get(episode_id)
                .and_then(|meta| meta.get("brain_source_ref"))
                .cloned()
                .unwrap_or_default();
            let source = project_dir.join(&reference);
            if !reference.starts_with("sources/") || reference.contains("..") || !source.is_file() {
                *counts.entry("custody:source-missing".into()).or_insert(0) += 1;
            } else if secret_files.contains(&PathBuf::from(vault::vault_real_python(&source))) {
                *counts.entry("custody:source-with-secret".into()).or_insert(0) += 1;
            } else {
                *counts.entry("custody:source-clean".into()).or_insert(0) += 1;
            }
        }
    }
    for (name, value) in detectors {
        counts.insert(format!("detector:{name}"), value);
    }
    Ok(counts)
}

fn walk_root(
    root: &Path,
    here: &Path,
    counts: &mut BTreeMap<String, i32>,
    detectors: &mut BTreeMap<String, i32>,
    nested: &mut i32,
) {
    let Ok(entries) = fs::read_dir(here) else {
        return;
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            dirs.push((name, path));
        } else {
            files.push((name, path));
        }
    }
    if here == root {
        dirs.retain(|(name, _)| name != "projects" && name != ".locks");
    } else if here.join("writer.format").is_file()
        || here.join("registry").join("roots.tsv").is_file()
        || here.join("projects").is_dir()
    {
        *nested += 1;
        return;
    }
    for (name, path) in files {
        if path.is_symlink() {
            *counts.entry("skipped-symlink".into()).or_insert(0) += 1;
            continue;
        }
        if here == root && name == "writer.format" {
            continue;
        }
        scan_file(&path, counts, "root-other", detectors);
    }
    for (_, path) in dirs {
        if path.is_symlink() {
            continue;
        }
        walk_root(root, &path, counts, detectors, nested);
    }
}

fn walk_project(
    project: &Path,
    here: &Path,
    counts: &mut BTreeMap<String, i32>,
    detectors: &mut BTreeMap<String, i32>,
    secret_files: &mut HashSet<PathBuf>,
) {
    let Ok(entries) = fs::read_dir(here) else {
        return;
    };
    let rel = here.strip_prefix(project).unwrap_or(here);
    let area = rel
        .components()
        .next()
        .and_then(|part| part.as_os_str().to_str())
        .unwrap_or("project-top");
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !path.is_symlink() && entry.file_name() != ".locks" {
                dirs.push(path);
            }
            continue;
        }
        if path.is_symlink() {
            *counts.entry("skipped-symlink".into()).or_insert(0) += 1;
            continue;
        }
        if scan_file(&path, counts, area, detectors) {
            secret_files.insert(PathBuf::from(vault::vault_real_python(&path)));
        }
    }
    for dir in dirs {
        walk_project(project, &dir, counts, detectors, secret_files);
    }
}

fn scan_file(
    path: &Path,
    counts: &mut BTreeMap<String, i32>,
    area: &str,
    detectors: &mut BTreeMap<String, i32>,
) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        *counts.entry("skipped-unreadable".into()).or_insert(0) += 1;
        return false;
    };
    if meta.len() > SCAN_MAX_BYTES {
        *counts.entry("skipped-large".into()).or_insert(0) += 1;
        return false;
    }
    let Ok(data) = fs::read(path) else {
        *counts.entry("skipped-unreadable".into()).or_insert(0) += 1;
        return false;
    };
    let mut kind = ext_kind(path);
    if data.iter().take(8192).any(|byte| *byte == 0) {
        kind = "binary";
    }
    let text = String::from_utf8_lossy(&data);
    let hits = secret_matches(&text);
    *counts.entry(format!("area:{area}:files")).or_insert(0) += 1;
    *counts.entry(format!("kind:{kind}:files")).or_insert(0) += 1;
    if !hits.is_empty() {
        *counts.entry(format!("area:{area}:with_secret")).or_insert(0) += 1;
        *counts.entry(format!("kind:{kind}:with_secret")).or_insert(0) += 1;
        *counts.entry("matches".into()).or_insert(0) += hits.len() as i32;
        for hit in hits {
            if let Some(name) = detector_name(&hit) {
                *detectors.entry(name.into()).or_insert(0) += 1;
            }
        }
        true
    } else {
        false
    }
}

fn ext_kind(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "md" => "md",
        "txt" => "txt",
        "json" | "jsonl" => "json",
        "yaml" | "yml" => "yaml",
        "tsv" | "csv" => "tsv-csv",
        "sha256" => "checksum",
        _ => "other",
    }
}

fn project_dir_checked(root: &Path, project: &str) -> Result<PathBuf, Fail> {
    if !project_id_ok(project) {
        return Err(Fail::Exit("invalid project id".into()));
    }
    let root = PathBuf::from(vault::vault_real_python(root));
    let path = root.join("projects").join(project);
    if path.is_symlink() || !path.is_dir() {
        return Err(Fail::Exit("missing or symlinked project".into()));
    }
    let resolved = PathBuf::from(vault::vault_real_python(&path));
    if resolved.parent() != Some(root.join("projects").as_path()) {
        return Err(Fail::Exit("project outside root".into()));
    }
    Ok(path)
}

fn set_fields(text: &str, fields: &[(String, String)]) -> Result<String, Fail> {
    let mut text = text.to_string();
    for (key, value) in fields {
        if value.contains('\n') || value.contains('\r') || value.contains('\t') {
            return Err(Fail::Exit("invalid scalar value".into()));
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let mut out = vec![lines.first().copied().unwrap_or("").to_string()];
        let mut in_header = true;
        let mut seen = false;
        for line in lines.iter().skip(1) {
            if in_header && *line == "---" {
                if !seen {
                    out.push(format!("{key}: {value}"));
                }
                out.push((*line).to_string());
                in_header = false;
                continue;
            }
            if in_header && line.starts_with(&format!("{key}:")) {
                out.push(format!("{key}: {value}"));
                seen = true;
                continue;
            }
            out.push((*line).to_string());
        }
        text = out.join("\n");
    }
    Ok(text)
}

fn audit_row(
    project_dir: &Path,
    actor: &str,
    action: &str,
    object_id: &str,
    old: &str,
    new: &str,
    content_hash: &str,
    details: &str,
) -> Result<(), Fail> {
    for value in [actor, action, object_id, old, new, content_hash, details] {
        if value.contains('\n') || value.contains('\r') || value.contains('\t') {
            return Err(Fail::Exit("invalid audit scalar".into()));
        }
    }
    let audit = project_dir.join("audit.v2.tsv");
    if !audit.exists() {
        fs::write(
            &audit,
            "timestamp\tactor\taction\tproject_id\tobject_id\told_state\tnew_state\tcontent_hash\tdetails\tprev_hash\tevent_hash\n",
        )
        .map_err(|err| Fail::Io(err.to_string()))?;
    }
    let raw = fs::read(&audit).map_err(|err| Fail::Io(err.to_string()))?;
    let start = raw.len().saturating_sub(65536);
    let tail = String::from_utf8_lossy(&raw[start..]);
    let last = tail.trim_end_matches('\n').split('\n').next_back().unwrap_or("");
    let fields: Vec<&str> = last.split('\t').collect();
    let prev = if fields.len() >= 11 && fields[10] != "event_hash" {
        fields[10]
    } else {
        ""
    };
    let timestamp = snapshot::utc_now();
    let project_id = project_dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let payload = format!("{timestamp}|{actor}|{action}|{project_id}|{object_id}|{old}|{new}|{content_hash}|{details}|{prev}");
    let event = vault::hex_sha256(payload.as_bytes());
    let mut file = OpenOptions::new()
        .append(true)
        .open(&audit)
        .map_err(|err| Fail::Io(err.to_string()))?;
    writeln!(
        file,
        "{timestamp}\t{actor}\t{action}\t{project_id}\t{object_id}\t{old}\t{new}\t{content_hash}\t{details}\t{prev}\t{event}"
    )
    .map_err(|err| Fail::Io(err.to_string()))?;
    Ok(())
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), Fail> {
    let tmp = path.with_file_name(format!(
        "{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    ));
    fs::write(&tmp, data).map_err(|err| Fail::Io(err.to_string()))?;
    fs::rename(&tmp, path).map_err(|err| Fail::Io(err.to_string()))?;
    Ok(())
}

fn s1_adjust(project: &Path, planned: &mut [(Item, String, String)]) {
    let spec = env::var("MEMTHENA_S1_MODEL").unwrap_or_default();
    let enabled = !spec.is_empty() || env::var("MEMTHENA_S1").ok().as_deref() == Some("1");
    if !enabled || !planned.iter().any(|(_, tier, _)| tier.starts_with("AUTO")) {
        return;
    }
    let Some(helper) = s1_helper() else {
        return;
    };
    let python = env::var("MEMTHENA_OKF_PYTHON")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| env::var("OKF_PYTHON").ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "python3".into());
    let mut payload = String::from("{\"project\":");
    json_str(&project.to_string_lossy(), &mut payload);
    payload.push_str(",\"items\":[");
    for (index, (item, tier, reason)) in planned.iter().enumerate() {
        if index > 0 {
            payload.push(',');
        }
        payload.push_str("{\"id\":");
        json_str(&item.id, &mut payload);
        payload.push_str(",\"text\":");
        json_str(&item.text, &mut payload);
        payload.push_str(",\"body\":");
        json_str(&item.body, &mut payload);
        payload.push_str(",\"tier\":");
        json_str(tier, &mut payload);
        payload.push_str(",\"reason\":");
        json_str(reason, &mut payload);
        payload.push('}');
    }
    payload.push_str("]}");
    let mut child = match Command::new(&python)
        .arg(&helper)
        .arg("review-adjust")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return,
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let Ok(output) = child.wait_with_output() else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let Ok(text) = String::from_utf8(output.stdout) else {
        return;
    };
    let updates = parse_adjust(&text);
    for (item, tier, reason) in planned.iter_mut() {
        if let Some((next_tier, next_reason)) = updates.get(&item.id) {
            *tier = next_tier.clone();
            *reason = next_reason.clone();
        }
    }
}

fn parse_adjust(text: &str) -> HashMap<String, (String, String)> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(id), Some(tier), Some(reason)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        out.insert(id.to_string(), (tier.to_string(), reason.to_string()));
    }
    out
}

fn json_str(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn s1_helper() -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("../lib/memthena_s1.py"));
            dirs.push(parent.join("lib/memthena_s1.py"));
            dirs.push(parent.join("../../lib/memthena_s1.py"));
        }
    }
    dirs.into_iter().find(|path| path.is_file())
}

fn rglob_md(base: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                walk(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
    walk(base, &mut out);
    out
}

fn run_id_ok(value: &str) -> bool {
    run_id_re().is_match(value)
}

fn project_id_ok(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains("..")
        && value.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn owner_ok(value: &str) -> bool {
    let len = value.len();
    (1..=128).contains(&len)
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '@' | '-'))
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn age_days(stamp: &str, now: i64) -> Option<f64> {
    let moment = parse_stamp(stamp)?;
    Some((now - moment) as f64 / 86400.0)
}

fn parse_stamp(stamp: &str) -> Option<i64> {
    let text = stamp.strip_suffix('Z').unwrap_or(stamp);
    let text = text.strip_suffix("+00:00").unwrap_or(text);
    let (date, time) = text.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i32 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    let time = time.split('.').next().unwrap_or(time);
    let time = time.split('+').next().unwrap_or(time);
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next().unwrap_or("0").parse().ok()?;
    let days = days_from_civil(year, month, day)?;
    Some(days * 86400 + hour * 3600 + minute * 60 + second)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era as i64 * 146097 + doe as i64 - 719468)
}

fn heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^#.*$").unwrap())
}
fn space_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}
fn scaffold_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^Candidate statement: source .* was ingested into episodic memory|^Candidate statement: source context for |^Review whether this episode contains a reusable workflow before promotion\.").unwrap()
    })
}
fn redacted_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[redacted sha256:[0-9a-f]{12}\]").unwrap())
}
fn hold_anywhere_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"security|authenticat|credential|secret|password|private key|\bssh\b").unwrap())
}
fn hold_topic_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"production|deploy|migration|infrastructure|firewall|\bauth\b|\bskill\b|adapter").unwrap())
}
fn personal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"health|clinical|medical|medication|privacy|private life|legal|lawyer|finance|financial|payment|tax\b|bank").unwrap())
}
fn run_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(sweep|closeout)_[0-9]{8}T[0-9]{6}Z_[0-9a-f]{6}$").unwrap())
}

fn secret_search(text: &str) -> bool {
    !secret_matches(text).is_empty()
}

fn secret_matches(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = match_secret_at(bytes, i) {
            out.push(text[i..end].to_string());
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn match_secret_at(bytes: &[u8], at: usize) -> Option<usize> {
    private_key_at(bytes, at)
        .or_else(|| openai_at(bytes, at))
        .or_else(|| aws_at(bytes, at))
        .or_else(|| github_at(bytes, at))
        .or_else(|| slack_at(bytes, at))
        .or_else(|| assignment_at(bytes, at))
}

fn detector_name(hit: &str) -> Option<&'static str> {
    let bytes = hit.as_bytes();
    if private_key_exact(bytes, false) {
        Some("private-key")
    } else if openai_exact(bytes, false) {
        Some("openai-key")
    } else if aws_exact(bytes, false) {
        Some("aws-key")
    } else if github_exact(bytes, false) {
        Some("github-token")
    } else if slack_exact(bytes, false) {
        Some("slack-token")
    } else if assignment_exact(bytes, true) {
        Some("assignment")
    } else {
        None
    }
}

fn private_key_at(bytes: &[u8], at: usize) -> Option<usize> {
    let rest = bytes.get(at..)?;
    let prefix = b"-----BEGIN ";
    if !starts_ignore_case(rest, prefix) {
        return None;
    }
    let mut i = prefix.len();
    while i < rest.len() && (rest[i].is_ascii_alphabetic() || rest[i] == b' ') {
        i += 1;
    }
    let marker = [b"PRIVATE KEY".as_slice(), b"-----".as_slice()].concat();
    if starts_ignore_case(&rest[i..], &marker) {
        Some(at + i + marker.len())
    } else {
        None
    }
}

fn private_key_exact(bytes: &[u8], ignore_case: bool) -> bool {
    let Some(end) = (if ignore_case {
        private_key_at(bytes, 0)
    } else {
        private_key_cased(bytes)
    }) else {
        return false;
    };
    end == bytes.len()
}

fn private_key_cased(bytes: &[u8]) -> Option<usize> {
    let prefix = b"-----BEGIN ";
    if !bytes.starts_with(prefix) {
        return None;
    }
    let mut i = prefix.len();
    while i < bytes.len() && (bytes[i].is_ascii_uppercase() || bytes[i] == b' ') {
        i += 1;
    }
    let marker = [b"PRIVATE KEY".as_slice(), b"-----".as_slice()].concat();
    if bytes[i..].starts_with(&marker) {
        Some(i + marker.len())
    } else {
        None
    }
}

fn openai_at(bytes: &[u8], at: usize) -> Option<usize> {
    if !token_start(bytes, at) {
        return None;
    }
    openai_from(bytes, at, true)
}

fn openai_exact(bytes: &[u8], ignore_case: bool) -> bool {
    openai_from(bytes, 0, ignore_case) == Some(bytes.len()) && token_start_exact(bytes)
}

fn openai_from(bytes: &[u8], at: usize, ignore_case: bool) -> Option<usize> {
    let rest = bytes.get(at..)?;
    let prefix_ok = if ignore_case {
        starts_ignore_case(rest, b"sk-")
    } else {
        rest.starts_with(b"sk-")
    };
    if !prefix_ok {
        return None;
    }
    let mut i = 3;
    let proj_ok = if ignore_case {
        starts_ignore_case(&rest[i..], b"proj-")
    } else {
        rest[i..].starts_with(b"proj-")
    };
    if proj_ok {
        i += 5;
    }
    let start = i;
    while i < rest.len() && token_char(rest[i], ignore_case) {
        i += 1;
    }
    if i - start >= 16 {
        Some(at + i)
    } else {
        None
    }
}

fn aws_at(bytes: &[u8], at: usize) -> Option<usize> {
    if !token_start(bytes, at) || at + 20 > bytes.len() {
        return None;
    }
    if starts_ignore_case(&bytes[at..], b"AKIA")
        && bytes[at + 4..at + 20]
            .iter()
            .all(|b| b.is_ascii_alphanumeric())
    {
        // SECRET is case-insensitive, so the 16 chars may be lowercase.
        if bytes[at + 4..at + 20]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b.is_ascii_lowercase())
        {
            return Some(at + 20);
        }
    }
    None
}

fn aws_exact(bytes: &[u8], _ignore_case: bool) -> bool {
    bytes.len() == 20
        && bytes.starts_with(b"AKIA")
        && bytes[4..].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn github_at(bytes: &[u8], at: usize) -> Option<usize> {
    if !token_start(bytes, at) {
        return None;
    }
    github_from(bytes, at, true)
}

fn github_exact(bytes: &[u8], _ignore_case: bool) -> bool {
    github_from(bytes, 0, false) == Some(bytes.len())
}

fn github_from(bytes: &[u8], at: usize, ignore_case: bool) -> Option<usize> {
    let rest = bytes.get(at..)?;
    if rest.len() < 4 {
        return None;
    }
    let head = &rest[..3];
    let ok = if ignore_case {
        head[0].eq_ignore_ascii_case(&b'g')
            && head[1].eq_ignore_ascii_case(&b'h')
            && matches!(head[2].to_ascii_lowercase(), b'p' | b'o' | b'u' | b's' | b'r')
            && rest[3] == b'_'
    } else {
        head.starts_with(b"gh")
            && matches!(head[2], b'p' | b'o' | b'u' | b's' | b'r')
            && rest[3] == b'_'
    };
    if !ok {
        return None;
    }
    let mut i = 4;
    while i < rest.len() && (rest[i].is_ascii_alphanumeric() || rest[i] == b'_' || (ignore_case && rest[i].is_ascii_alphabetic())) {
        i += 1;
    }
    // token chars already include alphanumeric
    let mut n = 4;
    while n < rest.len() && (rest[n].is_ascii_alphanumeric() || rest[n] == b'_') {
        n += 1;
    }
    if n - 4 >= 20 {
        Some(at + n)
    } else {
        None
    }
}

fn slack_at(bytes: &[u8], at: usize) -> Option<usize> {
    if !token_start(bytes, at) {
        return None;
    }
    slack_from(bytes, at, true)
}

fn slack_exact(bytes: &[u8], _ignore_case: bool) -> bool {
    slack_from(bytes, 0, false) == Some(bytes.len())
}

fn slack_from(bytes: &[u8], at: usize, ignore_case: bool) -> Option<usize> {
    let rest = bytes.get(at..)?;
    if rest.len() < 5 {
        return None;
    }
    let ok = if ignore_case {
        rest[0].eq_ignore_ascii_case(&b'x')
            && rest[1].eq_ignore_ascii_case(&b'o')
            && rest[2].eq_ignore_ascii_case(&b'x')
            && matches!(rest[3].to_ascii_lowercase(), b'b' | b'a' | b'p' | b'r' | b's')
            && rest[4] == b'-'
    } else {
        rest.starts_with(b"xox")
            && matches!(rest[3], b'b' | b'a' | b'p' | b'r' | b's')
            && rest[4] == b'-'
    };
    if !ok {
        return None;
    }
    let mut n = 5;
    while n < rest.len() && (rest[n].is_ascii_alphanumeric() || rest[n] == b'-') {
        n += 1;
    }
    if n - 5 >= 10 {
        Some(at + n)
    } else {
        None
    }
}

fn assignment_at(bytes: &[u8], at: usize) -> Option<usize> {
    assignment_from(bytes, at, true)
}

fn assignment_exact(bytes: &[u8], ignore_case: bool) -> bool {
    assignment_from(bytes, 0, ignore_case) == Some(bytes.len())
}

fn assignment_from(bytes: &[u8], at: usize, ignore_case: bool) -> Option<usize> {
    let rest = bytes.get(at..)?;
    let keys: [&[u8]; 6] = [b"api_key", b"api-key", b"apikey", b"secret", b"password", b"token"];
    // Longer keys first so api_key wins over token-like prefixes. Pattern order is api[_-]?key|secret|password|token.
    let ordered: [&[u8]; 6] = [b"api_key", b"api-key", b"apikey", b"secret", b"password", b"token"];
    let _ = keys;
    for key in ordered {
        let matched = if ignore_case {
            starts_ignore_case(rest, key)
        } else {
            rest.starts_with(key)
        };
        if !matched {
            continue;
        }
        let mut j = key.len();
        while j < rest.len() && matches!(rest[j], b' ' | b'\t' | b'\r' | 0x0c | 0x0b) {
            j += 1;
        }
        if j >= rest.len() || (rest[j] != b':' && rest[j] != b'=') {
            continue;
        }
        j += 1;
        while j < rest.len() && matches!(rest[j], b' ' | b'\t' | b'\r' | 0x0c | 0x0b) {
            j += 1;
        }
        if j < rest.len() && rest[j] == b'"' {
            j += 1;
        }
        let start = j;
        while j < rest.len()
            && (rest[j].is_ascii_alphanumeric() || matches!(rest[j], b'_' | b'.' | b'/' | b'+' | b'=' | b'-'))
        {
            j += 1;
        }
        if j - start >= 16 {
            return Some(at + j);
        }
    }
    None
}

fn token_char(byte: u8, _ignore_case: bool) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn token_start(bytes: &[u8], at: usize) -> bool {
    if at == 0 {
        return true;
    }
    let prev = bytes[at - 1];
    !prev.is_ascii_alphanumeric() && prev != b'_'
}

fn token_start_exact(_bytes: &[u8]) -> bool {
    true
}

fn starts_ignore_case(hay: &[u8], needle: &[u8]) -> bool {
    hay.len() >= needle.len()
        && hay[..needle.len()]
            .iter()
            .zip(needle)
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}
