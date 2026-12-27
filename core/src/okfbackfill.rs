//! OKF backfill: additive description lines and generated folder indexes.

use crate::frontmatter::{self, FieldValue};
use crate::vault;
use crate::visibility;
use regex::Regex;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const MARKER: &str = "<!-- memthena:okf-index v1 (generated; `llm-brain index build` refreshes it) -->";
const RESTRICTED_TITLE: &str = "Restricted record";

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "okf-backfill" => backfill(args),
        "describe-new" => describe_new(args),
        _ => 64,
    }
}

fn backfill(args: &[String]) -> i32 {
    let mut project_dir = None;
    let mut mode = "check".to_string();
    let mut id = None;
    let mut samples = 3i64;
    let mut folder = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--project-dir" => {
                project_dir = args.get(index + 1).cloned();
                index += 2;
            }
            "--mode" => {
                mode = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--id" => {
                id = args.get(index + 1).cloned();
                index += 2;
            }
            "--samples" => {
                samples = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(3);
                index += 2;
            }
            "--folder" => {
                folder = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return fail("invalid arguments"),
        }
    }
    let Some(project_dir) = project_dir else {
        return fail("invalid arguments");
    };
    let project = fs::canonicalize(&project_dir).unwrap_or_else(|_| PathBuf::from(&project_dir));
    if !project.join("okf").is_dir() {
        return fail(&format!("project has no okf bundle: {}", project.display()));
    }
    let state_dir = project.join("migrations/okf-backfill");
    if mode == "undo" {
        return undo(&project, &state_dir, id.as_deref());
    }
    let scan = scan(&project);
    if mode == "refresh" {
        if !state_dir.join("active").is_file() {
            println!("okf_backfill=refresh state=inactive");
            return 0;
        }
        let only = folder.as_ref().map(|folder| parent_chain(folder));
        let (plan, counts) = index_plan(&project, &scan.info, only.as_ref(), true);
        for (folder, _action, text) in plan {
            let target = project.join(&folder).join("index.md");
            if target.exists() && !is_ours(&target) {
                continue;
            }
            let _ = atomic_write(&target, text.as_bytes(), None, None);
        }
        print_counts("okf_backfill=refresh", &counts);
        return 0;
    }
    let (index_plan, index_counts) = index_plan(&project, &scan.info, None, true);
    if mode == "check" {
        let mut counts = scan.counts.clone();
        counts.extend(index_counts);
        print_counts("okf_backfill=check", &counts);
        for plan in scan.plans.iter().take(samples.max(0) as usize) {
            println!(
                "okf_backfill:sample path={} description={}",
                plan.rel,
                json_string(&plan.description, false)
            );
        }
        return 0;
    }
    if mode != "apply" {
        return fail("invalid arguments");
    }
    let Some(id) = id.filter(|value| run_id_ok(value)) else {
        return fail("apply requires --id okfbf-...");
    };
    let run_dir = state_dir.join(&id);
    if fs::create_dir_all(&state_dir).is_err() || fs::create_dir(&run_dir).is_err() {
        return fail("apply requires --id okfbf-...");
    }
    let mut preexisting = Vec::new();
    collect_indexes(&project.join("okf"), &mut preexisting);
    preexisting.retain(|path| path.parent() != Some(project.join("okf").as_path()) && is_ours(path));
    preexisting.sort();
    let preexisting: Vec<String> = preexisting
        .iter()
        .filter_map(|path| path.strip_prefix(&project).ok().map(|rel| rel.to_string_lossy().replace('\\', "/")))
        .collect();
    let created_at = utc_now();
    let manifest_path = run_dir.join("manifest.json");
    let mut manifest = Manifest {
        id: id.clone(),
        state: "in-progress".into(),
        created_at,
        edits: scan.plans.clone(),
        index_created: index_plan.iter().filter(|(_, action, _)| action == "create").map(|(folder, _, _)| format!("{folder}/index.md")).collect(),
        index_refreshed: index_plan
            .iter()
            .filter(|(_, action, _)| action == "refresh")
            .map(|(folder, _, _)| {
                let rel = format!("{folder}/index.md");
                let before = fs::read_to_string(project.join(&rel)).unwrap_or_default();
                (rel, before)
            })
            .collect(),
        preexisting_generated: preexisting,
        skipped_changed: Vec::new(),
        undone_at: None,
    };
    let _ = atomic_write(&manifest_path, manifest_json(&manifest).as_bytes(), Some(0o644), None);
    let _ = atomic_write(&state_dir.join("active"), format!("{id}\n").as_bytes(), Some(0o644), None);
    let mut applied = 0;
    for edit in &manifest.edits {
        let path = project.join(&edit.rel);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            manifest.skipped_changed.push(edit.rel.clone());
            continue;
        };
        let Ok(raw) = fs::read(&path) else {
            manifest.skipped_changed.push(edit.rel.clone());
            continue;
        };
        if vault::hex_sha256(&raw) != edit.before_sha {
            manifest.skipped_changed.push(edit.rel.clone());
            continue;
        }
        let offset = edit.offset;
        let insert = edit.insert.as_bytes();
        let mut next = raw[..offset].to_vec();
        next.extend_from_slice(insert);
        next.extend_from_slice(&raw[offset..]);
        if !atomic_write(&path, &next, Some(meta.mode()), Some(stat_key(&meta))) {
            manifest.skipped_changed.push(edit.rel.clone());
            continue;
        }
        applied += 1;
    }
    let skipped = manifest.skipped_changed.clone();
    manifest.edits.retain(|edit| !skipped.iter().any(|rel| rel == &edit.rel));
    for (folder, action, text) in &index_plan {
        let target = project.join(folder).join("index.md");
        if action == "create" && (target.exists() || target.symlink_metadata().is_ok()) {
            continue;
        }
        let mode = if action == "create" { Some(0o644) } else { None };
        let _ = atomic_write(&target, text.as_bytes(), mode, None);
    }
    manifest.state = "applied".into();
    let _ = atomic_write(&manifest_path, manifest_json(&manifest).as_bytes(), Some(0o644), None);
    let digest = fs::read(&manifest_path).map(|raw| vault::hex_sha256(&raw)).unwrap_or_default();
    println!(
        "okf_backfill=applied id={id} descriptions={applied} skipped_changed={} index_created={} index_refreshed={} manifest={} manifest_sha256={digest}",
        manifest.skipped_changed.len(),
        manifest.index_created.len(),
        manifest.index_refreshed.len(),
        manifest_path.strip_prefix(&project).unwrap_or(&manifest_path).to_string_lossy().replace('\\', "/")
    );
    0
}

fn describe_new(args: &[String]) -> i32 {
    let mut file = None;
    let mut rel = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--file" => {
                file = args.get(index + 1).cloned();
                index += 2;
            }
            "--rel" => {
                rel = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return 64,
        }
    }
    let Some(file) = file else {
        return 64;
    };
    let path = PathBuf::from(&file);
    let Ok(raw) = fs::read(&path) else {
        return 1;
    };
    let rel = rel.unwrap_or_else(|| path.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string());
    let (key, _record, plan) = one(&path, &rel, &raw);
    if let Some(plan) = plan {
        let mut next = raw[..plan.offset].to_vec();
        next.extend_from_slice(plan.insert.as_bytes());
        next.extend_from_slice(&raw[plan.offset..]);
        let temp = path.with_file_name(format!("{}.desc", path.file_name().and_then(|name| name.to_str()).unwrap_or("record")));
        if fs::write(&temp, &next).is_ok() {
            if let Ok(meta) = fs::metadata(&path) {
                let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(meta.mode() & 0o777));
            }
            let _ = fs::rename(&temp, &path);
        }
    }
    println!("{key}");
    0
}

