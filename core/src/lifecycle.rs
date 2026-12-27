//! Lifecycle resolution, dependency snapshots, and lifecycle bundles.

use crate::frontmatter::{self, FieldValue};
use crate::vault;
use crate::visibility;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const RELATIONS: [(&str, &str, &str); 6] = [
    ("brain_supports", "supports", "supported_by"),
    ("brain_conflicts", "conflicts", "conflicted_by"),
    ("brain_supersedes", "supersedes", "superseded_by"),
    ("brain_version_of", "version_of", "versioned_by"),
    ("brain_depends_on", "depends_on", "depended_on_by"),
    ("brain_derived_from", "derived_from", "derived_by"),
];

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "dependency-snapshot" => dependency_snapshot_cmd(args),
        "lifecycle-bundle" => lifecycle_bundle_cmd(args),
        _ => 64,
    }
}

fn dependency_snapshot_cmd(args: &[String]) -> i32 {
    let Some(root) = args.first().filter(|value| !value.starts_with('-')) else {
        return fail("invalid arguments");
    };
    let mut refs = String::new();
    let mut principal = String::new();
    let mut as_of = String::new();
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--refs" => {
                refs = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--principal" => {
                principal = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--as-of" => {
                as_of = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            _ => return fail("invalid arguments"),
        }
    }
    let mut resolver = Resolver::new(Path::new(root), &principal, &as_of);
    println!("{}", resolver.dependency_snapshot(&refs).dump());
    0
}

fn lifecycle_bundle_cmd(args: &[String]) -> i32 {
    let mut positional = Vec::new();
    let mut principal = String::new();
    let mut as_of = String::new();
    let mut roots = String::new();
    let mut max_records = 20i64;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--principal" => {
                principal = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--as-of" => {
                as_of = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--roots" => {
                roots = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--max-records" => {
                max_records = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(20);
                index += 2;
            }
            other if !other.starts_with('-') => {
                positional.push(other.to_string());
                index += 1;
            }
            _ => return fail("invalid arguments"),
        }
    }
    if positional.len() != 2 {
        return fail("invalid arguments");
    }
    let mut resolver = Resolver::new(Path::new(&positional[0]), &principal, &as_of);
    let Some(path) = resolver.canonical_ref(&positional[1]) else {
        return fail("lifecycle file is unavailable");
    };
    let extra_refs = match split_refs(Some(&Value::Text(roots))) {
        Ok(refs) => refs,
        Err(()) => return fail("lifecycle roots are malformed"),
    };
    let mut extra_roots = Vec::new();
    for reference in extra_refs {
        let Some(target) = resolver.canonical_ref(&reference) else {
            return fail("lifecycle root is unavailable");
        };
        if target != path && !extra_roots.iter().any(|item| item == &target) {
            extra_roots.push(target);
        }
    }
    println!("{}", resolver.lifecycle_bundle(&path, &extra_roots, max_records).dump());
    0
}

#[derive(Clone)]
enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Real(String),
    Text(String),
    List(Vec<Value>),
    Map(#[allow(dead_code)] Vec<(String, Value)>),
}

impl Value {
    fn from_field(value: &FieldValue) -> Self {
        match value {
            FieldValue::Null => Value::Null,
            FieldValue::Bool(flag) => Value::Bool(*flag),
            FieldValue::Int(n) => Value::Int(*n),
            FieldValue::Real(text) => Value::Real(text.clone()),
            FieldValue::Text(text) => Value::Text(text.clone()),
            FieldValue::List(items) => Value::List(items.iter().map(Value::from_field).collect()),
            FieldValue::Map(fields) => Value::Map(fields.iter().map(|(key, item)| (key.clone(), Value::from_field(item))).collect()),
        }
    }

    fn py_str(&self) -> String {
        match self {
            Value::Null => "None".into(),
            Value::Bool(true) => "True".into(),
            Value::Bool(false) => "False".into(),
            Value::Int(n) => n.to_string(),
            Value::Real(text) | Value::Text(text) => text.clone(),
            Value::List(_) | Value::Map(_) => String::new(),
        }
    }

    fn absent(&self) -> bool {
        match self {
            Value::Null => true,
            Value::Text(text) => text.is_empty(),
            Value::List(items) => items.is_empty(),
            _ => false,
        }
    }

    fn scalar_text(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(true) => "true".into(),
            Value::Bool(false) => "false".into(),
            Value::Int(n) => n.to_string(),
            Value::Real(text) | Value::Text(text) => text.clone(),
            Value::List(_) | Value::Map(_) => String::new(),
        }
    }
}

struct Record {
    fields: Vec<(String, Value)>,
    body: String,
    raw: Vec<u8>,
    error: bool,
}

pub(crate) struct Resolver {
    pub(crate) root: PathBuf,
    pub(crate) principal: String,
    as_of: i64,
    as_of_error: String,
    pub(crate) files: Vec<PathBuf>,
    records: HashMap<PathBuf, Record>,
    ref_cache: HashMap<String, Option<PathBuf>>,
    ref_errors: HashMap<String, String>,
}

#[derive(Clone)]
struct Resolution {
    state: String,
    reason: String,
    effective_ref: String,
}

impl Resolver {
    pub(crate) fn new(root: &Path, principal: &str, as_of: &str) -> Self {
        let root = PathBuf::from(vault::vault_real_python(root));
        let (as_of_secs, as_of_error) = if as_of.is_empty() {
            (now_secs(), String::new())
        } else {
            match parse_instant(as_of) {
                Some(secs) => (secs, String::new()),
                None => (now_secs(), "invalid-as-of".into()),
            }
        };
        let mut found = Vec::new();
        let okf = root.join("okf");
        if okf.is_dir() {
            collect_md(&okf, &mut found);
        }
        let mut files = Vec::new();
        for candidate in found {
            let name = candidate.file_name().and_then(|item| item.to_str()).unwrap_or("");
            if name == "index.md" || name == "log.md" {
                continue;
            }
            if candidate.components().any(|part| part.as_os_str() == "retractions") {
                continue;
            }
            let path = PathBuf::from(vault::vault_real_python(&candidate));
            if path.starts_with(&root) && path.is_file() && !files.iter().any(|item| item == &path) {
                files.push(path);
            }
        }
        files.sort_by(|a, b| parts(a).cmp(&parts(b)));
        let mut resolver = Self {
            root,
            principal: principal.trim().to_string(),
            as_of: as_of_secs,
            as_of_error,
            files,
            records: HashMap::new(),
            ref_cache: HashMap::new(),
            ref_errors: HashMap::new(),
        };
        let paths = resolver.files.clone();
        for path in paths {
            resolver.load(&path);
        }
        resolver
    }

