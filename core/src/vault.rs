//! Vault scan, index build, and search over one project directory.

use crate::bm25::{self, LexDoc};
use crate::frontmatter::{self, Document, FieldValue};
use crate::visibility::{self, Caller};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

pub(crate) fn path_parts(path: &Path) -> Vec<String> {
    path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect()
}

pub struct Record {
    pub rel: String,
    pub path: PathBuf,
    pub raw: Vec<u8>,
    pub hash: String,
    pub doc: Option<Document>,
    pub valid: bool,
}

/// Vault-relative path for `file` under `root`.
///
/// Both sides are canonicalised the same way (`fs::canonicalize`), so a
/// symlinked prefix such as macOS `/var` -> `/private/var`, or a doubled
/// slash from `TMPDIR`, cannot make the prefix check fail. The result is
/// then rewritten to the directory entry names, so a case or Unicode
/// spelling of the same file is one identity. Returns `None` when either
/// path cannot be resolved or `file` is not inside `root`. Callers must
/// not fall back to the absolute path.
pub fn vault_real(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    ondisk_spelling(&resolved)
        .unwrap_or(resolved)
        .to_string_lossy()
        .into_owned()
}

fn real_cache() -> &'static Mutex<HashMap<PathBuf, String>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Match lib/vault_path.py vault_real: realpath, then on-disk entry names.
pub fn vault_real_python(path: &Path) -> String {
    if let Ok(cache) = real_cache().lock() {
        if let Some(found) = cache.get(path) {
            return found.clone();
        }
    }
    let resolved = realpath_loose(path);
    let spelled = if resolved.exists() {
        ondisk_spelling(&resolved)
            .unwrap_or(resolved)
            .to_string_lossy()
            .into_owned()
    } else {
        return resolved.to_string_lossy().into_owned();
    };
    if let Ok(mut cache) = real_cache().lock() {
        cache.insert(path.to_path_buf(), spelled.clone());
    }
    spelled
}

pub(crate) fn realpath_loose(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
            std::path::Component::RootDir => resolved.push(component.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            std::path::Component::Normal(part) => {
                resolved.push(part);
                if let Ok(target) = fs::read_link(&resolved) {
                    let base = resolved.parent().unwrap_or(Path::new("/")).to_path_buf();
                    resolved.pop();
                    let next = if target.is_absolute() {
                        target
                    } else {
                        base.join(target)
                    };
                    resolved = realpath_loose(&next);
                }
            }
        }
    }
    resolved
}

pub fn vault_same(left: &Path, right: &Path) -> bool {
    let left_real = vault_real(left);
    let right_real = vault_real(right);
    if left_real == right_real {
        return true;
    }
    same_file(Path::new(&left_real), Path::new(&right_real))
}

pub fn vault_rel(root: &Path, file: &Path) -> Option<String> {
    let root = ondisk_spelling(&fs::canonicalize(root).ok()?)?;
    let file = ondisk_spelling(&fs::canonicalize(file).ok()?)?;
    let rel = file.strip_prefix(&root).ok()?;
    let text = rel.to_string_lossy().replace('\\', "/");
    if text.is_empty() || text.starts_with('/') {
        return None;
    }
    Some(text)
}

fn same_file(left: &Path, right: &Path) -> bool {
    let (Ok(left), Ok(right)) = (fs::metadata(left), fs::metadata(right)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        left.len() == right.len() && left.modified().ok() == right.modified().ok()
    }
}

struct DirNames {
    modified: Option<SystemTime>,
    names: HashSet<std::ffi::OsString>,
}

fn dir_name_cache() -> &'static Mutex<HashMap<PathBuf, DirNames>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, DirNames>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_dir_has(directory: &Path, part: &std::ffi::OsStr, refresh: bool) -> Option<bool> {
    let modified = fs::metadata(directory).ok().and_then(|meta| meta.modified().ok());
    if !refresh {
        if let Ok(cache) = dir_name_cache().lock() {
            if let Some(found) = cache.get(directory) {
                if found.modified == modified {
                    return Some(found.names.contains(part));
                }
            }
        }
    }
    let mut names = HashSet::new();
    for entry in fs::read_dir(directory).ok()?.flatten() {
        names.insert(entry.file_name());
    }
    let present = names.contains(part);
    if let Ok(mut cache) = dir_name_cache().lock() {
        cache.insert(directory.to_path_buf(), DirNames { modified, names });
    }
    Some(present)
}

fn entry_name(directory: &Path, part: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    // Exact spelling wins. Directory listings are cached for the command so a
    // large parent is not rescanned on every vault path lookup. Case aliases
    // are checked only when that exact name is absent.
    let candidate = directory.join(part);
    if cached_dir_has(directory, part, false) == Some(true) && fs::symlink_metadata(&candidate).is_ok() {
        return Some(part.to_os_string());
    }
    if cached_dir_has(directory, part, true)? && fs::symlink_metadata(&candidate).is_ok() {
        return Some(part.to_os_string());
    }
    let mut alias = None;
    let mut aliases = 0usize;
    for entry in fs::read_dir(directory).ok()?.flatten() {
        let name = entry.file_name();
        if same_file(&candidate, &entry.path()) {
            aliases += 1;
            alias = Some(name);
        }
    }
    if aliases == 1 {
        alias
    } else {
        None
    }
}