fn undo(project: &Path, state_dir: &Path, run_id: Option<&str>) -> i32 {
    let Some(run_id) = run_id.filter(|value| run_id_ok(value)) else {
        return fail("undo requires --id okfbf-...");
    };
    let manifest_path = state_dir.join(run_id).join("manifest.json");
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        return fail("undo requires --id okfbf-...");
    };
    let Some(mut manifest) = parse_manifest(&text) else {
        return fail("undo requires --id okfbf-...");
    };
    if manifest.state == "undone" {
        println!("okf_backfill=undo id={run_id} state=already-undone");
        return 0;
    }
    let mut restores = Vec::new();
    let mut conflicts = 0;
    let mut already = 0;
    for edit in &manifest.edits {
        let path = project.join(&edit.rel);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            conflicts += 1;
            continue;
        };
        let Ok(raw) = fs::read(&path) else {
            conflicts += 1;
            continue;
        };
        let sha = vault::hex_sha256(&raw);
        if sha == edit.before_sha {
            already += 1;
            continue;
        }
        let insert = edit.insert.as_bytes();
        let offset = edit.offset;
        if offset + insert.len() > raw.len() {
            conflicts += 1;
            continue;
        }
        let mut original = raw[..offset].to_vec();
        original.extend_from_slice(&raw[offset + insert.len()..]);
        if sha != edit.after_sha || &raw[offset..offset + insert.len()] != insert || vault::hex_sha256(&original) != edit.before_sha {
            conflicts += 1;
            continue;
        }
        restores.push((path, original, meta));
    }
    if conflicts > 0 {
        println!("okf_backfill=undo id={run_id} state=refused conflicts={conflicts} (records edited after the backfill; nothing changed)");
        return 75;
    }
    for (path, original, meta) in restores.iter() {
        if !atomic_write(path, original, Some(meta.mode()), Some(stat_key(meta))) {
            println!("okf_backfill=undo id={run_id} state=partial reason=record-changed-during-undo");
            return 75;
        }
    }
    for (rel, before) in &manifest.index_refreshed {
        let target = project.join(rel);
        if is_ours(&target) {
            let _ = atomic_write(&target, before.as_bytes(), None, None);
        }
    }
    let mut keep = manifest.preexisting_generated.clone();
    keep.extend(manifest.index_refreshed.iter().map(|(rel, _)| rel.clone()));
    let mut removed = 0;
    let mut indexes = Vec::new();
    collect_indexes(&project.join("okf"), &mut indexes);
    indexes.sort();
    for path in indexes {
        let rel = path.strip_prefix(project).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        if path.parent() != Some(project.join("okf").as_path()) && !keep.iter().any(|item| item == &rel) && is_ours(&path) {
            let _ = fs::remove_file(&path);
            removed += 1;
        }
    }
    let active = state_dir.join("active");
    if active.is_file() && fs::read_to_string(&active).unwrap_or_default().trim() == run_id {
        let _ = fs::remove_file(&active);
    }
    manifest.state = "undone".into();
    manifest.undone_at = Some(utc_now());
    let _ = atomic_write(&manifest_path, manifest_json(&manifest).as_bytes(), Some(0o644), None);
    println!(
        "okf_backfill=undone id={run_id} restored={} already_original={already} index_removed={removed}",
        restores.len()
    );
    0
}

struct Scan {
    plans: Vec<Plan>,
    counts: Vec<(String, i64)>,
    info: Vec<Record>,
}

#[derive(Clone)]
struct Plan {
    rel: String,
    offset: usize,
    insert: String,
    before_sha: String,
    after_sha: String,
    description: String,
}

#[derive(Clone)]
struct Record {
    rel: String,
    title: String,
    restricted: bool,
    description: String,
}

struct Manifest {
    id: String,
    state: String,
    created_at: String,
    edits: Vec<Plan>,
    index_created: Vec<String>,
    index_refreshed: Vec<(String, String)>,
    preexisting_generated: Vec<String>,
    skipped_changed: Vec<String>,
    undone_at: Option<String>,
}

fn scan(project: &Path) -> Scan {
    let okf_root = project.join("okf");
    let mut paths = Vec::new();
    collect_records(&okf_root, &mut paths);
    paths.sort_by(|a, b| parts(a).cmp(&parts(b)));
    let mut counts = vec![
        ("records".into(), 0),
        ("add".into(), 0),
        ("has_description".into(), 0),
        ("restricted".into(), 0),
        ("no_lead".into(), 0),
        ("unparseable".into(), 0),
        ("retraction".into(), 0),
        ("no_frontmatter_slot".into(), 0),
    ];
    let mut plans = Vec::new();
    let mut info = Vec::new();
    for path in paths {
        let rel = path.strip_prefix(project).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        bump(&mut counts, "records");
        let raw = fs::read(&path).unwrap_or_default();
        let (mut key, mut record, mut plan) = one(&path, &rel, &raw);
        if !rel.contains("/retractions/") && okf_root.join("retractions").join(path.file_name().unwrap_or_default()).is_file() {
            record = Record { rel: rel.clone(), title: "Retracted record".into(), restricted: true, description: String::new() };
            plan = None;
        }
        bump(&mut counts, &key);
        record.rel = rel.clone();
        info.push(record);
        if let Some(mut plan) = plan {
            plan.rel = rel;
            plans.push(plan);
        }
        let _ = &mut key;
    }
    Scan { plans, counts, info }
}

fn one(path: &Path, rel: &str, raw: &[u8]) -> (String, Record, Option<Plan>) {
    let parsed = std::str::from_utf8(raw).ok().and_then(|text| frontmatter::parse_bytes(raw).ok().map(|doc| (text, doc)));
    let restricted = restricted(parsed.as_ref().map(|(_, doc)| doc.fields.as_slice()), raw);
    let mut record = Record {
        rel: rel.to_string(),
        title: title(parsed.as_ref().map(|(_, doc)| doc.fields.as_slice()), path, restricted),
        restricted,
        description: String::new(),
    };
    let Some((text, doc)) = parsed else {
        return ("unparseable".into(), record, None);
    };
    if restricted {
        return ("restricted".into(), record, None);
    }
    if let Some(existing) = field(&doc.fields, "description") {
        if let FieldValue::Text(text) = existing {
            if !text.trim().is_empty() {
                let clean = clean(text, 200);
                record.description = if visibility::secret_bearing(clean.as_bytes()) { String::new() } else { clean };
                return ("has_description".into(), record, None);
            }
        }
        return ("has_description".into(), record, None);
    }
    if format!("/{rel}").contains("/retractions/") {
        return ("retraction".into(), record, None);
    }
    let description = description(&doc.body);
    if description.is_empty() {
        return ("no_lead".into(), record, None);
    }
    let Some((offset, insert)) = insertion(raw, &description) else {
        return ("no_frontmatter_slot".into(), record, None);
    };
    let mut next = raw[..offset].to_vec();
    next.extend_from_slice(insert.as_bytes());
    next.extend_from_slice(&raw[offset..]);
    let Ok(next_text) = std::str::from_utf8(&next) else {
        return ("no_frontmatter_slot".into(), record, None);
    };
    let Ok(rewritten) = frontmatter::parse_bytes(next_text.as_bytes()) else {
        return ("no_frontmatter_slot".into(), record, None);
    };
    let mut expected = doc.fields.clone();
    expected.push(("description".into(), FieldValue::Text(description.clone())));
    if rewritten.fields != expected || rewritten.body != doc.body {
        return ("no_frontmatter_slot".into(), record, None);
    }
    record.description = description.clone();
    let plan = Plan {
        rel: rel.to_string(),
        offset,
        insert,
        before_sha: vault::hex_sha256(raw),
        after_sha: vault::hex_sha256(&next),
        description,
    };
    let _ = text;
    ("add".into(), record, Some(plan))
}

fn restricted(fields: Option<&[(String, FieldValue)]>, raw: &[u8]) -> bool {
    if visibility::secret_bearing(raw) {
        return true;
    }
    let Some(fields) = fields else {
        return true;
    };
    let sensitivity = field(fields, "brain_sensitivity").or_else(|| field(fields, "sensitivity"));
    match sensitivity {
        None | Some(FieldValue::Null) => {}
        Some(FieldValue::Text(text)) if text == "internal" => {}
        Some(_) => return true,
    }
    for key in ["brain_principal", "brain_audience"] {
        match field(fields, key) {
            None | Some(FieldValue::Null) => {}
            Some(FieldValue::Text(text)) if text.is_empty() => {}
            Some(FieldValue::List(items)) if items.is_empty() => {}
            Some(_) => return true,
        }
    }
    false
}