    pub(crate) fn load(&mut self, path: &Path) {
        let path = PathBuf::from(vault::vault_real_python(path));
        if self.records.contains_key(&path) {
            return;
        }
        let record = match fs::read(&path) {
            Ok(raw) => match frontmatter::parse_bytes(&raw) {
                Ok(doc) => Record {
                    fields: doc.fields.iter().map(|(key, value)| (key.clone(), Value::from_field(value))).collect(),
                    body: doc.body,
                    raw,
                    error: false,
                },
                Err(_) => Record {
                    fields: Vec::new(),
                    body: String::new(),
                    raw,
                    error: true,
                },
            },
            Err(_) => Record {
                fields: Vec::new(),
                body: String::new(),
                raw: Vec::new(),
                error: true,
            },
        };
        self.records.insert(path, record);
    }

    fn record(&self, path: &Path) -> Option<&Record> {
        let path = PathBuf::from(vault::vault_real_python(path));
        self.records.get(&path)
    }

    fn field(&self, path: &Path, name: &str) -> Option<&Value> {
        self.record(path).and_then(|record| record.fields.iter().find(|(key, _)| key == name).map(|(_, value)| value))
    }

    pub(crate) fn relative(&self, path: &Path) -> String {
        let path = PathBuf::from(vault::vault_real_python(path));
        path.strip_prefix(&self.root)
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    }

    fn in_files(&self, path: &Path) -> bool {
        let path = PathBuf::from(vault::vault_real_python(path));
        self.files.iter().any(|item| item == &path)
    }

    fn secret_bearing(&self, path: &Path) -> bool {
        if let Some(record) = self.record(path) {
            if !record.raw.is_empty() || !record.error {
                return visibility::secret_bearing(&record.raw);
            }
        }
        fs::read(path).map(|raw| visibility::secret_bearing(&raw)).unwrap_or(true)
    }

    fn sensitivity(&mut self, path: &Path) -> String {
        self.load(path);
        match self.field(path, "brain_sensitivity").or_else(|| self.field(path, "sensitivity")) {
            None | Some(Value::Null) => "internal".into(),
            Some(Value::Text(text)) => text.clone(),
            Some(_) => "invalid".into(),
        }
    }

    fn identity_refs(&mut self, path: &Path, name: &str) -> Option<Vec<String>> {
        self.load(path);
        let value = self.field(path, name).cloned();
        split_refs(value.as_ref()).ok()
    }

    fn share_field(&mut self, path: &Path, name: &str) -> Option<String> {
        self.load(path);
        match self.field(path, name) {
            None | Some(Value::Null) => None,
            Some(Value::Text(text)) => Some(text.clone()),
            Some(Value::Bool(flag)) => Some(if *flag { "true".into() } else { "false".into() }),
            Some(other) => Some(other.py_str()),
        }
    }

    pub(crate) fn visible(&mut self, path: &Path, strict_principal: bool) -> bool {
        let path = PathBuf::from(vault::vault_real_python(path));
        if !self.in_files(&path) {
            return false;
        }
        self.load(&path);
        if self.record(&path).map(|record| record.error).unwrap_or(true) {
            return false;
        }
        let strict = std::env::var("MEMTHENA_STRICT_PRINCIPAL").ok().as_deref() == Some("1");
        if !self.share_disclosed(&path, strict) {
            return false;
        }
        if self.sensitivity(&path) != "internal" {
            return false;
        }
        let Some(scoped) = self.identity_refs(&path, "brain_principal") else {
            return false;
        };
        let Some(audience) = self.identity_refs(&path, "brain_audience") else {
            return false;
        };
        if !self.identity_disclosed(&path, &scoped, &audience, strict) {
            return false;
        }
        !(strict_principal && self.principal.is_empty() && (!scoped.is_empty() || !audience.is_empty() || self.secret_bearing(&path)))
    }

    fn share_disclosed(&mut self, path: &Path, strict: bool) -> bool {
        let who = self.principal.clone();
        let mut share = share_text(self.share_field(path, "brain_share_scope").as_deref());
        let mut owner: Option<String> = None;
        if share.is_empty() || share == "all-agents" {
            if who.is_empty() && !strict {
                return true;
            }
            if !owner_only(&share_text(self.share_field(path, "brain_owner_only").as_deref())) {
                let sensitivity = share_text(self.share_field(path, "brain_sensitivity").as_deref());
                if share.is_empty() || sensitivity != "private" {
                    return true;
                }
            }
            if share.is_empty() {
                owner = Some(std::env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default());
            }
            share = "this-owner".into();
        }
        if share != "this-owner" && share != "this-agent" {
            return false;
        }
        let owner = owner.unwrap_or_else(|| share_text(self.share_field(path, "brain_share_owner").as_deref()));
        if !who.is_empty() {
            if owner.is_empty() || who != owner {
                return false;
            }
        } else if strict {
            return false;
        }
        if share != "this-agent" {
            return true;
        }
        let want = ascii_lower(&share_text(self.share_field(path, "brain_share_agent").as_deref()));
        let have = ascii_lower(&std::env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default());
        !want.is_empty() && !have.is_empty() && want == have
    }

    fn identity_disclosed(&mut self, path: &Path, scoped: &[String], audience: &[String], strict: bool) -> bool {
        let who = self.principal.clone();
        if who.is_empty() && !strict {
            return true;
        }
        if self.secret_bearing(path) {
            let owner = std::env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default();
            return !who.is_empty() && !owner.is_empty() && who == owner;
        }
        if scoped.is_empty() && audience.is_empty() {
            return self.share_field(path, "brain_sensitivity").unwrap_or_default() != "private";
        }
        if who.is_empty() {
            return false;
        }
        scoped.iter().any(|item| item == &who) || audience.iter().any(|item| item == &who)
    }

    pub(crate) fn effective(&mut self, path: &Path) -> bool {
        let path = PathBuf::from(vault::vault_real_python(path));
        if !self.in_files(&path) {
            return false;
        }
        self.load(&path);
        if self.record(&path).map(|record| record.error).unwrap_or(true) {
            return false;
        }
        let stem = path.file_stem().and_then(|name| name.to_str()).unwrap_or("");
        if self.root.join("okf").join("retractions").join(format!("{stem}.md")).is_file() {
            return false;
        }
        let status = match self.field(&path, "status") {
            None => "stable".to_string(),
            Some(Value::Text(text)) => text.clone(),
            Some(_) => return false,
        };
        let review = match self.field(&path, "brain_review_state").or_else(|| self.field(&path, "review_state")) {
            None => String::new(),
            Some(Value::Text(text)) => text.clone(),
            Some(_) => return false,
        };
        let status = status.trim().to_ascii_lowercase();
        let review = review.trim().to_ascii_lowercase();
        if status == "deprecated" {
            return false;
        }
        if !status.is_empty() && status != "draft" && status != "stable" {
            return false;
        }
        if !review.is_empty() {
            return review == "approved";
        }
        status.is_empty() || status == "stable"
    }