fn ondisk_spelling(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            std::path::Component::RootDir => out.push(component.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => return None,
            std::path::Component::Normal(part) => {
                let parent = if out.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    out.as_path()
                };
                let name = entry_name(parent, part)?;
                out.push(name);
            }
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

pub fn canonical_files(project: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let root = project.join("okf");
    walk(&root, &mut out);
    out.sort();
    out
}

/// Same file set as `canonical_files`, with the mtime and size already read
/// during the walk. Search uses this so a freshness check stats each file once.
pub fn canonical_stamps(project: &Path) -> Vec<(String, PathBuf, u64, u64)> {
    let mut out = Vec::new();
    walk_stamps(&project.join("okf"), project, &mut out);
    out.sort_by(|left, right| left.1.cmp(&right.1));
    out
}

fn walk_stamps(dir: &Path, project: &Path, out: &mut Vec<(String, PathBuf, u64, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let path = entry.path();
        if kind.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("retractions") {
                continue;
            }
            walk_stamps(&path, project, out);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".md") || name == "index.md" || name == "log.md" {
            continue;
        }
        let Some(rel) = vault_rel(project, &path) else {
            continue;
        };
        // Freshness compares the content hash. mtime and size are not part of
        // that check, so the walk does not stat each record again.
        out.push((rel, path, 0, 0));
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("retractions") {
                continue;
            }
            walk(&path, out);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".md") || name == "index.md" || name == "log.md" {
            continue;
        }
        out.push(path);
    }
}

pub fn load_records(project: &Path) -> Vec<Record> {
    let paths = canonical_files(project);
    let project = project.to_path_buf();
    map_parallel(paths, |path| {
        let Ok(raw) = fs::read(&path) else {
            return None;
        };
        let Some(rel) = vault_rel(&project, &path) else {
            return None;
        };
        let hash = hex_sha256(&raw);
        let (doc, valid) = match frontmatter::parse_bytes(&raw) {
            Ok(doc) => {
                let type_ok = doc.get("type").map(|v| !v.as_text().is_empty()).unwrap_or(true);
                (Some(doc), type_ok)
            }
            Err(_) => (None, false),
        };
        Some(Record {
            rel,
            path,
            raw,
            hash,
            doc,
            valid,
        })
    })
    .into_iter()
    .flatten()
    .collect()
}

fn map_parallel<T, R, F>(items: Vec<T>, f: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(items.len().max(1));
    if workers <= 1 || items.len() < 32 {
        return items.into_iter().map(f).collect();
    }
    let chunk = items.len().div_ceil(workers);
    let mut chunks = Vec::new();
    let mut rest = items;
    while !rest.is_empty() {
        let tail = rest.split_off(rest.len().min(chunk));
        chunks.push(rest);
        rest = tail;
    }
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in chunks {
            let f = &f;
            handles.push(scope.spawn(move || chunk.into_iter().map(f).collect::<Vec<_>>()));
        }
        let mut out = Vec::new();
        for handle in handles {
            out.extend(handle.join().unwrap_or_default());
        }
        out
    })
}