fn title(fields: Option<&[(String, FieldValue)]>, path: &Path, restricted: bool) -> String {
    if restricted {
        return RESTRICTED_TITLE.into();
    }
    let fallback = path.file_stem().and_then(|name| name.to_str()).unwrap_or("");
    let raw = match fields.and_then(|fields| field(fields, "title")) {
        Some(FieldValue::Text(text)) if !text.trim().is_empty() => text.as_str(),
        _ => fallback,
    };
    let title = clean(raw, 120);
    if title.is_empty() || visibility::secret_bearing(title.as_bytes()) {
        RESTRICTED_TITLE.into()
    } else {
        title
    }
}

fn description(body: &str) -> String {
    let mut paragraph = Vec::new();
    let mut fence = false;
    for line in py_splitlines(body) {
        let stripped = line.trim();
        if stripped.starts_with("```") || stripped.starts_with("~~~") {
            fence = !fence;
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        if fence {
            continue;
        }
        if stripped.is_empty() {
            if !paragraph.is_empty() {
                break;
            }
            continue;
        }
        if paragraph.is_empty() && (stripped.starts_with('#') || stripped.starts_with('|') || stripped.starts_with("<!--") || stripped.starts_with("---") || stripped.starts_with('>')) {
            continue;
        }
        paragraph.push(strip_list(stripped).to_string());
    }
    let mut text = paragraph.join(" ");
    if let Some(found) = lead_re().find(&text) {
        text = found.as_str().trim_end().to_string();
        if text.ends_with(|ch: char| ch.is_whitespace()) {
            text = text.trim_end().to_string();
        }
        // lead regex includes the punctuation; the trailing space is outside the capture in Python.
        if let Some(caps) = lead_re().captures(&paragraph.join(" ")) {
            text = caps.get(1).map(|item| item.as_str().to_string()).unwrap_or(text);
        }
    }
    let text = clean(&text, 200);
    if text.chars().count() < 12 || visibility::secret_bearing(text.as_bytes()) {
        String::new()
    } else {
        text
    }
}

fn clean(text: &str, limit: usize) -> String {
    let mut text = wiki_alias().replace_all(text, "$2").into_owned();
    text = wiki_plain().replace_all(&text, "$1").into_owned();
    text = md_link().replace_all(&text, "$1").into_owned();
    text = strip_marks().replace_all(&text, "").into_owned();
    text = text.chars().map(|ch| if py_printable(ch) { ch } else { ' ' }).collect();
    text = space_re().replace_all(&text, " ").into_owned();
    text = text.trim_matches(|ch| ch == ' ' || ch == '-' || ch == ':' || ch == '#').to_string();
    if text.chars().count() > limit {
        let cut: String = text.chars().take(limit).collect();
        let cut = cut.rsplit_once(' ').map(|(head, _)| head).unwrap_or(&cut);
        text = cut.trim_end_matches(|ch| ch == ' ' || ch == ',' || ch == ';' || ch == ':').to_string();
        text.push_str("...");
    }
    text
}

fn insertion(raw: &[u8], description: &str) -> Option<(usize, String)> {
    let newline: &[u8] = if raw.starts_with(b"---\r\n") {
        b"\r\n"
    } else if raw.starts_with(b"---\n") {
        b"\n"
    } else {
        return None;
    };
    let mut offset = 0;
    for (index, line) in split_lines(raw).into_iter().enumerate() {
        if index > 0 && trim_nl(line) == b"---" {
            if !raw[..offset].ends_with(newline) {
                return None;
            }
            let mut insert = b"description: ".to_vec();
            insert.extend_from_slice(json_string(description, false).as_bytes());
            insert.extend_from_slice(newline);
            return Some((offset, String::from_utf8(insert).ok()?));
        }
        offset += line.len();
    }
    None
}

fn index_plan(project: &Path, info: &[Record], only: Option<&Vec<String>>, create: bool) -> (Vec<(String, String, String)>, Vec<(String, i64)>) {
    let folders = folders(info);
    let mut plan = Vec::new();
    let mut counts = vec![
        ("folders".into(), folders.len() as i64),
        ("index_create".into(), 0),
        ("index_refresh".into(), 0),
        ("index_user_kept".into(), 0),
        ("index_current".into(), 0),
    ];
    for folder in &folders {
        if only.map(|only| !only.iter().any(|item| item == folder)).unwrap_or(false) {
            continue;
        }
        let target = project.join(folder).join("index.md");
        let text = index_text(folder, &folders, info);
        if target.exists() || target.symlink_metadata().map(|meta| meta.file_type().is_symlink()).unwrap_or(false) {
            if !is_ours(&target) {
                bump(&mut counts, "index_user_kept");
                continue;
            }
            if fs::read(&target).ok().as_deref() == Some(text.as_bytes()) {
                bump(&mut counts, "index_current");
                continue;
            }
            bump(&mut counts, "index_refresh");
            plan.push((folder.clone(), "refresh".into(), text));
        } else if create {
            bump(&mut counts, "index_create");
            plan.push((folder.clone(), "create".into(), text));
        }
    }
    (plan, counts)
}

fn folders(info: &[Record]) -> Vec<String> {
    let mut folders = Vec::new();
    for record in info {
        let mut parent = Path::new(&record.rel).parent().map(|path| path.to_path_buf());
        while let Some(path) = parent {
            let text = path.to_string_lossy().replace('\\', "/");
            if text == "okf" || text == "." || text.is_empty() {
                break;
            }
            if !folders.iter().any(|item| item == &text) {
                folders.push(text);
            }
            parent = path.parent().map(|path| path.to_path_buf());
        }
    }
    folders.sort();
    folders
}

fn index_text(folder: &str, folders: &[String], info: &[Record]) -> String {
    let name = Path::new(folder).file_name().and_then(|name| name.to_str()).unwrap_or("");
    let mut lines = vec![MARKER.to_string(), format!("# {}", py_title(&name.replace('-', " ").replace('_', " "))), String::new()];
    let subs: Vec<&String> = folders.iter().filter(|item| Path::new(item).parent().map(|parent| parent.to_string_lossy().replace('\\', "/")).as_deref() == Some(folder)).collect();
    if !subs.is_empty() {
        lines.push("## Folders".into());
        lines.push(String::new());
        for sub in subs {
            let name = Path::new(sub).file_name().and_then(|name| name.to_str()).unwrap_or("");
            lines.push(format!("* [{name}]({name}/)"));
        }
        lines.push(String::new());
    }
    let mut records: Vec<&Record> = info.iter().filter(|record| Path::new(&record.rel).parent().map(|parent| parent.to_string_lossy().replace('\\', "/")).as_deref() == Some(folder)).collect();
    records.sort_by(|a, b| a.rel.cmp(&b.rel));
    if !records.is_empty() {
        lines.push("## Records".into());
        lines.push(String::new());
        for record in records {
            let name = Path::new(&record.rel).file_name().and_then(|name| name.to_str()).unwrap_or("");
            let mut item = format!("* [{}]({name})", record.title);
            if !record.description.is_empty() && !record.restricted {
                item.push_str(" - ");
                item.push_str(&record.description);
            }
            lines.push(item);
        }
    }
    let mut text = lines.join("\n");
    while text.ends_with(|ch: char| ch.is_whitespace()) {
        text.pop();
    }
    text.push('\n');
    text
}

fn print_counts(prefix: &str, counts: &[(String, i64)]) {
    let mut line = prefix.to_string();
    for (key, value) in counts {
        line.push(' ');
        line.push_str(key);
        line.push('=');
        line.push_str(&value.to_string());
    }
    println!("{line}");
}

fn atomic_write(path: &Path, data: &[u8], mode: Option<u32>, expect: Option<(u64, i64, i64, u64, u64)>) -> bool {
    if let Some(expect) = expect {
        let Ok(now) = fs::symlink_metadata(path) else {
            return false;
        };
        if stat_key(&now) != expect {
            return false;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let temp = path.with_file_name(format!(".{}.okfbf.{}.tmp", path.file_name().and_then(|name| name.to_str()).unwrap_or("file"), std::process::id()));
    let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(&temp) else {
        return false;
    };
    if file.write_all(data).is_err() || file.sync_all().is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    drop(file);
    let mode = mode.unwrap_or(0o644) & 0o777;
    let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(mode));
    if fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    true
}

fn stat_key(meta: &fs::Metadata) -> (u64, i64, i64, u64, u64) {
    (meta.size(), meta.mtime(), meta.ctime(), meta.ino(), meta.dev())
}

fn is_ours(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|raw| raw.split(|byte| *byte == b'\n').next().map(|line| line.strip_suffix(b"\r").unwrap_or(line) == MARKER.as_bytes()))
        .unwrap_or(false)
}

fn collect_records(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            collect_records(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("md")
            && path.file_name().and_then(|name| name.to_str()).map(|name| name != "index.md" && name != "log.md").unwrap_or(false)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            out.push(path);
        }
    }
}