    pub(crate) fn canonical_ref(&mut self, reference: &str) -> Option<PathBuf> {
        let (text, error) = safe_ref(reference);
        if let Some(error) = error {
            self.ref_errors.insert(reference.trim().to_string(), error);
            return None;
        }
        if let Some(found) = self.ref_cache.get(&text) {
            return found.clone();
        }
        let candidate = PathBuf::from(vault::vault_real_python(&self.root.join(&text)));
        if candidate.starts_with(&self.root) && self.in_files(&candidate) {
            self.ref_cache.insert(text, Some(candidate.clone()));
            return Some(candidate);
        }
        let wanted = text.strip_suffix(".md").unwrap_or(&text).to_string();
        let (by_key, by_stem) = self.ref_lookup();
        let mut positions = by_key.get(&text).cloned().unwrap_or_default();
        for index in by_stem.get(&wanted).cloned().unwrap_or_default() {
            if !positions.contains(&index) {
                positions.push(index);
            }
        }
        positions.sort_unstable();
        let result = if positions.len() == 1 { Some(self.files[positions[0]].clone()) } else { None };
        self.ref_cache.insert(text.clone(), result.clone());
        if result.is_none() {
            self.ref_errors.insert(
                text,
                if positions.len() > 1 { "ambiguous-reference".into() } else { "missing-reference".into() },
            );
        }
        result
    }

    fn ref_lookup(&mut self) -> (HashMap<String, Vec<usize>>, HashMap<String, Vec<usize>>) {
        let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_stem: HashMap<String, Vec<usize>> = HashMap::new();
        let files = self.files.clone();
        for (index, path) in files.iter().enumerate() {
            self.load(path);
            let rel = self.relative(path);
            let stem = path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string();
            let mut keys = vec![rel.clone(), format!("{rel}.md"), stem.clone()];
            for key in ["brain_claim_id", "brain_procedure_id", "brain_reference_id", "brain_topic_id"] {
                if let Some(ids) = self.identity_refs(path, key) {
                    keys.extend(ids);
                }
            }
            for key in keys {
                let bucket = by_key.entry(key).or_default();
                if bucket.last() != Some(&index) {
                    bucket.push(index);
                }
            }
            by_stem.entry(stem).or_default().push(index);
        }
        (by_key, by_stem)
    }

    fn targets(&mut self, path: &Path, field: &str) -> Result<Vec<PathBuf>, ()> {
        self.load(path);
        let raw = self.field(path, field).cloned();
        if let Some(value) = &raw {
            let values = match value {
                Value::List(items) => items.clone(),
                other => vec![other.clone()],
            };
            if values.is_empty() || values.iter().any(|item| !matches!(item, Value::Text(text) if !text.trim().is_empty())) {
                return Err(());
            }
        }
        let refs = split_refs(raw.as_ref()).map_err(|_| ())?;
        let mut targets = Vec::new();
        for reference in refs {
            let Some(target) = self.canonical_ref(&reference) else {
                return Err(());
            };
            if !targets.iter().any(|item| item == &target) {
                targets.push(target);
            }
        }
        targets.sort_by(|a, b| self.relative(a).cmp(&self.relative(b)));
        Ok(targets)
    }

    fn temporal(&mut self, path: &Path) -> (String, String) {
        self.load(path);
        let start = match self.field(path, "brain_valid_from") {
            Some(Value::Text(text)) => text.clone(),
            _ => return ("unknown-validity".into(), "validity-not-declared".into()),
        };
        let end = match self.field(path, "brain_valid_to") {
            Some(Value::Text(text)) => text.clone(),
            _ => return ("unknown-validity".into(), "validity-not-declared".into()),
        };
        let (Some(start), Some(end)) = (parse_instant(&start), parse_instant(&end)) else {
            return ("unknown-validity".into(), "invalid-validity".into());
        };
        if start >= end {
            return ("unknown-validity".into(), "invalid-validity".into());
        }
        if start <= self.as_of && self.as_of < end {
            ("current".into(), "within-validity".into())
        } else {
            ("historical".into(), "outside-validity".into())
        }
    }

    fn current_successors(&mut self, path: &Path) -> Vec<PathBuf> {
        let path = PathBuf::from(vault::vault_real_python(path));
        let files = self.files.clone();
        let mut successors = Vec::new();
        for candidate in files {
            if candidate == path || !self.effective(&candidate) || !self.visible(&candidate, true) {
                continue;
            }
            let mut related = self.targets(&candidate, "brain_supersedes").unwrap_or_default();
            if let Ok(extra) = self.targets(&candidate, "brain_version_of") {
                related.extend(extra);
            } else {
                continue;
            }
            if self.targets(&candidate, "brain_supersedes").is_err() {
                continue;
            }
            if !related.iter().any(|item| item == &path) {
                continue;
            }
            if self.temporal(&candidate).0 == "current" {
                successors.push(candidate);
            }
        }
        successors.sort_by(|a, b| self.relative(a).cmp(&self.relative(b)));
        successors.dedup();
        successors
    }