pub fn hex_sha256(raw: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub struct SearchOpts {
    pub query: String,
    pub principal: String,
    pub strict: bool,
    pub include_proposed: bool,
    pub include_cold: bool,
    pub historical: bool,
    pub topic: String,
    pub as_of: String,
    pub now: String,
    pub profile: String,
    pub hints: Vec<String>,
    pub owner: String,
    pub agent: String,
}

pub fn search(project: &Path, opts: &SearchOpts) -> Vec<(String, f64, String)> {
    let records = load_records(project);
    search_records(project, &records, opts)
}

/// Score an explicit path list the same way `memory_signals bm25` did.
pub fn score_paths(project: &Path, paths: &[PathBuf], query: &str, hints: &[String], profile: &str) -> Vec<(String, f64, String)> {
    let mut docs = Vec::new();
    for path in paths {
        let Ok(raw) = fs::read(path) else {
            continue;
        };
        let Ok(doc) = frontmatter::parse_bytes(&raw) else {
            continue;
        };
        let Some(rel) = vault_rel(project, path) else {
            continue;
        };
        docs.push(bm25::LexDoc {
            rel,
            title: bm25::clean(&doc.text("title")),
            meta: bm25::meta_text(&doc.fields),
            body: doc.body.clone(),
            paths: ref_list(&doc.text("brain_paths")),
            state_key: bm25::clean(&doc.text("brain_state_key")),
            valid_from: doc.text("brain_valid_from"),
            observed_at: doc.text("brain_observed_at"),
        });
    }
    bm25::score(&docs, query, hints, profile)
}

pub fn search_records(project: &Path, records: &[Record], opts: &SearchOpts) -> Vec<(String, f64, String)> {
    let retracted = retracted_ids(project);
    let supersession = supersession_targets(records, &retracted);
    let caller = Caller {
        principal: &opts.principal,
        strict: opts.strict,
        owner: &opts.owner,
        agent: &opts.agent,
    };
    let mut docs = Vec::new();
    for record in records {
        if !eligible(project, record, &retracted, &supersession, opts, &caller) {
            continue;
        }
        let Some(doc) = record.doc.as_ref() else {
            continue;
        };
        docs.push(LexDoc {
            rel: record.rel.clone(),
            title: bm25::clean(&doc.text("title")),
            meta: bm25::meta_text(&doc.fields),
            body: doc.body.clone(),
            paths: ref_list(&doc.text("brain_paths")),
            state_key: bm25::clean(&doc.text("brain_state_key")),
            valid_from: doc.text("brain_valid_from"),
            observed_at: doc.text("brain_observed_at"),
        });
    }
    bm25::score(&docs, &opts.query, &opts.hints, &opts.profile)
}

pub(crate) fn eligible(
    _project: &Path,
    record: &Record,
    retracted: &HashSet<String>,
    supersession: &HashSet<String>,
    opts: &SearchOpts,
    caller: &Caller<'_>,
) -> bool {
    if !record.valid {
        return false;
    }
    let id = record
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if is_retracted(retracted, id) {
        return false;
    }
    let Some(doc) = record.doc.as_ref() else {
        return false;
    };
    if crate::visibility::security_shape_ambiguous(doc) {
        return false;
    }
    let state = doc.text_alias("brain_review_state", "review_state");
    let mut status = doc.text("status").trim().to_ascii_lowercase();
    if status.is_empty() {
        status = "stable".to_string();
    }
    let sensitivity = {
        let value = doc.text_alias("brain_sensitivity", "sensitivity");
        if value.is_empty() {
            "internal".to_string()
        } else {
            value
        }
    };
    if sensitivity == "restricted" {
        return false;
    }
    if state == "superseded" || status == "deprecated" {
        if !opts.historical {
            return false;
        }
    } else if !opts.historical && !opts.include_proposed {
        if status != "draft" && status != "stable" {
            return false;
        }
        if !state.is_empty() {
            if state != "approved" {
                return false;
            }
        } else if status != "stable" {
            return false;
        }
    } else if !opts.include_proposed && !state.is_empty() && state != "approved" {
        return false;
    } else if !opts.include_proposed && state.is_empty() && status != "stable" {
        return false;
    }
    if !opts.historical {
        let base = id.to_string();
        let title = doc.text("title");
        let targets = [
            record.rel.clone(),
            format!("{}.md", record.rel),
            base,
            title,
        ];
        if targets.iter().any(|t| supersession.contains(t)) {
            return false;
        }
    }
    if !opts.include_cold && doc.text("brain_loading_temperature") == "cold" {
        return false;
    }
    if !opts.topic.is_empty() && doc.text_alias("brain_topic_id", "topic_id") != opts.topic {
        return false;
    }
    if !visibility::disclosed(doc, &record.raw, caller) {
        return false;
    }
    temporal(doc, opts)
}

pub(crate) fn eligible_static(
    project: &Path,
    record: &Record,
    retracted: &HashSet<String>,
    supersession: &HashSet<String>,
    opts: &SearchOpts,
    caller: &Caller<'_>,
) -> bool {
    let mut open = SearchOpts {
        query: opts.query.clone(),
        principal: opts.principal.clone(),
        strict: opts.strict,
        include_proposed: opts.include_proposed,
        include_cold: opts.include_cold,
        historical: true,
        topic: opts.topic.clone(),
        as_of: String::new(),
        now: opts.now.clone(),
        profile: opts.profile.clone(),
        hints: opts.hints.clone(),
        owner: opts.owner.clone(),
        agent: opts.agent.clone(),
    };
    // historical with an empty as-of skips the validity window. The caller is
    // never historical on the snapshot path, so superseded records stay out
    // only when opts.historical is false. Apply that check here.
    if !opts.historical {
        let Some(doc) = record.doc.as_ref() else {
            return false;
        };
        let state = doc.text_alias("brain_review_state", "review_state");
        let mut status = doc.text("status").trim().to_ascii_lowercase();
        if status.is_empty() {
            status = "stable".to_string();
        }
        if state == "superseded" || status == "deprecated" {
            return false;
        }
        let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let title = doc.text("title");
        let targets = [record.rel.clone(), format!("{}.md", record.rel), id.to_string(), title];
        if targets.iter().any(|t| supersession.contains(t)) {
            return false;
        }
    }
    open.historical = opts.historical;
    if !opts.historical {
        open.historical = true;
        open.as_of.clear();
    }
    if !eligible(project, record, retracted, supersession, &open, caller) {
        return false;
    }
    let Some(doc) = record.doc.as_ref() else {
        return false;
    };
    let valid_from = doc.text("brain_valid_from");
    let valid_to = doc.text("brain_valid_to");
    if !valid_from.is_empty() && !datetime_ok(&valid_from) {
        return false;
    }
    if !valid_to.is_empty() && !datetime_ok(&valid_to) {
        return false;
    }
    true
}

pub(crate) fn window_open(valid_from: &str, valid_to: &str, opts: &SearchOpts) -> bool {
    if opts.historical && opts.as_of.is_empty() {
        return true;
    }
    let moment = if opts.as_of.is_empty() {
        opts.now.as_str()
    } else {
        opts.as_of.as_str()
    };
    if moment.is_empty() {
        return false;
    }
    if !valid_from.is_empty() && !datetime_ok(valid_from) {
        return false;
    }
    if !valid_to.is_empty() && !datetime_ok(valid_to) {
        return false;
    }
    if !valid_from.is_empty() && valid_from > moment {
        return false;
    }
    if !valid_to.is_empty() && moment >= valid_to {
        return false;
    }
    true
}

pub(crate) fn freshness_after(stale_after: &str) -> String {
    if stale_after.is_empty() {
        return "unspecified".to_string();
    }
    let Some(deadline) = parse_timestamp(stale_after) else {
        return "malformed".to_string();
    };
    if now_stamp() >= stamp_key(deadline) {
        "stale".to_string()
    } else {
        "fresh".to_string()
    }
}

fn temporal(doc: &Document, opts: &SearchOpts) -> bool {
    if opts.historical && opts.as_of.is_empty() {
        return true;
    }
    let moment = if opts.as_of.is_empty() {
        opts.now.as_str()
    } else {
        opts.as_of.as_str()
    };
    if moment.is_empty() {
        return false;
    }
    let valid_from = doc.text("brain_valid_from");
    let valid_to = doc.text("brain_valid_to");
    if !valid_from.is_empty() && !datetime_ok(&valid_from) {
        return false;
    }
    if !valid_to.is_empty() && !datetime_ok(&valid_to) {
        return false;
    }
    if !valid_from.is_empty() && valid_from.as_str() > moment {
        return false;
    }
    if !valid_to.is_empty() && moment >= valid_to.as_str() {
        return false;
    }
    true
}

fn datetime_ok(value: &str) -> bool {
    value.len() == 20
        && value.as_bytes()[4] == b'-'
        && value.as_bytes()[10] == b'T'
        && value.ends_with('Z')
}

pub(crate) fn retracted_ids(project: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    let dir = project.join("okf").join("retractions");
    let Ok(entries) = fs::read_dir(dir) else {
        return ids;
    };
    for entry in entries.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(id) = name.strip_suffix(".md") {
            ids.insert(id.to_ascii_lowercase());
        }
    }
    ids
}