fn collect_indexes(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            collect_indexes(&path, out);
        } else if path.file_name().and_then(|name| name.to_str()) == Some("index.md") {
            out.push(path);
        }
    }
}

fn parent_chain(folder: &str) -> Vec<String> {
    let mut only = Vec::new();
    let mut parent = PathBuf::from(folder);
    loop {
        let text = parent.to_string_lossy().replace('\\', "/");
        if text == "okf" || text == "." || text.is_empty() {
            break;
        }
        only.push(text);
        if !parent.pop() {
            break;
        }
    }
    only
}

fn field<'a>(fields: &'a [(String, FieldValue)], key: &str) -> Option<&'a FieldValue> {
    fields.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

fn bump(counts: &mut [(String, i64)], key: &str) {
    if let Some((_, value)) = counts.iter_mut().find(|(name, _)| name == key) {
        *value += 1;
    }
}

fn parts(path: &Path) -> Vec<String> {
    path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect()
}

fn split_lines(raw: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in raw.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(&raw[start..=index]);
            start = index + 1;
        }
    }
    if start < raw.len() {
        lines.push(&raw[start..]);
    }
    lines
}

fn trim_nl(line: &[u8]) -> &[u8] {
    let mut line = line;
    if line.ends_with(b"\n") {
        line = &line[..line.len() - 1];
    }
    if line.ends_with(b"\r") {
        line = &line[..line.len() - 1];
    }
    line
}

fn strip_list(text: &str) -> &str {
    let bytes = text.as_bytes();
    if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) && bytes.get(1).map(|byte| byte.is_ascii_whitespace()).unwrap_or(false) {
        return text[1..].trim_start();
    }
    if let Some(dot) = text.find(|ch| ch == '.' || ch == ')') {
        if text[..dot].chars().all(|ch| ch.is_ascii_digit()) && text[dot + 1..].starts_with(char::is_whitespace) {
            return text[dot + 1..].trim_start();
        }
    }
    text
}

fn py_title(text: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for ch in text.chars() {
        if start {
            out.extend(ch.to_uppercase());
            start = false;
        } else {
            out.extend(ch.to_lowercase());
        }
        if !ch.is_alphanumeric() {
            start = true;
        }
    }
    out
}

fn run_id_ok(value: &str) -> bool {
    value.starts_with("okfbf-") && value.len() <= 70 && value[6..].chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

fn utc_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs()).unwrap_or(0);
    // Manifest timestamp is informational; format matches the Python UTC stamp.
    let days = secs / 86400;
    let tod = secs % 86400;
    let (year, month, day) = civil(days as i64);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", tod / 3600, (tod % 3600) / 60, tod % 60)
}

fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

fn json_string(text: &str, ascii: bool) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || (ascii && !c.is_ascii()) => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn manifest_json(manifest: &Manifest) -> String {
    let mut edits = manifest.edits.clone();
    edits.sort_by(|a, b| a.rel.cmp(&b.rel));
    // Python writes edits in scan order, not sorted. Keep scan order.
    let _ = edits;
    let mut out = String::from("{\n");
    let mut first = true;
    let mut field = |key: &str, value: String| {
        if !first {
            out.push_str(",\n");
        }
        first = false;
        out.push_str(" \"");
        out.push_str(key);
        out.push_str("\": ");
        out.push_str(&value);
    };
    field("created_at", json_string(&manifest.created_at, true));
    field("edits", edits_json(&manifest.edits));
    field("format", "1".into());
    field("id", json_string(&manifest.id, true));
    field("index_created", strings_json(&manifest.index_created));
    field("index_refreshed", refreshed_json(&manifest.index_refreshed));
    field("preexisting_generated", strings_json(&manifest.preexisting_generated));
    field("skipped_changed", strings_json(&manifest.skipped_changed));
    field("state", json_string(&manifest.state, true));
    if let Some(undone) = &manifest.undone_at {
        field("undone_at", json_string(undone, true));
    }
    out.push_str("\n}\n");
    out
}

fn edits_json(edits: &[Plan]) -> String {
    if edits.is_empty() {
        return "[]".into();
    }
    let mut out = String::from("[\n");
    for (index, edit) in edits.iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        out.push_str("  {\n");
        out.push_str(&format!("   \"after_sha\": {},\n", json_string(&edit.after_sha, true)));
        out.push_str(&format!("   \"before_sha\": {},\n", json_string(&edit.before_sha, true)));
        out.push_str(&format!("   \"insert\": {},\n", json_string(&edit.insert, true)));
        out.push_str(&format!("   \"offset\": {},\n", edit.offset));
        out.push_str(&format!("   \"rel\": {}\n", json_string(&edit.rel, true)));
        out.push_str("  }");
    }
    out.push_str("\n ]");
    out
}

fn strings_json(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".into();
    }
    let mut out = String::from("[\n");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        out.push_str("  ");
        out.push_str(&json_string(item, true));
    }
    out.push_str("\n ]");
    out
}

fn refreshed_json(items: &[(String, String)]) -> String {
    if items.is_empty() {
        return "[]".into();
    }
    let mut out = String::from("[\n");
    for (index, (rel, before)) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        out.push_str("  {\n");
        out.push_str(&format!("   \"before\": {},\n", json_string(before, true)));
        out.push_str(&format!("   \"rel\": {}\n", json_string(rel, true)));
        out.push_str("  }");
    }
    out.push_str("\n ]");
    out
}

fn parse_manifest(text: &str) -> Option<Manifest> {
    let value = parse_json(text)?;
    let Json::Obj(map) = value else {
        return None;
    };
    let get = |key: &str| map.iter().find(|(name, _)| name == key).map(|(_, value)| value);
    let id = get("id")?.as_str()?.to_string();
    let state = get("state")?.as_str()?.to_string();
    let created_at = get("created_at").and_then(Json::as_str).unwrap_or("").to_string();
    let mut edits = Vec::new();
    if let Some(Json::Arr(items)) = get("edits") {
        for item in items {
            let Json::Obj(edit) = item else { continue };
            let field = |key: &str| edit.iter().find(|(name, _)| name == key).map(|(_, value)| value);
            edits.push(Plan {
                rel: field("rel")?.as_str()?.to_string(),
                offset: field("offset")?.as_i64()? as usize,
                insert: field("insert")?.as_str()?.to_string(),
                before_sha: field("before_sha")?.as_str()?.to_string(),
                after_sha: field("after_sha")?.as_str()?.to_string(),
                description: String::new(),
            });
        }
    }
    let index_created = string_list(get("index_created"));
    let mut index_refreshed = Vec::new();
    if let Some(Json::Arr(items)) = get("index_refreshed") {
        for item in items {
            let Json::Obj(entry) = item else { continue };
            let rel = entry.iter().find(|(name, _)| name == "rel")?.1.as_str()?.to_string();
            let before = entry.iter().find(|(name, _)| name == "before")?.1.as_str()?.to_string();
            index_refreshed.push((rel, before));
        }
    }
    Some(Manifest {
        id,
        state,
        created_at,
        edits,
        index_created,
        index_refreshed,
        preexisting_generated: string_list(get("preexisting_generated")),
        skipped_changed: string_list(get("skipped_changed")),
        undone_at: get("undone_at").and_then(Json::as_str).map(str::to_string),
    })
}

fn string_list(value: Option<&Json>) -> Vec<String> {
    match value {
        Some(Json::Arr(items)) => items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

enum Json {
    Null,
    Bool,
    Num(i64),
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
    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(value) => Some(*value),
            _ => None,
        }
    }
}