    fn resolve(&mut self, path: &Path, stack: &[String], depth: i32) -> Resolution {
        let path = PathBuf::from(vault::vault_real_python(path));
        let rel = if self.in_files(&path) { self.relative(&path) } else { String::new() };
        if depth >= 32 {
            return Resolution { state: "invalid-cycle".into(), reason: "lineage-hop-limit".into(), effective_ref: rel };
        }
        if stack.iter().any(|item| item == &rel) {
            return Resolution { state: "invalid-cycle".into(), reason: "dependency-cycle".into(), effective_ref: rel };
        }
        if !self.in_files(&path) {
            return Resolution { state: "unresolved-dependency".into(), reason: "missing".into(), effective_ref: rel };
        }
        self.load(&path);
        if self.record(&path).map(|record| record.error).unwrap_or(true) {
            return Resolution { state: "unresolved-dependency".into(), reason: "malformed-record".into(), effective_ref: rel };
        }
        if !self.visible(&path, true) {
            return Resolution { state: "unresolved-inaccessible".into(), reason: "not-visible".into(), effective_ref: rel };
        }
        if !self.effective(&path) {
            let status = self.status_value(&path);
            let superseded = match self.field(&path, "superseded_by") {
                Some(Value::Text(text)) => text.trim().to_string(),
                _ => String::new(),
            };
            if status == "deprecated" && !superseded.is_empty() {
                let okf_root = if self.root.join("okf").is_dir() { self.root.join("okf") } else { self.root.clone() };
                let (kind, target) = resolve_okf_path(&superseded, &path, &okf_root, bundle_version(&okf_root).as_deref());
                if (kind == "bundle" || kind == "v02-fallback") && target.is_some() {
                    let target = PathBuf::from(vault::vault_real_python(target.as_ref().unwrap()));
                    if self.in_files(&target) && target != path {
                        let mut next = stack.to_vec();
                        next.push(rel.clone());
                        let rep = self.resolve(&target, &next, depth + 1);
                        if rep.state == "current" || rep.state == "unknown-validity" || (rep.state == "historical" && rep.reason == "superseded") {
                            let effective = if rep.effective_ref.is_empty() { self.relative(&target) } else { rep.effective_ref };
                            return Resolution { state: "historical".into(), reason: "superseded".into(), effective_ref: effective };
                        }
                    }
                }
            }
            return Resolution { state: "historical".into(), reason: "not-effective".into(), effective_ref: rel };
        }
        let (temporal, temporal_reason) = self.temporal(&path);
        if temporal == "historical" {
            return Resolution { state: "historical".into(), reason: temporal_reason, effective_ref: rel };
        }
        let mut next = stack.to_vec();
        next.push(rel.clone());
        let conflicts = match self.targets(&path, "brain_conflicts") {
            Ok(targets) => targets,
            Err(()) => return Resolution { state: "unresolved-conflict".into(), reason: "malformed-conflict".into(), effective_ref: rel },
        };
        for target in conflicts {
            if !self.visible(&target, true) {
                return Resolution { state: "unresolved-inaccessible".into(), reason: "conflict-not-visible".into(), effective_ref: rel };
            }
            if !self.effective(&target) {
                continue;
            }
            let target_temporal = self.temporal(&target).0;
            if target_temporal == "current" {
                return Resolution { state: "unresolved-conflict".into(), reason: "explicit-conflict".into(), effective_ref: rel };
            }
            if target_temporal == "unknown-validity" {
                return Resolution { state: "unresolved-conflict".into(), reason: "unknown-validity-conflict".into(), effective_ref: rel };
            }
        }
        for field in ["brain_supersedes", "brain_version_of"] {
            let targets = match self.targets(&path, field) {
                Ok(targets) => targets,
                Err(()) => return Resolution { state: "unresolved-dependency".into(), reason: "malformed-lineage".into(), effective_ref: rel },
            };
            for target in targets {
                if !self.visible(&target, true) {
                    return Resolution { state: "unresolved-inaccessible".into(), reason: "lineage-not-visible".into(), effective_ref: rel };
                }
                if !self.effective(&target) {
                    return Resolution { state: "unresolved-dependency".into(), reason: "lineage-not-effective".into(), effective_ref: rel };
                }
            }
        }
        let successors = self.current_successors(&path);
        if successors.len() > 1 {
            return Resolution { state: "unresolved-conflict".into(), reason: "ambiguous-successor".into(), effective_ref: rel };
        }
        if let Some(successor) = successors.first() {
            let resolved = self.resolve(successor, &next, depth + 1);
            if resolved.state == "invalid-cycle" {
                let reason = if resolved.reason == "lineage-hop-limit" { "lineage-hop-limit" } else { "successor-cycle" };
                return Resolution { state: "invalid-cycle".into(), reason: reason.into(), effective_ref: rel };
            }
            if matches!(resolved.state.as_str(), "unresolved-conflict" | "unresolved-dependency" | "unresolved-inaccessible") {
                return Resolution {
                    state: resolved.state,
                    reason: format!("successor-{}", resolved.reason),
                    effective_ref: rel,
                };
            }
            let effective = if resolved.effective_ref.is_empty() { self.relative(successor) } else { resolved.effective_ref };
            return Resolution { state: "historical".into(), reason: "superseded".into(), effective_ref: effective };
        }
        match self.field(&path, "brain_state_key") {
            Some(Value::Text(_)) | None | Some(Value::Null) => {}
            Some(_) => return Resolution { state: "unresolved-conflict".into(), reason: "invalid-state-key".into(), effective_ref: rel },
        }
        let state_key = match self.field(&path, "brain_state_key") {
            Some(Value::Text(text)) => text.trim().to_string(),
            _ => String::new(),
        };
        if !state_key.is_empty() {
            let files = self.files.clone();
            for other in files {
                if other == path || !self.visible(&other, true) || !self.effective(&other) {
                    continue;
                }
                self.load(&other);
                let other_key = match self.field(&other, "brain_state_key") {
                    Some(Value::Text(text)) => text.trim().to_string(),
                    _ => continue,
                };
                if other_key != state_key {
                    continue;
                }
                let other_temporal = self.temporal(&other).0;
                if other_temporal == "unknown-validity" {
                    return Resolution { state: "unresolved-conflict".into(), reason: "unknown-validity-state-record".into(), effective_ref: rel };
                }
                if other_temporal != "current" {
                    continue;
                }
                let other_successors = self.current_successors(&other);
                if other_successors.len() > 1 {
                    return Resolution { state: "unresolved-conflict".into(), reason: "ambiguous-successor".into(), effective_ref: rel };
                }
                if other_successors.is_empty() {
                    return Resolution { state: "unresolved-conflict".into(), reason: "multiple-active-state-records".into(), effective_ref: rel };
                }
            }
        }
        let dependencies = match self.targets(&path, "brain_depends_on") {
            Ok(targets) => targets,
            Err(()) => return Resolution { state: "unresolved-dependency".into(), reason: "malformed-dependency".into(), effective_ref: rel },
        };
        for target in dependencies {
            if !self.visible(&target, true) {
                return Resolution { state: "unresolved-inaccessible".into(), reason: "dependency-not-visible".into(), effective_ref: rel };
            }
            if !self.effective(&target) {
                return Resolution { state: "unresolved-dependency".into(), reason: "dependency-not-effective".into(), effective_ref: rel };
            }
            let dependency = self.resolve(&target, &next, depth + 1);
            if dependency.state != "current" {
                if dependency.state == "invalid-cycle" {
                    return Resolution {
                        state: "invalid-cycle".into(),
                        reason: format!("dependency-{}", dependency.reason),
                        effective_ref: rel,
                    };
                }
                return Resolution {
                    state: "unresolved-dependency".into(),
                    reason: format!("dependency-{}", dependency.state),
                    effective_ref: rel,
                };
            }
        }
        if temporal == "unknown-validity" {
            return Resolution { state: temporal, reason: temporal_reason, effective_ref: rel };
        }
        Resolution { state: "current".into(), reason: "effective".into(), effective_ref: rel }
    }

    fn status_value(&mut self, path: &Path) -> String {
        self.load(path);
        match self.field(path, "status") {
            None => "stable".into(),
            Some(value) if value.absent() => "stable".into(),
            Some(value) => value.scalar_text(),
        }
    }