fn is_retracted(retracted: &HashSet<String>, id: &str) -> bool {
    retracted.contains(&id.to_ascii_lowercase())
}

pub(crate) fn supersession_targets(records: &[Record], retracted: &HashSet<String>) -> HashSet<String> {
    let mut out = HashSet::new();
    for record in records {
        let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if is_retracted(retracted, id) {
            continue;
        }
        let Some(doc) = record.doc.as_ref() else {
            continue;
        };
        if !index_effective(doc) {
            continue;
        }
        for item in ref_list(&doc.text("brain_supersedes")) {
            out.insert(item);
        }
    }
    out
}

fn index_effective(doc: &Document) -> bool {
    if crate::visibility::security_shape_ambiguous(doc) {
        return false;
    }
    let state = doc.text_alias("brain_review_state", "review_state");
    let mut status = doc.text("status").trim().to_ascii_lowercase();
    if status.is_empty() {
        status = "stable".to_string();
    }
    if status == "deprecated" {
        return false;
    }
    if status != "draft" && status != "stable" {
        return false;
    }
    if !state.is_empty() {
        if state != "approved" {
            return false;
        }
    } else if status != "stable" {
        return false;
    }
    let sensitivity = {
        let value = doc.text_alias("brain_sensitivity", "sensitivity");
        if value.is_empty() {
            "internal".to_string()
        } else {
            value
        }
    };
    sensitivity != "restricted"
}

pub fn ref_list(value: &str) -> Vec<String> {
    visibility::reference_values(value)
}

pub fn build_index(project: &Path, out_dir: &Path, project_id: &str, schema: &str) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let records = load_records(project);
    let retracted = retracted_ids(project);
    let mut docs = String::from("path\thash\ttype\ttitle\tstate\tstatus\ttrust\tfreshness\tsensitivity\ttemperature\ttopic_id\tgenerated_at\tstale_after\tsources\truntime\n");
    let mut terms = String::from("term\tpath\tcount\n");
    let mut graph = String::from("source\trelation\ttarget\n");
    let mut manifest = String::from("path\thash\tschema\tembedder\n");
    let mut search_rows = String::new();
    for record in &records {
        let Some(doc) = record.doc.as_ref() else {
            continue;
        };
        let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if is_retracted(&retracted, id) || !record.valid || !index_effective(doc) {
            continue;
        }
        let typ = fact_cell(&doc.text("type"));
        let title = fact_cell(&doc.text("title"));
        let state = doc.text_alias("brain_review_state", "review_state");
        let status = {
            let value = doc.text("status");
            if value.is_empty() {
                "stable".to_string()
            } else {
                value
            }
        };
        let sensitivity = {
            let value = doc.text_alias("brain_sensitivity", "sensitivity");
            if value.is_empty() {
                "internal".to_string()
            } else {
                value
            }
        };
        let temp = {
            let value = doc.text("brain_loading_temperature");
            if value.is_empty() {
                "warm".to_string()
            } else {
                value
            }
        };
        let topic = doc.text_alias("brain_topic_id", "topic_id");
        let generated = fact_cell(&generated_at(doc));
        let stale_after = fact_cell(&doc.text("stale_after"));
        let runtime = fact_cell(&doc.text("runtime"));
        let trust = trust_tier(doc);
        let freshness = freshness(doc);
        let sources = source_count(doc);
        docs.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            record.rel,
            record.hash,
            typ,
            title,
            state,
            status,
            trust,
            freshness,
            sensitivity,
            temp,
            topic,
            generated,
            stale_after,
            sources,
            runtime
        ));
        manifest.push_str(&format!("{}\t{}\t{}\t\n", record.rel, record.hash, schema));
        graph.push_str(&format!("{project_id}\tcontains\t{}\n", record.rel));
        if !topic.is_empty() {
            graph.push_str(&format!("{}\thas_topic\t{topic}\n", record.rel));
        }
        let provenance = doc.text("brain_provenance");
        if !provenance.is_empty() {
            graph.push_str(&format!("{}\tprovenance\t{provenance}\n", record.rel));
        }
        let conflicts = doc.text("brain_conflicts");
        if !conflicts.is_empty() {
            graph.push_str(&format!("{}\tconflicts_with\t{conflicts}\n", record.rel));
        }
        let supersedes = doc.text("brain_supersedes");
        if !supersedes.is_empty() {
            graph.push_str(&format!("{}\tsupersedes\t{supersedes}\n", record.rel));
        }
        for target in link_targets(&record.raw) {
            graph.push_str(&format!("{}\tlinks_to\t{target}\n", record.rel));
        }
        let body = String::from_utf8_lossy(&record.raw);
        let mut counts: HashMap<String, u32> = HashMap::new();
        let lowered = body.to_lowercase();
        let mut word = String::new();
        for ch in lowered.chars() {
            if ch.is_ascii_alphanumeric() {
                word.push(ch);
            } else if !word.is_empty() {
                if word.len() > 2 {
                    *counts.entry(word.clone()).or_insert(0) += 1;
                }
                word.clear();
            }
        }
        if word.len() > 2 {
            *counts.entry(word).or_insert(0) += 1;
        }
        let mut words: Vec<_> = counts.into_iter().collect();
        words.sort();
        for (word, count) in words {
            terms.push_str(&format!("{word}\t{}\t{count}\n", record.rel));
        }
        search_rows.push_str(&format!("{}\t{}\n", record.rel, record.hash));
    }
    let mut all_paths = String::new();
    let mut fact_paths = String::new();
    for record in &records {
        all_paths.push_str(&format!("{}\n", record.path.display()));
        let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if record.valid && !is_retracted(&retracted, id) {
            if let Some(doc) = record.doc.as_ref() {
                if index_effective(doc) {
                    fact_paths.push_str(&format!("{}\n", record.path.display()));
                }
            }
        }
    }
    fs::write(out_dir.join("all-paths.txt"), all_paths).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("facts-paths.txt"), fact_paths).map_err(|e| e.to_string())?;
    write_sorted(out_dir.join("scan-docs.rows"), &docs)?;
    write_sorted(out_dir.join("scan-terms.rows"), &terms)?;
    write_sorted(out_dir.join("scan-graph.rows"), &graph)?;
    fs::write(out_dir.join("scan-manifest.rows"), manifest).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("search-index.tsv"), search_rows).map_err(|e| e.to_string())?;
    crate::snapshot::write(project, out_dir, &records, &retracted)?;
    Ok(())
}