fn parse_json(text: &str) -> Option<Json> {
    let mut chars = text.chars().peekable();
    let value = parse_value(&mut chars)?;
    Some(value)
}

fn parse_value(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<Json> {
    skip(chars);
    match chars.peek().copied()? {
        'n' => {
            for expected in ['n', 'u', 'l', 'l'] {
                if chars.next()? != expected {
                    return None;
                }
            }
            Some(Json::Null)
        }
        't' | 'f' => {
            let word = if chars.peek() == Some(&'t') { "true" } else { "false" };
            for expected in word.chars() {
                if chars.next()? != expected {
                    return None;
                }
            }
            Some(Json::Bool)
        }
        '"' => Some(Json::Str(parse_string(chars)?)),
        '[' => {
            chars.next();
            let mut items = Vec::new();
            skip(chars);
            if chars.peek() == Some(&']') {
                chars.next();
                return Some(Json::Arr(items));
            }
            loop {
                items.push(parse_value(chars)?);
                skip(chars);
                match chars.next()? {
                    ',' => continue,
                    ']' => break,
                    _ => return None,
                }
            }
            Some(Json::Arr(items))
        }
        '{' => {
            chars.next();
            let mut items = Vec::new();
            skip(chars);
            if chars.peek() == Some(&'}') {
                chars.next();
                return Some(Json::Obj(items));
            }
            loop {
                skip(chars);
                let key = parse_string(chars)?;
                skip(chars);
                if chars.next()? != ':' {
                    return None;
                }
                let value = parse_value(chars)?;
                items.push((key, value));
                skip(chars);
                match chars.next()? {
                    ',' => continue,
                    '}' => break,
                    _ => return None,
                }
            }
            Some(Json::Obj(items))
        }
        '-' | '0'..='9' => {
            let mut raw = String::new();
            if chars.peek() == Some(&'-') {
                raw.push(chars.next()?);
            }
            while chars.peek().map(|ch| ch.is_ascii_digit()).unwrap_or(false) {
                raw.push(chars.next()?);
            }
            Some(Json::Num(raw.parse().ok()?))
        }
        _ => None,
    }
}

fn parse_string(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<String> {
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let mut hex = String::new();
                    for _ in 0..4 {
                        hex.push(chars.next()?);
                    }
                    let code = u32::from_str_radix(&hex, 16).ok()?;
                    out.push(char::from_u32(code)?);
                }
                other => out.push(other),
            },
            ch => out.push(ch),
        }
    }
}

fn skip(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while chars.peek().map(|ch| ch.is_whitespace()).unwrap_or(false) {
        chars.next();
    }
}

fn lead_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(.{20,}?[.!?])(\s|$)").unwrap())
}
fn wiki_alias() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\[([^\]|]+)\|([^\]]+)\]\]").unwrap())
}
fn wiki_plain() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\[([^\]]+)\]\]").unwrap())
}
fn md_link() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap())
}
fn strip_marks() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"[`*_~<>\[\]\"\\]"#).unwrap())
}
fn space_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn py_printable(ch: char) -> bool {
    let cp = ch as u32;
    NONPRINTABLE
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_err()
}

fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let ch = text[index..].chars().next().unwrap();
        let width = ch.len_utf8();
        let split = matches!(
            ch,
            '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
        );
        if split {
            lines.push(&text[start..index]);
            index += width;
            if ch == '\r' && text[index..].starts_with('\n') {
                index += 1;
            }
            start = index;
            continue;
        }
        index += width;
    }
    if start < text.len() || text.is_empty() && lines.is_empty() {
        if start < text.len() {
            lines.push(&text[start..]);
        }
    }
    lines
}

fn fail(message: &str) -> i32 {
    eprintln!("okf:error {message}");
    65
}