    fn dependency_snapshot(&mut self, references: &str) -> Json {
        if !self.as_of_error.is_empty() {
            return snapshot_failure("unresolved-dependency", &self.as_of_error);
        }
        let refs = match split_refs(Some(&Value::Text(references.to_string()))) {
            Ok(refs) => refs,
            Err(()) => return snapshot_failure("unresolved-dependency", "malformed-reference"),
        };
        let mut roots = Vec::new();
        for reference in refs {
            let Some(target) = self.canonical_ref(&reference) else {
                let reason = self.ref_errors.get(reference.trim()).cloned().unwrap_or_else(|| "dependency-missing".into());
                let state = if reason == "path-escape" { "unresolved-inaccessible" } else { "unresolved-dependency" };
                return snapshot_failure(state, &reason);
            };
            if !roots.iter().any(|item| item == &target) {
                roots.push(target);
            }
        }
        if roots.is_empty() {
            return Json::Obj(vec![
                ("hashes".into(), Json::Arr(Vec::new())),
                ("hashes_wire".into(), Json::Str("none".into())),
                ("node_count".into(), Json::Int(0)),
                ("reason".into(), Json::Str("no-dependencies".into())),
                ("refs".into(), Json::Arr(Vec::new())),
                ("refs_wire".into(), Json::Str("none".into())),
                ("snapshot_hash".into(), Json::Str(vault::hex_sha256(b"none|none"))),
                ("state".into(), Json::Str("none".into())),
            ]);
        }
        let mut records: HashMap<String, Json> = HashMap::new();
        let mut visited = Vec::new();
        for root in roots {
            if let Some(failure) = self.walk_snapshot(&root, &[], 0, &mut records, &mut visited) {
                return failure;
            }
        }
        let mut keys: Vec<String> = records.keys().cloned().collect();
        keys.sort();
        let mut ordered = Vec::new();
        let mut ref_names = Vec::new();
        let mut wire = Vec::new();
        for key in keys {
            let record = records.get(&key).unwrap().clone();
            if let Json::Obj(fields) = &record {
                let get = |name: &str| fields.iter().find(|(key, _)| key == name).and_then(|(_, value)| value.as_str()).unwrap_or("").to_string();
                ref_names.push(Json::Str(get("ref")));
                wire.push(format!(
                    "{}={}|state={}|effective={}|state_key={}",
                    get("ref"),
                    get("hash"),
                    get("state"),
                    get("effective_ref"),
                    get("state_key")
                ));
            }
            ordered.push(record);
        }
        let refs_wire = if ref_names.is_empty() {
            "none".into()
        } else {
            ref_names.iter().filter_map(|item| item.as_str()).collect::<Vec<_>>().join(",")
        };
        let hashes_wire = if wire.is_empty() { "none".into() } else { wire.join(";") };
        let snapshot = vault::hex_sha256(format!("{refs_wire}|{hashes_wire}").as_bytes());
        let count = ordered.len() as i64;
        Json::Obj(vec![
            ("hashes".into(), Json::Arr(ordered)),
            ("hashes_wire".into(), Json::Str(hashes_wire)),
            ("node_count".into(), Json::Int(count)),
            ("reason".into(), Json::Str("effective".into())),
            ("refs".into(), Json::Arr(ref_names)),
            ("refs_wire".into(), Json::Str(refs_wire)),
            ("snapshot_hash".into(), Json::Str(snapshot)),
            ("state".into(), Json::Str("current".into())),
        ])
    }

    fn walk_snapshot(
        &mut self,
        path: &Path,
        stack: &[String],
        depth: i32,
        records: &mut HashMap<String, Json>,
        visited: &mut Vec<PathBuf>,
    ) -> Option<Json> {
        if depth >= 32 {
            return Some(snapshot_failure("invalid-cycle", "dependency-lineage-hop-limit"));
        }
        if visited.len() >= 128 && !visited.iter().any(|item| item == path) {
            return Some(snapshot_failure("unresolved-dependency", "dependency-node-limit"));
        }
        if !self.in_files(path) {
            return Some(snapshot_failure("unresolved-dependency", "dependency-missing"));
        }
        let rel = self.relative(path);
        if stack.iter().any(|item| item == &rel) {
            return Some(snapshot_failure("invalid-cycle", "dependency-cycle"));
        }
        if visited.iter().any(|item| item == path) {
            return None;
        }
        let resolution = self.resolve(path, stack, depth);
        if resolution.state != "current" {
            return Some(snapshot_failure(&resolution.state, &format!("dependency-{}", resolution.reason)));
        }
        visited.push(path.to_path_buf());
        self.load(path);
        match self.field(path, "brain_state_key") {
            Some(Value::Text(_)) | None | Some(Value::Null) => {}
            Some(_) => return Some(snapshot_failure("unresolved-conflict", "invalid-state-key")),
        }
        let state_key = match self.field(path, "brain_state_key") {
            Some(Value::Text(text)) => text.trim().to_string(),
            _ => String::new(),
        };
        let hash = fs::read(path).map(|raw| vault::hex_sha256(&raw)).unwrap_or_default();
        records.insert(
            rel.clone(),
            Json::Obj(vec![
                ("effective_ref".into(), Json::Str(resolution.effective_ref)),
                ("hash".into(), Json::Str(hash)),
                ("ref".into(), Json::Str(rel.clone())),
                ("state".into(), Json::Str(resolution.state)),
                ("state_key".into(), Json::Str(state_key)),
            ]),
        );
        let mut next = stack.to_vec();
        next.push(rel);
        let dependencies = match self.targets(path, "brain_depends_on") {
            Ok(targets) => targets,
            Err(()) => return Some(snapshot_failure("unresolved-dependency", "malformed-dependency")),
        };
        for target in dependencies {
            if let Some(failure) = self.walk_snapshot(&target, &next, depth + 1, records, visited) {
                return Some(failure);
            }
        }
        for target in self.current_successors(path) {
            if let Some(failure) = self.walk_snapshot(&target, &next, depth + 1, records, visited) {
                return Some(failure);
            }
        }
        None
    }