/// Compare the vault with the path lists and document hashes a core scan wrote.
/// Prints `ok`, `admission`, or `content`, matching the shell lock check.
pub fn verify_index(project: &Path, out_dir: &Path) -> Result<&'static str, String> {
    let recorded_paths = fs::read_to_string(out_dir.join("all-paths.txt")).map_err(|e| e.to_string())?;
    let recorded_facts = fs::read_to_string(out_dir.join("facts-paths.txt")).map_err(|e| e.to_string())?;
    let docs = fs::read_to_string(out_dir.join("documents.tsv")).map_err(|e| e.to_string())?;
    let records = load_records(project);
    let retracted = retracted_ids(project);
    let mut paths = String::new();
    let mut facts = String::new();
    let mut hashes = HashMap::new();
    for record in &records {
        paths.push_str(&format!("{}\n", record.path.display()));
        let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if record.valid && !is_retracted(&retracted, id) {
            if let Some(doc) = record.doc.as_ref() {
                if index_effective(doc) {
                    facts.push_str(&format!("{}\n", record.path.display()));
                    hashes.insert(record.rel.clone(), record.hash.clone());
                }
            }
        }
    }
    if paths != recorded_paths || facts != recorded_facts {
        return Ok("admission");
    }
    let mut seen = 0usize;
    for line in docs.lines().skip(1) {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let rel = parts.next().unwrap_or("");
        let hash = parts.next().unwrap_or("");
        match hashes.get(rel) {
            Some(current) if current == hash => seen += 1,
            _ => return Ok("content"),
        }
    }
    if seen != hashes.len() {
        return Ok("content");
    }
    Ok("ok")
}

fn plain_field(raw: &[u8], key: &str, alias: &str) -> String {
    let text = String::from_utf8_lossy(raw);
    let mut in_header = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_header {
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed == "---" {
                in_header = true;
            }
            continue;
        }
        if trimmed == "---" {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name == key || (!alias.is_empty() && name == alias) {
            return value.trim().trim_matches('"').trim_matches('\'').to_string();
        }
    }
    String::new()
}

fn plain_effective(raw: &[u8]) -> bool {
    let state = {
        let primary = plain_field(raw, "brain_review_state", "review_state");
        primary
    };
    let status = plain_field(raw, "status", "").trim().to_ascii_lowercase();
    if status == "deprecated" {
        return false;
    }
    if !status.is_empty() && status != "draft" && status != "stable" {
        return false;
    }
    if !state.is_empty() {
        if state != "approved" {
            return false;
        }
    } else if (if status.is_empty() { "stable" } else { status.as_str() }) != "stable" {
        return false;
    }
    let sensitivity = {
        let value = plain_field(raw, "brain_sensitivity", "sensitivity");
        if value.is_empty() {
            "internal".to_string()
        } else {
            value
        }
    };
    sensitivity != "restricted"
}

pub(crate) fn fact_cell(value: &str) -> String {
    let cleaned = value.replace(['\t', '\n'], " ");
    if cleaned.is_empty() {
        "none".to_string()
    } else {
        cleaned
    }
}