// Unicode ranges where CPython str.isprintable() is false.
const NONPRINTABLE: &[(u32, u32)] = &[
    (0x0, 0x1F),
    (0x7F, 0xA0),
    (0xAD, 0xAD),
    (0x378, 0x379),
    (0x380, 0x383),
    (0x38B, 0x38B),
    (0x38D, 0x38D),
    (0x3A2, 0x3A2),
    (0x530, 0x530),
    (0x557, 0x558),
    (0x58B, 0x58C),
    (0x590, 0x590),
    (0x5C8, 0x5CF),
    (0x5EB, 0x5EE),
    (0x5F5, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70E, 0x70F),
    (0x74B, 0x74C),
    (0x7B2, 0x7BF),
    (0x7FB, 0x7FC),
    (0x82E, 0x82F),
    (0x83F, 0x83F),
    (0x85C, 0x85D),
    (0x85F, 0x85F),
    (0x86B, 0x86F),
    (0x88F, 0x897),
    (0x8E2, 0x8E2),
    (0x984, 0x984),
    (0x98D, 0x98E),
    (0x991, 0x992),
    (0x9A9, 0x9A9),
    (0x9B1, 0x9B1),
    (0x9B3, 0x9B5),
    (0x9BA, 0x9BB),
    (0x9C5, 0x9C6),
    (0x9C9, 0x9CA),
    (0x9CF, 0x9D6),
    (0x9D8, 0x9DB),
    (0x9DE, 0x9DE),
    (0x9E4, 0x9E5),
    (0x9FF, 0xA00),
    (0xA04, 0xA04),
    (0xA0B, 0xA0E),
    (0xA11, 0xA12),
    (0xA29, 0xA29),
    (0xA31, 0xA31),
    (0xA34, 0xA34),
    (0xA37, 0xA37),
    (0xA3A, 0xA3B),
    (0xA3D, 0xA3D),
    (0xA43, 0xA46),
    (0xA49, 0xA4A),
    (0xA4E, 0xA50),
    (0xA52, 0xA58),
    (0xA5D, 0xA5D),
    (0xA5F, 0xA65),
    (0xA77, 0xA80),
    (0xA84, 0xA84),
    (0xA8E, 0xA8E),
    (0xA92, 0xA92),
    (0xAA9, 0xAA9),
    (0xAB1, 0xAB1),
    (0xAB4, 0xAB4),
    (0xABA, 0xABB),
    (0xAC6, 0xAC6),
    (0xACA, 0xACA),
    (0xACE, 0xACF),
    (0xAD1, 0xADF),
    (0xAE4, 0xAE5),
    (0xAF2, 0xAF8),
    (0xB00, 0xB00),
    (0xB04, 0xB04),
    (0xB0D, 0xB0E),
    (0xB11, 0xB12),
    (0xB29, 0xB29),
    (0xB31, 0xB31),
    (0xB34, 0xB34),
    (0xB3A, 0xB3B),
    (0xB45, 0xB46),
    (0xB49, 0xB4A),
    (0xB4E, 0xB54),
    (0xB58, 0xB5B),
    (0xB5E, 0xB5E),
    (0xB64, 0xB65),
    (0xB78, 0xB81),
    (0xB84, 0xB84),
    (0xB8B, 0xB8D),
    (0xB91, 0xB91),
    (0xB96, 0xB98),
    (0xB9B, 0xB9B),
    (0xB9D, 0xB9D),
    (0xBA0, 0xBA2),
    (0xBA5, 0xBA7),
    (0xBAB, 0xBAD),
    (0xBBA, 0xBBD),
    (0xBC3, 0xBC5),
    (0xBC9, 0xBC9),
    (0xBCE, 0xBCF),
    (0xBD1, 0xBD6),
    (0xBD8, 0xBE5),
    (0xBFB, 0xBFF),
    (0xC0D, 0xC0D),
    (0xC11, 0xC11),
    (0xC29, 0xC29),
    (0xC3A, 0xC3B),
    (0xC45, 0xC45),
    (0xC49, 0xC49),
    (0xC4E, 0xC54),
    (0xC57, 0xC57),
    (0xC5B, 0xC5C),
    (0xC5E, 0xC5F),
    (0xC64, 0xC65),
    (0xC70, 0xC76),
    (0xC8D, 0xC8D),
    (0xC91, 0xC91),
    (0xCA9, 0xCA9),
    (0xCB4, 0xCB4),
    (0xCBA, 0xCBB),
    (0xCC5, 0xCC5),
    (0xCC9, 0xCC9),
    (0xCCE, 0xCD4),
    (0xCD7, 0xCDC),
    (0xCDF, 0xCDF),
    (0xCE4, 0xCE5),
    (0xCF0, 0xCF0),
    (0xCF4, 0xCFF),
    (0xD0D, 0xD0D),
    (0xD11, 0xD11),
    (0xD45, 0xD45),
    (0xD49, 0xD49),
    (0xD50, 0xD53),
    (0xD64, 0xD65),
    (0xD80, 0xD80),
    (0xD84, 0xD84),
    (0xD97, 0xD99),
    (0xDB2, 0xDB2),
    (0xDBC, 0xDBC),
    (0xDBE, 0xDBF),
    (0xDC7, 0xDC9),
    (0xDCB, 0xDCE),
    (0xDD5, 0xDD5),
    (0xDD7, 0xDD7),
    (0xDE0, 0xDE5),
    (0xDF0, 0xDF1),
    (0xDF5, 0xE00),
    (0xE3B, 0xE3E),
    (0xE5C, 0xE80),
    (0xE83, 0xE83),
    (0xE85, 0xE85),
    (0xE8B, 0xE8B),
    (0xEA4, 0xEA4),
    (0xEA6, 0xEA6),
    (0xEBE, 0xEBF),
    (0xEC5, 0xEC5),
    (0xEC7, 0xEC7),
    (0xECF, 0xECF),
    (0xEDA, 0xEDB),
    (0xEE0, 0xEFF),
    (0xF48, 0xF48),
    (0xF6D, 0xF70),
    (0xF98, 0xF98),
    (0xFBD, 0xFBD),
    (0xFCD, 0xFCD),
    (0xFDB, 0xFFF),
    (0x10C6, 0x10C6),
    (0x10C8, 0x10CC),
    (0x10CE, 0x10CF),
    (0x1249, 0x1249),
    (0x124E, 0x124F),
    (0x1257, 0x1257),
    (0x1259, 0x1259),
    (0x125E, 0x125F),
    (0x1289, 0x1289),
    (0x128E, 0x128F),
    (0x12B1, 0x12B1),
    (0x12B6, 0x12B7),
    (0x12BF, 0x12BF),
    (0x12C1, 0x12C1),
    (0x12C6, 0x12C7),
    (0x12D7, 0x12D7),
    (0x1311, 0x1311),
    (0x1316, 0x1317),
    (0x135B, 0x135C),
    (0x137D, 0x137F),
    (0x139A, 0x139F),
    (0x13F6, 0x13F7),
    (0x13FE, 0x13FF),
    (0x1680, 0x1680),
    (0x169D, 0x169F),
    (0x16F9, 0x16FF),
    (0x1716, 0x171E),
    (0x1737, 0x173F),
    (0x1754, 0x175F),
    (0x176D, 0x176D),
    (0x1771, 0x1771),
    (0x1774, 0x177F),
    (0x17DE, 0x17DF),
    (0x17EA, 0x17EF),
    (0x17FA, 0x17FF),
    (0x180E, 0x180E),
    (0x181A, 0x181F),
    (0x1879, 0x187F),
    (0x18AB, 0x18AF),
    (0x18F6, 0x18FF),
    (0x191F, 0x191F),
    (0x192C, 0x192F),
    (0x193C, 0x193F),
    (0x1941, 0x1943),
    (0x196E, 0x196F),
    (0x1975, 0x197F),
    (0x19AC, 0x19AF),
    (0x19CA, 0x19CF),
    (0x19DB, 0x19DD),
    (0x1A1C, 0x1A1D),
    (0x1A5F, 0x1A5F),
    (0x1A7D, 0x1A7E),
    (0x1A8A, 0x1A8F),
    (0x1A9A, 0x1A9F),
    (0x1AAE, 0x1AAF),
    (0x1ACF, 0x1AFF),
    (0x1B4D, 0x1B4F),
    (0x1B7F, 0x1B7F),
    (0x1BF4, 0x1BFB),
    (0x1C38, 0x1C3A),
    (0x1C4A, 0x1C4C),
    (0x1C89, 0x1C8F),
    (0x1CBB, 0x1CBC),
    (0x1CC8, 0x1CCF),
    (0x1CFB, 0x1CFF),
    (0x1F16, 0x1F17),
    (0x1F1E, 0x1F1F),
    (0x1F46, 0x1F47),
    (0x1F4E, 0x1F4F),
    (0x1F58, 0x1F58),
    (0x1F5A, 0x1F5A),
    (0x1F5C, 0x1F5C),
    (0x1F5E, 0x1F5E),
    (0x1F7E, 0x1F7F),
    (0x1FB5, 0x1FB5),
    (0x1FC5, 0x1FC5),
    (0x1FD4, 0x1FD5),
    (0x1FDC, 0x1FDC),
    (0x1FF0, 0x1FF1),
    (0x1FF5, 0x1FF5),
    (0x1FFF, 0x200F),
    (0x2028, 0x202F),
    (0x205F, 0x206F),
    (0x2072, 0x2073),
    (0x208F, 0x208F),
    (0x209D, 0x209F),
    (0x20C1, 0x20CF),
    (0x20F1, 0x20FF),
    (0x218C, 0x218F),
    (0x2427, 0x243F),
    (0x244B, 0x245F),
    (0x2B74, 0x2B75),
    (0x2B96, 0x2B96),
    (0x2CF4, 0x2CF8),
    (0x2D26, 0x2D26),
    (0x2D28, 0x2D2C),
    (0x2D2E, 0x2D2F),
    (0x2D68, 0x2D6E),
    (0x2D71, 0x2D7E),
    (0x2D97, 0x2D9F),
    (0x2DA7, 0x2DA7),
    (0x2DAF, 0x2DAF),
    (0x2DB7, 0x2DB7),
    (0x2DBF, 0x2DBF),
    (0x2DC7, 0x2DC7),
    (0x2DCF, 0x2DCF),
    (0x2DD7, 0x2DD7),
    (0x2DDF, 0x2DDF),
    (0x2E5E, 0x2E7F),
    (0x2E9A, 0x2E9A),
    (0x2EF4, 0x2EFF),
    (0x2FD6, 0x2FEF),
    (0x2FFC, 0x3000),
    (0x3040, 0x3040),
    (0x3097, 0x3098),
    (0x3100, 0x3104),
    (0x3130, 0x3130),
    (0x318F, 0x318F),
    (0x31E4, 0x31EF),
    (0x321F, 0x321F),
    (0xA48D, 0xA48F),
    (0xA4C7, 0xA4CF),
    (0xA62C, 0xA63F),
    (0xA6F8, 0xA6FF),
    (0xA7CB, 0xA7CF),
    (0xA7D2, 0xA7D2),
    (0xA7D4, 0xA7D4),
    (0xA7DA, 0xA7F1),
    (0xA82D, 0xA82F),
    (0xA83A, 0xA83F),
    (0xA878, 0xA87F),
    (0xA8C6, 0xA8CD),
    (0xA8DA, 0xA8DF),
    (0xA954, 0xA95E),
    (0xA97D, 0xA97F),
    (0xA9CE, 0xA9CE),
    (0xA9DA, 0xA9DD),
    (0xA9FF, 0xA9FF),
    (0xAA37, 0xAA3F),
    (0xAA4E, 0xAA4F),
    (0xAA5A, 0xAA5B),
    (0xAAC3, 0xAADA),
    (0xAAF7, 0xAB00),
    (0xAB07, 0xAB08),
    (0xAB0F, 0xAB10),
    (0xAB17, 0xAB1F),
    (0xAB27, 0xAB27),
    (0xAB2F, 0xAB2F),
    (0xAB6C, 0xAB6F),
    (0xABEE, 0xABEF),
    (0xABFA, 0xABFF),
    (0xD7A4, 0xD7AF),
    (0xD7C7, 0xD7CA),
    (0xD7FC, 0xF8FF),
    (0xFA6E, 0xFA6F),
    (0xFADA, 0xFAFF),
    (0xFB07, 0xFB12),
    (0xFB18, 0xFB1C),
    (0xFB37, 0xFB37),
    (0xFB3D, 0xFB3D),
    (0xFB3F, 0xFB3F),
    (0xFB42, 0xFB42),
    (0xFB45, 0xFB45),
    (0xFBC3, 0xFBD2),
    (0xFD90, 0xFD91),
    (0xFDC8, 0xFDCE),
    (0xFDD0, 0xFDEF),
    (0xFE1A, 0xFE1F),
    (0xFE53, 0xFE53),
    (0xFE67, 0xFE67),
    (0xFE6C, 0xFE6F),
    (0xFE75, 0xFE75),
    (0xFEFD, 0xFF00),
    (0xFFBF, 0xFFC1),
    (0xFFC8, 0xFFC9),
    (0xFFD0, 0xFFD1),
    (0xFFD8, 0xFFD9),
    (0xFFDD, 0xFFDF),
    (0xFFE7, 0xFFE7),
    (0xFFEF, 0xFFFB),
    (0xFFFE, 0xFFFF),
    (0x1000C, 0x1000C),
    (0x10027, 0x10027),
    (0x1003B, 0x1003B),
    (0x1003E, 0x1003E),
    (0x1004E, 0x1004F),
    (0x1005E, 0x1007F),
    (0x100FB, 0x100FF),
    (0x10103, 0x10106),
    (0x10134, 0x10136),
    (0x1018F, 0x1018F),
    (0x1019D, 0x1019F),
    (0x101A1, 0x101CF),
    (0x101FE, 0x1027F),
    (0x1029D, 0x1029F),
    (0x102D1, 0x102DF),
    (0x102FC, 0x102FF),
    (0x10324, 0x1032C),
    (0x1034B, 0x1034F),
    (0x1037B, 0x1037F),
    (0x1039E, 0x1039E),
    (0x103C4, 0x103C7),
    (0x103D6, 0x103FF),
    (0x1049E, 0x1049F),
    (0x104AA, 0x104AF),
    (0x104D4, 0x104D7),
    (0x104FC, 0x104FF),
    (0x10528, 0x1052F),
    (0x10564, 0x1056E),
    (0x1057B, 0x1057B),
    (0x1058B, 0x1058B),
    (0x10593, 0x10593),
    (0x10596, 0x10596),
    (0x105A2, 0x105A2),
    (0x105B2, 0x105B2),
    (0x105BA, 0x105BA),
    (0x105BD, 0x105FF),
    (0x10737, 0x1073F),
    (0x10756, 0x1075F),
    (0x10768, 0x1077F),
    (0x10786, 0x10786),
    (0x107B1, 0x107B1),
    (0x107BB, 0x107FF),
    (0x10806, 0x10807),
    (0x10809, 0x10809),
    (0x10836, 0x10836),
    (0x10839, 0x1083B),
    (0x1083D, 0x1083E),
    (0x10856, 0x10856),
    (0x1089F, 0x108A6),
    (0x108B0, 0x108DF),
    (0x108F3, 0x108F3),
    (0x108F6, 0x108FA),
    (0x1091C, 0x1091E),
    (0x1093A, 0x1093E),
    (0x10940, 0x1097F),
    (0x109B8, 0x109BB),
    (0x109D0, 0x109D1),
    (0x10A04, 0x10A04),
    (0x10A07, 0x10A0B),
    (0x10A14, 0x10A14),
    (0x10A18, 0x10A18),
    (0x10A36, 0x10A37),
    (0x10A3B, 0x10A3E),
    (0x10A49, 0x10A4F),
    (0x10A59, 0x10A5F),
    (0x10AA0, 0x10ABF),
    (0x10AE7, 0x10AEA),
    (0x10AF7, 0x10AFF),
    (0x10B36, 0x10B38),
    (0x10B56, 0x10B57),
    (0x10B73, 0x10B77),
    (0x10B92, 0x10B98),
    (0x10B9D, 0x10BA8),
    (0x10BB0, 0x10BFF),
    (0x10C49, 0x10C7F),
    (0x10CB3, 0x10CBF),
    (0x10CF3, 0x10CF9),
    (0x10D28, 0x10D2F),
    (0x10D3A, 0x10E5F),
    (0x10E7F, 0x10E7F),
    (0x10EAA, 0x10EAA),
    (0x10EAE, 0x10EAF),
    (0x10EB2, 0x10EFC),
    (0x10F28, 0x10F2F),
    (0x10F5A, 0x10F6F),
    (0x10F8A, 0x10FAF),
    (0x10FCC, 0x10FDF),
    (0x10FF7, 0x10FFF),
    (0x1104E, 0x11051),
    (0x11076, 0x1107E),
    (0x110BD, 0x110BD),
    (0x110C3, 0x110CF),
    (0x110E9, 0x110EF),
    (0x110FA, 0x110FF),
    (0x11135, 0x11135),
    (0x11148, 0x1114F),
    (0x11177, 0x1117F),
    (0x111E0, 0x111E0),
    (0x111F5, 0x111FF),
    (0x11212, 0x11212),
    (0x11242, 0x1127F),
    (0x11287, 0x11287),
    (0x11289, 0x11289),
    (0x1128E, 0x1128E),
    (0x1129E, 0x1129E),
    (0x112AA, 0x112AF),
    (0x112EB, 0x112EF),
    (0x112FA, 0x112FF),
    (0x11304, 0x11304),
    (0x1130D, 0x1130E),
    (0x11311, 0x11312),
    (0x11329, 0x11329),
    (0x11331, 0x11331),
    (0x11334, 0x11334),
    (0x1133A, 0x1133A),
    (0x11345, 0x11346),
    (0x11349, 0x1134A),
    (0x1134E, 0x1134F),
    (0x11351, 0x11356),
    (0x11358, 0x1135C),
    (0x11364, 0x11365),
    (0x1136D, 0x1136F),
    (0x11375, 0x113FF),
    (0x1145C, 0x1145C),
    (0x11462, 0x1147F),
    (0x114C8, 0x114CF),
    (0x114DA, 0x1157F),
    (0x115B6, 0x115B7),
    (0x115DE, 0x115FF),
    (0x11645, 0x1164F),
    (0x1165A, 0x1165F),
    (0x1166D, 0x1167F),
    (0x116BA, 0x116BF),
    (0x116CA, 0x116FF),
    (0x1171B, 0x1171C),
    (0x1172C, 0x1172F),
    (0x11747, 0x117FF),
    (0x1183C, 0x1189F),
    (0x118F3, 0x118FE),
    (0x11907, 0x11908),
    (0x1190A, 0x1190B),
    (0x11914, 0x11914),
    (0x11917, 0x11917),
    (0x11936, 0x11936),
    (0x11939, 0x1193A),
    (0x11947, 0x1194F),
    (0x1195A, 0x1199F),
    (0x119A8, 0x119A9),
    (0x119D8, 0x119D9),
    (0x119E5, 0x119FF),
    (0x11A48, 0x11A4F),
    (0x11AA3, 0x11AAF),
    (0x11AF9, 0x11AFF),
    (0x11B0A, 0x11BFF),
    (0x11C09, 0x11C09),
    (0x11C37, 0x11C37),
    (0x11C46, 0x11C4F),
    (0x11C6D, 0x11C6F),
    (0x11C90, 0x11C91),
    (0x11CA8, 0x11CA8),
    (0x11CB7, 0x11CFF),
    (0x11D07, 0x11D07),
    (0x11D0A, 0x11D0A),
    (0x11D37, 0x11D39),
    (0x11D3B, 0x11D3B),
    (0x11D3E, 0x11D3E),
    (0x11D48, 0x11D4F),
    (0x11D5A, 0x11D5F),
    (0x11D66, 0x11D66),
    (0x11D69, 0x11D69),
    (0x11D8F, 0x11D8F),
    (0x11D92, 0x11D92),
    (0x11D99, 0x11D9F),
    (0x11DAA, 0x11EDF),
    (0x11EF9, 0x11EFF),
    (0x11F11, 0x11F11),
    (0x11F3B, 0x11F3D),
    (0x11F5A, 0x11FAF),
    (0x11FB1, 0x11FBF),
    (0x11FF2, 0x11FFE),
    (0x1239A, 0x123FF),
    (0x1246F, 0x1246F),
    (0x12475, 0x1247F),
    (0x12544, 0x12F8F),
    (0x12FF3, 0x12FFF),
    (0x13430, 0x1343F),
    (0x13456, 0x143FF),
    (0x14647, 0x167FF),
    (0x16A39, 0x16A3F),
    (0x16A5F, 0x16A5F),
    (0x16A6A, 0x16A6D),
    (0x16ABF, 0x16ABF),
    (0x16ACA, 0x16ACF),
    (0x16AEE, 0x16AEF),
    (0x16AF6, 0x16AFF),
    (0x16B46, 0x16B4F),
    (0x16B5A, 0x16B5A),
    (0x16B62, 0x16B62),
    (0x16B78, 0x16B7C),
    (0x16B90, 0x16E3F),
    (0x16E9B, 0x16EFF),
    (0x16F4B, 0x16F4E),
    (0x16F88, 0x16F8E),
    (0x16FA0, 0x16FDF),
    (0x16FE5, 0x16FEF),
    (0x16FF2, 0x16FFF),
    (0x187F8, 0x187FF),
    (0x18CD6, 0x18CFF),
    (0x18D09, 0x1AFEF),
    (0x1AFF4, 0x1AFF4),
    (0x1AFFC, 0x1AFFC),
    (0x1AFFF, 0x1AFFF),
    (0x1B123, 0x1B131),
    (0x1B133, 0x1B14F),
    (0x1B153, 0x1B154),
    (0x1B156, 0x1B163),
    (0x1B168, 0x1B16F),
    (0x1B2FC, 0x1BBFF),
    (0x1BC6B, 0x1BC6F),
    (0x1BC7D, 0x1BC7F),
    (0x1BC89, 0x1BC8F),
    (0x1BC9A, 0x1BC9B),
    (0x1BCA0, 0x1CEFF),
    (0x1CF2E, 0x1CF2F),
    (0x1CF47, 0x1CF4F),
    (0x1CFC4, 0x1CFFF),
    (0x1D0F6, 0x1D0FF),
    (0x1D127, 0x1D128),
    (0x1D173, 0x1D17A),
    (0x1D1EB, 0x1D1FF),
    (0x1D246, 0x1D2BF),
    (0x1D2D4, 0x1D2DF),
    (0x1D2F4, 0x1D2FF),
    (0x1D357, 0x1D35F),
    (0x1D379, 0x1D3FF),
    (0x1D455, 0x1D455),
    (0x1D49D, 0x1D49D),
    (0x1D4A0, 0x1D4A1),
    (0x1D4A3, 0x1D4A4),
    (0x1D4A7, 0x1D4A8),
    (0x1D4AD, 0x1D4AD),
    (0x1D4BA, 0x1D4BA),
    (0x1D4BC, 0x1D4BC),
    (0x1D4C4, 0x1D4C4),
    (0x1D506, 0x1D506),
    (0x1D50B, 0x1D50C),
    (0x1D515, 0x1D515),
    (0x1D51D, 0x1D51D),
    (0x1D53A, 0x1D53A),
    (0x1D53F, 0x1D53F),
    (0x1D545, 0x1D545),
    (0x1D547, 0x1D549),
    (0x1D551, 0x1D551),
    (0x1D6A6, 0x1D6A7),
    (0x1D7CC, 0x1D7CD),
    (0x1DA8C, 0x1DA9A),
    (0x1DAA0, 0x1DAA0),
    (0x1DAB0, 0x1DEFF),
    (0x1DF1F, 0x1DF24),
    (0x1DF2B, 0x1DFFF),
    (0x1E007, 0x1E007),
    (0x1E019, 0x1E01A),
    (0x1E022, 0x1E022),
    (0x1E025, 0x1E025),
    (0x1E02B, 0x1E02F),
    (0x1E06E, 0x1E08E),
    (0x1E090, 0x1E0FF),
    (0x1E12D, 0x1E12F),
    (0x1E13E, 0x1E13F),
    (0x1E14A, 0x1E14D),
    (0x1E150, 0x1E28F),
    (0x1E2AF, 0x1E2BF),
    (0x1E2FA, 0x1E2FE),
    (0x1E300, 0x1E4CF),
    (0x1E4FA, 0x1E7DF),
    (0x1E7E7, 0x1E7E7),
    (0x1E7EC, 0x1E7EC),
    (0x1E7EF, 0x1E7EF),
    (0x1E7FF, 0x1E7FF),
    (0x1E8C5, 0x1E8C6),
    (0x1E8D7, 0x1E8FF),
    (0x1E94C, 0x1E94F),
    (0x1E95A, 0x1E95D),
    (0x1E960, 0x1EC70),
    (0x1ECB5, 0x1ED00),
    (0x1ED3E, 0x1EDFF),
    (0x1EE04, 0x1EE04),
    (0x1EE20, 0x1EE20),
    (0x1EE23, 0x1EE23),
    (0x1EE25, 0x1EE26),
    (0x1EE28, 0x1EE28),
    (0x1EE33, 0x1EE33),
    (0x1EE38, 0x1EE38),
    (0x1EE3A, 0x1EE3A),
    (0x1EE3C, 0x1EE41),
    (0x1EE43, 0x1EE46),
    (0x1EE48, 0x1EE48),
    (0x1EE4A, 0x1EE4A),
    (0x1EE4C, 0x1EE4C),
    (0x1EE50, 0x1EE50),
    (0x1EE53, 0x1EE53),
    (0x1EE55, 0x1EE56),
    (0x1EE58, 0x1EE58),
    (0x1EE5A, 0x1EE5A),
    (0x1EE5C, 0x1EE5C),
    (0x1EE5E, 0x1EE5E),
    (0x1EE60, 0x1EE60),
    (0x1EE63, 0x1EE63),
    (0x1EE65, 0x1EE66),
    (0x1EE6B, 0x1EE6B),
    (0x1EE73, 0x1EE73),
    (0x1EE78, 0x1EE78),
    (0x1EE7D, 0x1EE7D),
    (0x1EE7F, 0x1EE7F),
    (0x1EE8A, 0x1EE8A),
    (0x1EE9C, 0x1EEA0),
    (0x1EEA4, 0x1EEA4),
    (0x1EEAA, 0x1EEAA),
    (0x1EEBC, 0x1EEEF),
    (0x1EEF2, 0x1EFFF),
    (0x1F02C, 0x1F02F),
    (0x1F094, 0x1F09F),
    (0x1F0AF, 0x1F0B0),
    (0x1F0C0, 0x1F0C0),
    (0x1F0D0, 0x1F0D0),
    (0x1F0F6, 0x1F0FF),
    (0x1F1AE, 0x1F1E5),
    (0x1F203, 0x1F20F),
    (0x1F23C, 0x1F23F),
    (0x1F249, 0x1F24F),
    (0x1F252, 0x1F25F),
    (0x1F266, 0x1F2FF),
    (0x1F6D8, 0x1F6DB),
    (0x1F6ED, 0x1F6EF),
    (0x1F6FD, 0x1F6FF),
    (0x1F777, 0x1F77A),
    (0x1F7DA, 0x1F7DF),
    (0x1F7EC, 0x1F7EF),
    (0x1F7F1, 0x1F7FF),
    (0x1F80C, 0x1F80F),
    (0x1F848, 0x1F84F),
    (0x1F85A, 0x1F85F),
    (0x1F888, 0x1F88F),
    (0x1F8AE, 0x1F8AF),
    (0x1F8B2, 0x1F8FF),
    (0x1FA54, 0x1FA5F),
    (0x1FA6E, 0x1FA6F),
    (0x1FA7D, 0x1FA7F),
    (0x1FA89, 0x1FA8F),
    (0x1FABE, 0x1FABE),
    (0x1FAC6, 0x1FACD),
    (0x1FADC, 0x1FADF),
    (0x1FAE9, 0x1FAEF),
    (0x1FAF9, 0x1FAFF),
    (0x1FB93, 0x1FB93),
    (0x1FBCB, 0x1FBEF),
    (0x1FBFA, 0x1FFFF),
    (0x2A6E0, 0x2A6FF),
    (0x2B73A, 0x2B73F),
    (0x2B81E, 0x2B81F),
    (0x2CEA2, 0x2CEAF),
    (0x2EBE1, 0x2F7FF),
    (0x2FA1E, 0x2FFFF),
    (0x3134B, 0x3134F),
    (0x323B0, 0xE00FF),
    (0xE01F0, 0x10FFFF),
];