    fn lifecycle_bundle(&mut self, root_file: &Path, extra: &[PathBuf], max_records: i64) -> Json {
        let record_limit = max_records.clamp(0, 20);
        let mut requested = vec![root_file.to_path_buf()];
        requested.extend(extra.iter().cloned());
        let mut roots = Vec::new();
        for candidate in requested {
            let resolved = PathBuf::from(vault::vault_real_python(&candidate));
            if self.in_files(&resolved) && !roots.iter().any(|item| item == &resolved) && self.visible(&resolved, true) {
                roots.push(resolved);
            }
        }
        let root_limit_hit = roots.len() > 20;
        if root_limit_hit {
            roots.truncate(20);
        }
        let bounds = Json::Obj(vec![
            ("max_depth".into(), Json::Int(8)),
            ("max_records".into(), Json::Int(record_limit)),
            ("max_roots".into(), Json::Int(20)),
            ("max_visited".into(), Json::Int(128)),
        ]);
        let mut result_warnings: Vec<String> = Vec::new();
        let mut incomplete = false;
        if !self.as_of_error.is_empty() {
            let mut fields = bundle_base(record_limit, &bounds);
            if !roots.is_empty() {
                fields.push(("root_refs".into(), Json::Arr(roots.iter().map(|root| Json::Str(self.relative(root))).collect())));
            }
            set_field(&mut fields, "warnings", Json::Arr(vec![Json::Str(self.as_of_error.clone())]));
            set_field(&mut fields, "incomplete", Json::Bool(true));
            set_field(&mut fields, "resolution", Json::Str("incomplete".into()));
            return Json::Obj(sorted(fields));
        }
        if roots.is_empty() {
            let mut fields = bundle_base(record_limit, &bounds);
            set_field(&mut fields, "resolution", Json::Str("hidden".into()));
            return Json::Obj(sorted(fields));
        }
        if root_limit_hit {
            result_warnings.push("root-bound".into());
            incomplete = true;
        }
        let mut reverse: HashMap<PathBuf, Vec<(String, PathBuf)>> = HashMap::new();
        let mut hidden_reverse: Vec<PathBuf> = Vec::new();
        let files = self.files.clone();
        for candidate in &files {
            let candidate_visible = self.visible(candidate, true);
            for (field, _, reverse_name) in RELATIONS {
                let Ok(targets) = self.targets(candidate, field) else {
                    continue;
                };
                for target in targets {
                    if candidate_visible && self.visible(&target, true) {
                        reverse.entry(target).or_default().push((reverse_name.to_string(), candidate.clone()));
                    } else if self.visible(&target, true) && !hidden_reverse.iter().any(|item| item == &target) {
                        hidden_reverse.push(target);
                    }
                }
            }
        }
        for edges in reverse.values_mut() {
            edges.sort_by(|a, b| a.0.cmp(&b.0).then(self.relative(&a.1).cmp(&self.relative(&b.1))));
            edges.dedup();
        }
        let mut visited: Vec<PathBuf> = Vec::new();
        let mut records: HashMap<String, BundleRecord> = HashMap::new();
        let mut budget = 0i64;
        let mut bundles = Vec::new();
        for root in &roots {
            let before = visited.clone();
            let mut bundle_keys = Vec::new();
            if !self.visible(root, true) {
                continue;
            }
            self.walk_bundle(
                root,
                0,
                &[],
                &[],
                &[],
                true,
                record_limit,
                &reverse,
                &hidden_reverse,
                &mut visited,
                &mut records,
                &mut budget,
                &mut result_warnings,
                &mut incomplete,
                &mut bundle_keys,
            );
            bundle_keys.sort();
            let bundle_records = bundle_keys.iter().filter_map(|key| records.get(key).map(BundleRecord::json)).collect();
            let mut warnings = result_warnings.clone();
            warnings.sort();
            warnings.dedup();
            bundles.push(Json::Obj(sorted(vec![
                ("bounds".into(), bounds.clone()),
                ("incomplete".into(), Json::Bool(incomplete)),
                ("max_depth".into(), Json::Int(8)),
                ("max_records".into(), Json::Int(record_limit)),
                ("max_visited".into(), Json::Int(128)),
                ("records".into(), Json::Arr(bundle_records)),
                ("resolution".into(), Json::Str(if incomplete { "incomplete".into() } else { "complete".into() })),
                ("root_ref".into(), Json::Str(self.relative(root))),
                ("schema".into(), Json::Str("llm-brain.lifecycle-bundle.v1".into())),
                ("visited_count".into(), Json::Int(visited.iter().filter(|item| !before.iter().any(|seen| seen == *item)).count() as i64)),
                ("warnings".into(), Json::Arr(warnings.into_iter().map(Json::Str).collect())),
            ])));
        }
        let mut keys: Vec<String> = records.keys().cloned().collect();
        keys.sort();
        result_warnings.sort();
        result_warnings.dedup();
        let mut fields = bundle_base(record_limit, &bounds);
        fields.push(("root_refs".into(), Json::Arr(roots.iter().map(|root| Json::Str(self.relative(root))).collect())));
        set_field(&mut fields, "records", Json::Arr(keys.iter().filter_map(|key| records.get(key).map(BundleRecord::json)).collect()));
        set_field(&mut fields, "warnings", Json::Arr(result_warnings.into_iter().map(Json::Str).collect()));
        set_field(&mut fields, "incomplete", Json::Bool(incomplete));
        set_field(&mut fields, "visited_count", Json::Int(visited.len() as i64));
        set_field(&mut fields, "resolution", Json::Str(if incomplete { "incomplete".into() } else { "complete".into() }));
        if roots.len() > 1 {
            fields.push(("evidence_bundles".into(), Json::Arr(bundles)));
        }
        Json::Obj(sorted(fields))
    }