pub(crate) fn generated_at(doc: &Document) -> String {
    match doc.nested("generated") {
        Some(FieldValue::Map(fields)) => fields
            .iter()
            .find(|(key, _)| key == "at")
            .map(|(_, value)| value.as_text())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn as_list(value: Option<&FieldValue>) -> Vec<&FieldValue> {
    match value {
        None | Some(FieldValue::Null) => Vec::new(),
        Some(FieldValue::Text(text)) if text.is_empty() => Vec::new(),
        Some(FieldValue::List(items)) if items.is_empty() => Vec::new(),
        Some(FieldValue::List(items)) => items.iter().collect(),
        Some(other) => vec![other],
    }
}

pub(crate) fn source_count(doc: &Document) -> String {
    let count = as_list(doc.get("sources"))
        .into_iter()
        .filter(|item| match item {
            FieldValue::Map(fields) => fields.iter().any(|(key, value)| {
                key == "resource" && matches!(value, FieldValue::Text(text) if !text.trim().is_empty())
            }),
            _ => false,
        })
        .count();
    count.to_string()
}

fn valid_actor(value: &str) -> bool {
    let scheme = regex::Regex::new(r"^(?:[A-Za-z][A-Za-z0-9+.-]*:[^\s]+|[A-Za-z0-9_.-]+/[A-Za-z0-9_.:+-]+)$")
        .expect("actor regex");
    scheme.is_match(value)
}

fn parse_timestamp(value: &str) -> Option<(i64, u32, u32, u32, u32, u32)> {
    let text = value.trim();
    if text.len() == 10 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-' {
        let year = text[0..4].parse().ok()?;
        let month = text[5..7].parse().ok()?;
        let day = text[8..10].parse().ok()?;
        let days = civil_days(year, month, day)?;
        return Some((days, 0, 0, 0, 0, 0));
    }
    // RFC 3339 with Z or a numeric offset. Naive datetimes are rejected.
    let (stamp, offset_min) = if let Some(body) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        (body, 0)
    } else if let Some(idx) = text.rfind(['+', '-']) {
        if idx < 19 {
            return None;
        }
        let offset = &text[idx..];
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        let hours: i32 = offset.get(1..3)?.parse().ok()?;
        let minutes: i32 = offset.get(4..6).unwrap_or("0").parse().ok()?;
        (&text[..idx], sign * (hours * 60 + minutes))
    } else {
        return None;
    };
    let stamp = stamp.split('.').next().unwrap_or(stamp);
    if stamp.len() < 19 || stamp.as_bytes()[10] != b'T' {
        return None;
    }
    let year: i64 = stamp[0..4].parse().ok()?;
    let month: u32 = stamp[5..7].parse().ok()?;
    let day: u32 = stamp[8..10].parse().ok()?;
    let hour: i32 = stamp[11..13].parse().ok()?;
    let minute: i32 = stamp[14..16].parse().ok()?;
    let second: i32 = stamp[17..19].parse().ok()?;
    let mut total = hour * 60 + minute - offset_min;
    let mut day_shift = 0i32;
    while total < 0 {
        total += 24 * 60;
        day_shift -= 1;
    }
    while total >= 24 * 60 {
        total -= 24 * 60;
        day_shift += 1;
    }
    let _ = second;
    // Day shifts across month ends are rare for vault timestamps; compare via
    // a civil-day count so ordering stays correct.
    let days = civil_days(year, month, day)? + day_shift as i64;
    Some((days, 0, 0, (total / 60) as u32, (total % 60) as u32, second as u32))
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

fn stamp_key(stamp: (i64, u32, u32, u32, u32, u32)) -> (i64, u32, u32, u32) {
    (stamp.0, stamp.3, stamp.4, stamp.5)
}

fn now_stamp() -> (i64, u32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400) as u32;
    (days, rem / 3600, (rem % 3600) / 60, rem % 60)
}

pub(crate) fn trust_tier(doc: &Document) -> String {
    let edited = parse_timestamp(&generated_at(doc));
    let mut current_human = false;
    let mut current_any = false;
    for event in as_list(doc.get("verified")) {
        let FieldValue::Map(fields) = event else {
            continue;
        };
        let by = fields
            .iter()
            .find(|(key, _)| key == "by")
            .map(|(_, value)| value.as_text())
            .unwrap_or_default();
        let at = fields
            .iter()
            .find(|(key, _)| key == "at")
            .map(|(_, value)| value.as_text())
            .unwrap_or_default();
        if !valid_actor(&by) {
            continue;
        }
        let Some(when) = parse_timestamp(&at) else {
            continue;
        };
        if let Some(edited) = edited {
            if stamp_key(when) < stamp_key(edited) {
                continue;
            }
        }
        current_any = true;
        if by.starts_with("human:") {
            current_human = true;
        }
    }
    if !current_any {
        "unverified".to_string()
    } else if current_human {
        "human-reviewed".to_string()
    } else {
        "machine-confirmed".to_string()
    }
}

pub(crate) fn freshness(doc: &Document) -> String {
    let Some(value) = doc.get("stale_after") else {
        return "unspecified".to_string();
    };
    let text = value.as_text();
    if text.is_empty() {
        return "unspecified".to_string();
    }
    let Some(deadline) = parse_timestamp(&text) else {
        return "malformed".to_string();
    };
    if now_stamp() >= stamp_key(deadline) {
        "stale".to_string()
    } else {
        "fresh".to_string()
    }
}

fn link_targets(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let re = regex::Regex::new(r"\[\[[^\]\n]+\]\]|\[[^\]\n]+\]\([^)\n]+\)").expect("link regex");
    let mut out = Vec::new();
    for found in re.find_iter(&text) {
        let mut target = found.as_str().to_string();
        if let Some(rest) = target.strip_prefix("[[") {
            target = rest.to_string();
        }
        if let Some(rest) = target.strip_suffix("]]") {
            target = rest.to_string();
        }
        if let Some(idx) = target.find("](") {
            target = target[idx + 2..].to_string();
        }
        if let Some(rest) = target.strip_suffix(')') {
            target = rest.to_string();
        }
        if !target.is_empty() {
            out.push(target);
        }
    }
    out
}