    fn walk_bundle(
        &mut self,
        path: &Path,
        depth: i32,
        roles: &[String],
        relations: &[String],
        stack: &[PathBuf],
        is_root: bool,
        record_limit: i64,
        reverse: &HashMap<PathBuf, Vec<(String, PathBuf)>>,
        hidden_reverse: &[PathBuf],
        visited: &mut Vec<PathBuf>,
        records: &mut HashMap<String, BundleRecord>,
        budget: &mut i64,
        warnings: &mut Vec<String>,
        incomplete: &mut bool,
        bundle_keys: &mut Vec<String>,
    ) {
        let path = PathBuf::from(vault::vault_real_python(path));
        if depth > 8 {
            warn(warnings, incomplete, "depth-bound", true);
            return;
        }
        if !self.in_files(&path) || self.record(&path).map(|record| record.error).unwrap_or(true) {
            self.load(&path);
            if !self.in_files(&path) || self.record(&path).map(|record| record.error).unwrap_or(true) {
                warn(warnings, incomplete, "unresolved-relation", true);
                return;
            }
        }
        if !self.visible(&path, true) {
            warn(warnings, incomplete, "hidden-relation", true);
            return;
        }
        let already = visited.iter().any(|item| item == &path);
        if already {
            if !is_root {
                self.add_record(&path, roles, relations, record_limit, records, budget, warnings, incomplete, bundle_keys);
            }
            return;
        }
        if stack.iter().any(|item| item == &path) {
            warn(warnings, incomplete, "cycle", true);
            return;
        }
        if visited.len() >= 128 {
            warn(warnings, incomplete, "visited-bound", true);
            return;
        }
        visited.push(path.clone());
        self.load(&path);
        if !is_root {
            self.add_record(&path, roles, relations, record_limit, records, budget, warnings, incomplete, bundle_keys);
            if *budget >= record_limit {
                let has_relation = RELATIONS.iter().any(|(field, _, _)| match self.field(&path, field) {
                    None | Some(Value::Null) => false,
                    Some(Value::Text(text)) => !text.is_empty(),
                    Some(Value::List(items)) => !items.is_empty(),
                    Some(_) => true,
                });
                if has_relation {
                    warn(warnings, incomplete, "record-bound", true);
                }
                return;
            }
        }
        let mut next = stack.to_vec();
        next.push(path.clone());
        for (field, forward, _) in RELATIONS {
            let targets = match self.targets(&path, field) {
                Ok(targets) => targets,
                Err(()) => {
                    warn(warnings, incomplete, "unresolved-relation", true);
                    continue;
                }
            };
            for target in targets {
                if !self.visible(&target, true) {
                    warn(warnings, incomplete, "hidden-relation", true);
                    continue;
                }
                if depth >= 8 {
                    warn(warnings, incomplete, "depth-bound", true);
                    continue;
                }
                self.walk_bundle(
                    &target,
                    depth + 1,
                    &[forward.to_string()],
                    &[forward.to_string()],
                    &next,
                    false,
                    record_limit,
                    reverse,
                    hidden_reverse,
                    visited,
                    records,
                    budget,
                    warnings,
                    incomplete,
                    bundle_keys,
                );
            }
        }
        if let Some(edges) = reverse.get(&path).cloned() {
            for (reverse_name, candidate) in edges {
                if depth >= 8 {
                    warn(warnings, incomplete, "depth-bound", true);
                    continue;
                }
                self.walk_bundle(
                    &candidate,
                    depth + 1,
                    &[reverse_name.clone()],
                    &[reverse_name],
                    &next,
                    false,
                    record_limit,
                    reverse,
                    hidden_reverse,
                    visited,
                    records,
                    budget,
                    warnings,
                    incomplete,
                    bundle_keys,
                );
            }
        }
        if hidden_reverse.iter().any(|item| item == &path) {
            warn(warnings, incomplete, "hidden-relation", true);
        }
    }

    fn add_record(
        &mut self,
        path: &Path,
        roles: &[String],
        relations: &[String],
        record_limit: i64,
        records: &mut HashMap<String, BundleRecord>,
        budget: &mut i64,
        warnings: &mut Vec<String>,
        incomplete: &mut bool,
        bundle_keys: &mut Vec<String>,
    ) {
        let rel = self.relative(path);
        if !bundle_keys.iter().any(|item| item == &rel) {
            bundle_keys.push(rel.clone());
        }
        if let Some(existing) = records.get_mut(&rel) {
            existing.roles.extend(roles.iter().cloned());
            existing.relations.extend(relations.iter().cloned());
            existing.roles.sort();
            existing.roles.dedup();
            existing.relations.sort();
            existing.relations.dedup();
            existing.role = existing.roles.first().cloned().unwrap_or_default();
            existing.relation = existing.relations.first().cloned().unwrap_or_default();
            return;
        }
        if *budget >= record_limit {
            warn(warnings, incomplete, "record-bound", true);
            return;
        }
        let Ok(raw) = fs::read(path) else {
            warn(warnings, incomplete, "unresolved-record", true);
            return;
        };
        self.load(path);
        let title = match self.field(path, "title") {
            Some(Value::Text(text)) => text.trim().to_string(),
            _ => String::new(),
        };
        let body = self.record(path).map(|record| record.body.clone()).unwrap_or_default();
        let excerpt = collapse_ws(&body).chars().take(320).collect::<String>();
        let state = self.resolve(path, &[], 0);
        if state.state == "unknown-validity" {
            warn(warnings, incomplete, "unknown-validity", false);
        }
        let mut ordered_roles = roles.to_vec();
        ordered_roles.sort();
        ordered_roles.dedup();
        let mut ordered_relations = relations.to_vec();
        ordered_relations.sort();
        ordered_relations.dedup();
        records.insert(
            rel.clone(),
            BundleRecord {
                role: ordered_roles.first().cloned().unwrap_or_default(),
                relation: ordered_relations.first().cloned().unwrap_or_default(),
                roles: ordered_roles,
                relations: ordered_relations,
                rel,
                effective_ref: if state.effective_ref.is_empty() { self.relative(path) } else { state.effective_ref },
                state: state.state,
                state_reason: state.reason,
                hash: vault::hex_sha256(&raw),
                title,
                excerpt,
            },
        );
        *budget += 1;
    }
}

struct BundleRecord {
    role: String,
    relation: String,
    roles: Vec<String>,
    relations: Vec<String>,
    rel: String,
    effective_ref: String,
    state: String,
    state_reason: String,
    hash: String,
    title: String,
    excerpt: String,
}

impl BundleRecord {
    fn json(&self) -> Json {
        Json::Obj(sorted(vec![
            ("effective_ref".into(), Json::Str(self.effective_ref.clone())),
            ("excerpt".into(), Json::Str(self.excerpt.clone())),
            ("hash".into(), Json::Str(self.hash.clone())),
            ("ref".into(), Json::Str(self.rel.clone())),
            ("relation".into(), Json::Str(self.relation.clone())),
            ("relations".into(), Json::Arr(self.relations.iter().cloned().map(Json::Str).collect())),
            ("role".into(), Json::Str(self.role.clone())),
            ("roles".into(), Json::Arr(self.roles.iter().cloned().map(Json::Str).collect())),
            ("state".into(), Json::Str(self.state.clone())),
            ("state_reason".into(), Json::Str(self.state_reason.clone())),
            ("title".into(), Json::Str(self.title.clone())),
        ]))
    }
}

#[derive(Clone)]
enum Json {
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(text) => Some(text),
            _ => None,
        }
    }

    fn dump(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Int(n) => out.push_str(&n.to_string()),
            Json::Str(text) => write_json_string(text, out),
            Json::Arr(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Obj(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_json_string(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn bundle_base(record_limit: i64, bounds: &Json) -> Vec<(String, Json)> {
    vec![
        ("bounds".into(), bounds.clone()),
        ("incomplete".into(), Json::Bool(false)),
        ("max_depth".into(), Json::Int(8)),
        ("max_records".into(), Json::Int(record_limit)),
        ("max_visited".into(), Json::Int(128)),
        ("records".into(), Json::Arr(Vec::new())),
        ("resolution".into(), Json::Str("complete".into())),
        ("schema".into(), Json::Str("llm-brain.lifecycle-bundle.v1".into())),
        ("visited_count".into(), Json::Int(0)),
        ("warnings".into(), Json::Arr(Vec::new())),
    ]
}

fn set_field(fields: &mut [(String, Json)], key: &str, value: Json) {
    if let Some((_, slot)) = fields.iter_mut().find(|(name, _)| name == key) {
        *slot = value;
    }
}

fn sorted(mut fields: Vec<(String, Json)>) -> Vec<(String, Json)> {
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    fields
}

fn snapshot_failure(state: &str, reason: &str) -> Json {
    Json::Obj(vec![
        ("hashes".into(), Json::Arr(Vec::new())),
        ("hashes_wire".into(), Json::Str("none".into())),
        ("node_count".into(), Json::Int(0)),
        ("reason".into(), Json::Str(reason.into())),
        ("refs".into(), Json::Arr(Vec::new())),
        ("refs_wire".into(), Json::Str("none".into())),
        ("snapshot_hash".into(), Json::Str("none".into())),
        ("state".into(), Json::Str(state.into())),
    ])
}

fn warn(warnings: &mut Vec<String>, incomplete: &mut bool, code: &str, mark: bool) {
    if !warnings.iter().any(|item| item == code) {
        warnings.push(code.to_string());
    }
    if mark {
        *incomplete = true;
    }
}

fn split_refs(value: Option<&Value>) -> Result<Vec<String>, ()> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if matches!(value, Value::Null) {
        return Ok(Vec::new());
    }
    let values = match value {
        Value::List(items) => items.clone(),
        other => vec![other.clone()],
    };
    let mut result = Vec::new();
    for item in values {
        let Value::Text(text) = item else {
            return Err(());
        };
        let comma_parts: Vec<&str> = text.split(',').collect();
        for comma_part in &comma_parts {
            let lines: Vec<&str> = if comma_part.is_empty() { vec![comma_part] } else { comma_part.split('\n').collect() };
            let mut found = false;
            for line in lines {
                let line = line.trim_end_matches('\r').trim();
                if !line.is_empty() {
                    if !result.iter().any(|item| item == line) {
                        result.push(line.to_string());
                    }
                    found = true;
                }
            }
            if !found && comma_parts.len() > 1 {
                return Err(());
            }
        }
    }
    Ok(result)
}

fn safe_ref(reference: &str) -> (String, Option<String>) {
    let mut text = reference.trim().to_string();
    if text.is_empty() {
        return (String::new(), Some("empty-reference".into()));
    }
    if text.contains('\0') || text.contains('\n') || text.contains('\r') || text.contains('\\') {
        return (String::new(), Some("invalid-reference".into()));
    }
    if text.starts_with('/') {
        return (String::new(), Some("path-escape".into()));
    }
    if text.split('/').any(|part| part == "..") {
        return (String::new(), Some("path-escape".into()));
    }
    while let Some(rest) = text.strip_prefix("./") {
        text = rest.to_string();
    }
    (text, None)
}

fn share_text(value: Option<&str>) -> String {
    value.unwrap_or("").trim().trim_matches(|ch| ch == '"' || ch == '\'').trim().to_string()
}

fn owner_only(value: &str) -> bool {
    value.to_ascii_lowercase() == "true"
}

fn ascii_lower(text: &str) -> String {
    text.chars().map(|ch| if ch.is_ascii_uppercase() { ch.to_ascii_lowercase() } else { ch }).collect()
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(ch);
        }
    }
    out
}

fn collect_md(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            collect_md(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            out.push(path);
        }
    }
}

fn parts(path: &Path) -> Vec<String> {
    path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect()
}

fn bundle_version(root: &Path) -> Option<String> {
    let raw = fs::read(root.join("index.md")).ok()?;
    let doc = frontmatter::parse_bytes(&raw).ok()?;
    match doc.get("okf_version") {
        Some(FieldValue::Text(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Some(FieldValue::Int(n)) => Some(n.to_string()),
        Some(FieldValue::Real(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        _ => None,
    }
}

fn resolve_okf_path(value: &str, containing: &Path, root: &Path, version: Option<&str>) -> (&'static str, Option<PathBuf>) {
    let raw = value.trim();
    if raw.is_empty() {
        return ("invalid", None);
    }
    if raw.chars().next().map(|ch| ch.is_ascii_alphabetic()).unwrap_or(false) && raw.contains(':') {
        let scheme = raw.split(':').next().unwrap_or("");
        if scheme.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-')) {
            return ("url", None);
        }
    }
    let target = raw.split('#').next().unwrap_or("");
    if target.is_empty() {
        return ("bundle", Some(containing.to_path_buf()));
    }
    let decoded = percent_decode(target);
    if decoded.contains('\0') {
        return ("invalid", None);
    }
    let root_abs = abspath(root);
    let file_abs = abspath(containing);
    if decoded.starts_with('/') {
        let cand = normpath(&root_abs.join(decoded.trim_start_matches('/')));
        if !inside(&cand, &root_abs) {
            return ("external", None);
        }
        return ("bundle", Some(cand));
    }
    let cand = normpath(&file_abs.parent().unwrap_or(Path::new(".")).join(&decoded));
    if !inside(&cand, &root_abs) {
        return ("external", None);
    }
    if cand.exists() {
        return ("bundle", Some(cand));
    }
    if allow_v02(version) {
        let fallback = normpath(&root_abs.join(&decoded));
        if inside(&fallback, &root_abs) && fallback.exists() {
            return ("v02-fallback", Some(fallback));
        }
    }
    ("bundle", Some(cand))
}

fn inside(candidate: &Path, root: &Path) -> bool {
    let root_real = PathBuf::from(vault::vault_real_python(root));
    let cand = PathBuf::from(vault::vault_real_python(candidate));
    cand == root_real || cand.starts_with(&root_real)
}

fn abspath(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normpath(path)
    } else {
        normpath(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path))
    }
}

fn normpath(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or(""), 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn allow_v02(version: Option<&str>) -> bool {
    let Some(version) = version else {
        return true;
    };
    let mut parts = version.split('.');
    let major = parts.next().and_then(|part| part.parse::<i32>().ok());
    let minor = parts.next().and_then(|part| part.parse::<i32>().ok()).unwrap_or(0);
    match major {
        Some(major) => (major, minor) <= (0, 2),
        None => false,
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs() as i64).unwrap_or(0)
}

fn parse_instant(text: &str) -> Option<i64> {
    let text = text.trim().replace('Z', "+00:00").replace('z', "+00:00");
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
    let second: i64 = second_text.split('.').next()?.parse().ok()?;
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let body = offset.get(1..)?;
    let off_hour: i64 = body.get(0..2)?.parse().ok()?;
    let off_min: i64 = if body.len() >= 5 { body.get(3..5)?.parse().ok()? } else { 0 };
    let days = civil_days(year, month, day)?;
    Some(days * 86400 + hour * 3600 + minute * 60 + second - sign * (off_hour * 3600 + off_min * 60))
}

fn civil_days(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp as u64 + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe as i64 - 719468)
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn fail(message: &str) -> i32 {
    eprintln!("okf:error {message}");
    65
}