fn write_sorted(path: PathBuf, text: &str) -> Result<(), String> {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return fs::write(path, text).map_err(|e| e.to_string());
    }
    let header = lines.remove(0);
    lines.sort();
    lines.dedup();
    let mut out = String::from(header);
    out.push('\n');
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| e.to_string())
}

pub fn write_prep(
    project: &Path,
    out_dir: &Path,
    opts: &SearchOpts,
    memo: Option<&Path>,
    fields: Option<(&Path, &str)>,
    eligible_memo: Option<(&Path, &str)>,
) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let records = load_records(project);
    let retracted = retracted_ids(project);
    let supersession = supersession_targets(&records, &retracted);
    let caller = Caller {
        principal: &opts.principal,
        strict: opts.strict,
        owner: &opts.owner,
        agent: &opts.agent,
    };
    let mut eligible_txt = String::new();
    let mut eligible_paths = String::new();
    let mut signature = String::new();
    let mut supersession_txt = String::new();
    let mut eligible_writes = Vec::new();
    if let Some((dir, _)) = eligible_memo {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    for record in &records {
        let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        // Signature follows the plain field reader, including records whose
        // YAML does not parse, so a newly added malformed file marks the index stale.
        if !is_retracted(&retracted, id) && plain_effective(&record.raw) {
            signature.push_str(&format!("{}\t{}\n", record.rel, record.hash));
            for item in ref_list(&plain_field(&record.raw, "brain_supersedes", "")) {
                supersession_txt.push_str(&format!("{item}\t{}\n", record.rel));
            }
        }
        let ok = eligible(project, record, &retracted, &supersession, opts, &caller);
        eligible_txt.push_str(&format!(
            "{}\t{}\t{}\n",
            if ok { 1 } else { 0 },
            if record.valid { 1 } else { 0 },
            record.path.display()
        ));
        if ok {
            eligible_paths.push_str(&record.path.to_string_lossy());
            eligible_paths.push('\n');
        }
        if let Some((dir, prefix)) = eligible_memo {
            let path = record.path.to_string_lossy();
            let Some(rel) = vault_rel(Path::new(prefix.trim_end_matches('/')), Path::new(path.as_ref())) else {
                continue;
            };
            let key = rel.replace('/', "__");
            let bit = if ok { "1" } else { "0" };
            eligible_writes.push(dir.join(format!("{key}.{bit}")));
        }
    }
    for write in map_parallel(eligible_writes, |path| fs::write(path, [])) {
        write.map_err(|e| e.to_string())?;
    }
    let rows = search_records(project, &records, opts);
    let mut bm25 = String::new();
    for (rel, score, matched) in rows {
        let matched = if matched.is_empty() { "-" } else { matched.as_str() };
        bm25.push_str(&format!("{rel}\t{score:.6}\t{matched}\n"));
    }
    fs::write(out_dir.join("eligible.tsv"), eligible_txt).map_err(|e| e.to_string())?;
    if eligible_memo.is_some() {
        fs::write(out_dir.join("eligible.paths"), eligible_paths).map_err(|e| e.to_string())?;
        fs::write(out_dir.join("eligible.done"), []).map_err(|e| e.to_string())?;
    }
    fs::write(out_dir.join("signature.tsv"), signature).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("supersession.tsv"), supersession_txt).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("bm25.tsv"), bm25).map_err(|e| e.to_string())?;
    if let Some(memo) = memo {
        write_principal_memo(project, memo, opts)?;
    }
    if let Some((fields_dir, strip)) = fields {
        write_fields_cache(&records, fields_dir, strip, out_dir);
    }
    Ok(())
}

/// One pass over canonical records for the shell hot paths.
/// `signature` prints `rel<TAB>sha256` for plain-effective records.
/// `facts` prints `path<TAB>facts` for every canonical record.
pub fn vault_scan(project: &Path, mode: &str) -> Result<String, String> {
    let records = load_records(project);
    let retracted = retracted_ids(project);
    let mut out = String::new();
    match mode {
        "signature" => {
            for record in &records {
                let id = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if !is_retracted(&retracted, id) && plain_effective(&record.raw) {
                    out.push_str(&format!("{}\t{}\n", record.rel, record.hash));
                }
            }
        }
        "facts" => {
            for record in &records {
                let facts = match record.doc.as_ref() {
                    Some(doc) => crate::facts::facts_doc(doc),
                    None => String::new(),
                };
                if facts.contains('\n') {
                    return Err("facts value is not a single line".into());
                }
                out.push_str(&format!("{}\t{}\n", record.path.display(), facts));
            }
        }
        _ => return Err("mode must be signature or facts".into()),
    }
    Ok(out)
}

/// Fill the CLI field cache from the bytes this pass already read.
/// Same lines as `fields`: a record the field reader rejects is left out
/// and filled lazily. `fields.done` tells the shell to skip its prewarm.
fn write_fields_cache(records: &[Record], fields_dir: &Path, strip: &str, out_dir: &Path) {
    let Ok(meta) = fs::symlink_metadata(fields_dir) else {
        return;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return;
    }
    let Ok(mut entries) = fs::read_dir(fields_dir) else {
        return;
    };
    if entries.next().is_some() {
        return;
    }
    let mut pending = Vec::new();
    for record in records {
        let Ok(lines) = frontmatter::field_lines(&record.raw) else {
            continue;
        };
        let path = record.path.to_string_lossy();
        let Some(key) = vault_rel(Path::new(strip.trim_end_matches('/')), Path::new(path.as_ref())) else {
            continue;
        };
        let target = fields_dir.join(key.replace('/', "__"));
        let mut body = String::new();
        for (name, value) in lines {
            body.push_str(&name);
            body.push('\t');
            body.push_str(&value);
            body.push('\n');
        }
        pending.push((target, body));
    }
    let writes = map_parallel(pending, |(target, body)| {
        fs::write(&target, body).map(|()| target)
    });
    if writes.iter().any(|write| write.is_err()) {
        for write in writes {
            if let Ok(target) = write {
                let _ = fs::remove_file(target);
            }
        }
        return;
    }
    let _ = fs::write(out_dir.join("fields.done"), []);
}

fn write_principal_memo(project: &Path, memo: &Path, opts: &SearchOpts) -> Result<(), String> {
    fs::create_dir_all(memo).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    walk_all(project, &mut files);
    let principal = opts.principal.clone();
    let owner = opts.owner.clone();
    let agent = opts.agent.clone();
    let strict = opts.strict;
    let memo_dir = memo.to_path_buf();
    let writes = map_parallel(files, |path| {
        let caller = Caller {
            principal: &principal,
            strict,
            owner: &owner,
            agent: &agent,
        };
        // Same reader as visible-serve. A prep memo must not disagree with
        // the live principal_visible check.
        let visible = match fs::read(&path) {
            Ok(raw) => crate::visread::file_visible(&raw, &caller),
            Err(_) => false,
        };
        let text = path.to_string_lossy();
        let bit = if visible { "1" } else { "0" };
        // Path slot: the shell names this file without starting sha256sum.
        // Long paths stay on the sha256 name, which the shell still accepts.
        let slot = memo_slot(&text);
        fs::write(memo_dir.join(format!("{slot}.{bit}")), [])
    });
    for write in writes {
        write.map_err(|e| e.to_string())?;
    }
    fs::write(memo.join("principal"), format!("{}\n", opts.principal)).map_err(|e| e.to_string())?;
    fs::write(memo.join("strict"), if opts.strict { "1\n" } else { "0\n" }).map_err(|e| e.to_string())?;
    fs::write(memo.join("owner"), format!("{}\n", opts.owner)).map_err(|e| e.to_string())?;
    fs::write(memo.join("agent"), format!("{}\n", opts.agent)).map_err(|e| e.to_string())?;
    fs::write(memo.join("done"), []).map_err(|e| e.to_string())?;
    Ok(())
}

fn memo_slot(path: &str) -> String {
    let encoded = path.replace('%', "%25").replace('/', "%2F");
    if encoded.len() < 240 {
        encoded
    } else {
        hex_sha256(path.as_bytes())
    }
}

fn walk_all(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_all(&path, out);
        } else if meta.is_file() {
            out.push(path);
        }
    }
}

pub fn visible_batch(paths: &[PathBuf], caller: &Caller<'_>) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for path in paths {
        let verdict = match fs::read(path) {
            Ok(raw) => crate::visread::file_visible(&raw, caller),
            Err(_) => false,
        };
        out.push((path.to_string_lossy().into_owned(), verdict));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{same_file, vault_rel};
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn vault_rel_matches_across_symlink_and_doubled_slash() {
        let base = std::env::temp_dir().join(format!("memthena-vault-rel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("real/project/sources")).unwrap();
        let file = base.join("real/project/sources/note.md");
        fs::write(&file, b"note\n").unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(base.join("real"), &link).unwrap();

        let via_link = link.join("project");
        let doubled = PathBuf::from(format!("{}//project", link.display()));
        assert_eq!(
            vault_rel(&via_link, &via_link.join("sources/note.md")).as_deref(),
            Some("sources/note.md")
        );
        assert_eq!(
            vault_rel(&base.join("real/project"), &doubled.join("sources/note.md")).as_deref(),
            Some("sources/note.md")
        );
        assert_eq!(vault_rel(&via_link, &base.join("real")), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn vault_rel_case_variant_is_the_same_record_or_absent() {
        let base = std::env::temp_dir().join(format!("memthena-vault-case-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("project/sources")).unwrap();
        let file = base.join("project/sources/OwnerOnly.md");
        fs::write(&file, b"owner\n").unwrap();
        let canonical = vault_rel(&base.join("project"), &file);
        assert_eq!(canonical.as_deref(), Some("sources/OwnerOnly.md"));
        let variant = base.join("project/sources/owneronly.md");
        if variant.exists() && same_file(&file, &variant) {
            assert_eq!(vault_rel(&base.join("project"), &variant), canonical);
        } else {
            assert_eq!(vault_rel(&base.join("project"), &variant), None);
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn retracted_ids_match_case_insensitively() {
        let base = std::env::temp_dir().join(format!("memthena-retract-case-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("project/okf/retractions")).unwrap();
        fs::write(base.join("project/okf/retractions/caseclaim.md"), b"retracted
").unwrap();
        let ids = super::retracted_ids(&base.join("project"));
        assert!(super::is_retracted(&ids, "CaseClaim"));
        assert!(super::is_retracted(&ids, "CASECLAIM"));
        assert!(super::is_retracted(&ids, "caseclaim"));
        assert!(!super::is_retracted(&ids, "OtherClaim"));
        let _ = fs::remove_dir_all(&base);
    }
}
