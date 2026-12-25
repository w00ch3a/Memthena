//! OKF v0.2 to v0.3 migration for one concept or a whole bundle.

use crate::frontmatter::{self, FieldValue};
use crate::okfval;
use crate::okfwrite;
use crate::visibility;
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "migrate-concept" => migrate_concept(args),
        "migrate-bundle" => migrate_bundle_cmd(args),
        "migrate-log" => migrate_log_cmd(args),
        _ => 64,
    }
}

fn migrate_concept(args: &[String]) -> i32 {
    let Some(file) = args.first().filter(|value| !value.starts_with('-')) else {
        return fail("invalid arguments");
    };
    let mut actor = None;
    let mut at = None;
    let mut hint = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--actor" => {
                actor = args.get(index + 1).cloned();
                index += 2;
            }
            "--at" => {
                at = args.get(index + 1).cloned();
                index += 2;
            }
            "--type-hint" => {
                hint = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return fail("invalid arguments"),
        }
    }
    let (Some(actor), Some(at)) = (actor, at) else {
        return fail("invalid arguments");
    };
    let path = PathBuf::from(file);
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(err) => return fail(&err.to_string()),
    };
    let doc = match frontmatter::parse_bytes(&raw) {
        Ok(doc) => doc,
        Err(err) => return fail(&err.to_string()),
    };
    let (mut fields, body) = match migrate_metadata(doc.fields, &doc.body, &actor, &at, hint.as_deref()) {
        Ok(value) => value,
        Err(err) => return fail(&err),
    };
    set_field(&mut fields, "brain_schema_version", FieldValue::Int(3));
    if let Err(err) = okfwrite::dump_document(&path, &fields, &body) {
        return fail(&err);
    }
    0
}

fn migrate_bundle_cmd(args: &[String]) -> i32 {
    let Some(bundle) = args.first().filter(|value| !value.starts_with('-')) else {
        return fail("invalid arguments");
    };
    let mut project_id = None;
    let mut title = None;
    let mut actor = None;
    let mut at = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--project-id" => {
                project_id = args.get(index + 1).cloned();
                index += 2;
            }
            "--title" => {
                title = args.get(index + 1).cloned();
                index += 2;
            }
            "--actor" => {
                actor = args.get(index + 1).cloned();
                index += 2;
            }
            "--at" => {
                at = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return fail("invalid arguments"),
        }
    }
    let (Some(project_id), Some(title), Some(actor), Some(at)) = (project_id, title, actor, at) else {
        return fail("invalid arguments");
    };
    match migrate_bundle(Path::new(bundle), &project_id, &title, &actor, &at) {
        Ok(()) => 0,
        Err(err) => fail(&err),
    }
}

fn migrate_bundle(root: &Path, project_id: &str, title: &str, actor: &str, at: &str) -> Result<(), String> {
    if !valid_actor(actor) {
        return Err(format!("invalid migration actor: {actor}"));
    }
    if !valid_datetime(at) {
        return Err(format!("invalid migration datetime: {at}"));
    }
    let index = root.join("index.md");
    refuse_symlink(&index)?;
    let mut old_metadata = Vec::new();
    let mut old_body = String::new();
    if index.is_file() {
        let text = read_text(&index)?;
        if text.starts_with("---") {
            let doc = frontmatter::parse_bytes(text.as_bytes()).map_err(|err| err.to_string())?;
            old_metadata = doc.fields;
            old_body = doc.body;
        } else {
            old_body = text;
        }
    }
    let project = root.join("project.md");
    refuse_symlink(&project)?;
    let mut created_from_index = false;
    if !project.exists() {
        created_from_index = true;
        let mut project_metadata = old_metadata.clone();
        project_metadata.retain(|(key, _)| key != "okf_version");
        set_default(&mut project_metadata, "type", FieldValue::Text("Project".into()));
        // type is forced below after setdefault title and id
        if field(&project_metadata, "type").is_none() {
            project_metadata.insert(0, ("type".into(), FieldValue::Text("Project".into())));
        } else {
            set_field(&mut project_metadata, "type", FieldValue::Text("Project".into()));
        }
        set_default(&mut project_metadata, "title", FieldValue::Text(title.to_string()));
        set_default(&mut project_metadata, "brain_project_id", FieldValue::Text(project_id.to_string()));
        set_field(&mut project_metadata, "brain_schema_version", FieldValue::Int(3));
        let body = if old_body.is_empty() {
            format!("# {title}\n\nCanonical filesystem-first durable memory.\n")
        } else {
            old_body.clone()
        };
        let (mut fields, body) = migrate_metadata(project_metadata, &body, actor, at, Some("Project"))?;
        set_field(&mut fields, "brain_schema_version", FieldValue::Int(3));
        okfwrite::dump_document(&project, &fields, &body)?;
    } else {
        let raw = fs::read(&project).map_err(|err| err.to_string())?;
        let doc = frontmatter::parse_bytes(&raw).map_err(|err| err.to_string())?;
        let (mut fields, body) = migrate_metadata(doc.fields.clone(), &doc.body, actor, at, Some("Project"))?;
        set_field(&mut fields, "brain_schema_version", FieldValue::Int(3));
        let (fields, _) = rewrite_v02_bare_paths(fields, &project, root);
        if fields != doc.fields || body != doc.body {
            okfwrite::dump_document(&project, &fields, &body)?;
        }
    }

    let index_meta = root_index_metadata(&old_metadata, created_from_index);
    let new_index_body = if !created_from_index && !old_body.trim().is_empty() && link_re().is_match(&old_body) {
        old_body.clone()
    } else {
        index_body(root)
    };
    if index_meta != old_metadata || new_index_body != old_body || !index.exists() {
        let rest: Vec<(String, FieldValue)> = index_meta.into_iter().filter(|(key, _)| key != "okf_version").collect();
        let mut text = String::from("---\nokf_version: \"0.3\"\n");
        if !rest.is_empty() {
            text.push_str(&crate::yamldump::safe_dump(&rest));
        }
        text.push_str("---\n");
        text.push_str(&new_index_body);
        okfwrite::atomic_write(&index, text.as_bytes())?;
    }

    let log = root.join("log.md");
    refuse_symlink(&log)?;
    if log.exists() {
        migrate_log(&log, &at[..at.len().min(10)])?;
    } else {
        let date = &at[..at.len().min(10)];
        okfwrite::atomic_write(
            &log,
            format!("# Directory Update Log\n\n## {date}\n* **Migration**: Converted to OKF v0.3.\n").as_bytes(),
        )?;
    }

    let mut paths = Vec::new();
    collect_md(root, &mut paths);
    paths.sort_by(|a, b| path_parts(a).cmp(&path_parts(b)));
    for path in paths {
        if is_dot_path(&path, root) || !inside_bundle(&path, root) {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if name == "index.md" || name == "log.md" || path == project {
            continue;
        }
        if path.symlink_metadata().map(|meta| meta.file_type().is_symlink()).unwrap_or(false) {
            continue;
        }
        let raw_text = read_text(&path)?;
        if !frontmatter_re().is_match(&raw_text) {
            continue;
        }
        let doc = frontmatter::parse_bytes(raw_text.as_bytes()).map_err(|err| err.to_string())?;
        if owner_only(field(&doc.fields, "brain_owner_only")) || visibility::secret_bearing(raw_text.as_bytes()) {
            continue;
        }
        let hint = concept_hint(&path, root);
        let type_missing = match field(&doc.fields, "type") {
            Some(FieldValue::Text(text)) => text.trim().is_empty(),
            Some(_) => true,
            None => true,
        };
        if type_missing && hint.is_none() {
            continue;
        }
        let (mut fields, body) = migrate_metadata(doc.fields.clone(), &doc.body, actor, at, hint)?;
        set_field(&mut fields, "brain_schema_version", FieldValue::Int(3));
        let (fields, _) = rewrite_v02_bare_paths(fields, &path, root);
        if fields != doc.fields || body != doc.body {
            okfwrite::dump_document(&path, &fields, &body)?;
        }
    }

    let (issues, _, _) = okfval::validate_detailed(root);
    if !issues.is_empty() {
        let rendered = issues
            .iter()
            .take(10)
            .map(|(path, issue)| format!("{}: {issue}", path.display()))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!("post-migration OKF validation failed: {rendered}"));
    }
    Ok(())
}

fn migrate_metadata(
    mut fields: Vec<(String, FieldValue)>,
    body: &str,
    actor: &str,
    at: &str,
    hint: Option<&str>,
) -> Result<(Vec<(String, FieldValue)>, String), String> {
    let type_ok = matches!(field(&fields, "type"), Some(FieldValue::Text(text)) if !text.trim().is_empty());
    if !type_ok {
        let Some(hint) = hint else {
            return Err("cannot derive missing concept type".into());
        };
        set_field(&mut fields, "type", FieldValue::Text(hint.to_string()));
    }
    let status = status_for(&fields);
    set_field(&mut fields, "status", FieldValue::Text(status));
    let legacy = take_field(&mut fields, "timestamp");
    if field(&fields, "generated").is_none() {
        fields.push((
            "generated".into(),
            FieldValue::Map(vec![
                ("by".into(), FieldValue::Text(actor.to_string())),
                ("at".into(), FieldValue::Text(at.to_string())),
            ]),
        ));
        if let Some(legacy) = legacy {
            fields.push(("brain_legacy_timestamp".into(), FieldValue::Text(scalar_text(&legacy))));
        }
    }
    let (new_body, citations, scopes) = extract_citations(body);
    if !citations.is_empty() {
        match field(&fields, "sources").cloned() {
            None => fields.push(("sources".into(), FieldValue::List(citations))),
            Some(FieldValue::List(mut existing)) => {
                existing.extend(citations);
                set_field(&mut fields, "sources", FieldValue::List(existing));
            }
            Some(existing) => {
                let mut list = vec![existing];
                list.extend(citations);
                set_field(&mut fields, "sources", FieldValue::List(list));
            }
        }
    }
    if !scopes.is_empty() {
        let scope_values = scopes.into_iter().map(FieldValue::Text).collect::<Vec<_>>();
        match field(&fields, "brain_legacy_citation_scopes").cloned() {
            Some(FieldValue::List(mut existing)) => {
                existing.extend(scope_values);
                set_field(&mut fields, "brain_legacy_citation_scopes", FieldValue::List(existing));
            }
            _ => fields.push(("brain_legacy_citation_scopes".into(), FieldValue::List(scope_values))),
        }
    }
    if field(&fields, "verified").is_none() {
        let reviewer = field(&fields, "brain_reviewed_by").cloned();
        let reviewed_at = field(&fields, "brain_reviewed_at").cloned();
        if let (Some(FieldValue::Text(reviewer)), Some(reviewed_at)) = (reviewer, reviewed_at) {
            if valid_actor(&reviewer) && valid_timestamp(&reviewed_at) {
                fields.push((
                    "verified".into(),
                    FieldValue::Map(vec![
                        ("by".into(), FieldValue::Text(reviewer)),
                        ("at".into(), FieldValue::Text(scalar_text(&reviewed_at))),
                    ]),
                ));
            }
        }
    }
    Ok((fields, new_body))
}

fn extract_citations(body: &str) -> (String, Vec<FieldValue>, Vec<String>) {
    let lines = split_keep(body);
    let mut start = None;
    let mut end = lines.len();
    for (index, line) in lines.iter().enumerate() {
        if citation_heading(line) {
            start = Some(index);
            continue;
        }
        if let Some(start) = start {
            if index > start && top_heading(line) {
                end = index;
                break;
            }
        }
    }
    let Some(start) = start else {
        return (body.to_string(), Vec::new(), Vec::new());
    };
    let mut sources = Vec::new();
    let mut scopes = Vec::new();
    for line in &lines[start + 1..end] {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let item = strip_bullet(text);
        if let Some((title, resource)) = markdown_link(item) {
            sources.push(FieldValue::Map(vec![
                ("resource".into(), FieldValue::Text(resource)),
                ("title".into(), FieldValue::Text(title)),
            ]));
        } else if uri_re().is_match(item) && !item.contains(char::is_whitespace) {
            sources.push(FieldValue::Map(vec![("resource".into(), FieldValue::Text(item.to_string()))]));
        } else {
            scopes.push(item.to_string());
        }
    }
    let mut replacement = lines[..start].to_vec();
    replacement.extend_from_slice(&lines[end..]);
    while replacement.last().map(|line| line.trim().is_empty()).unwrap_or(false) {
        replacement.pop();
    }
    let mut text = replacement.concat();
    while text.ends_with(|ch: char| ch.is_whitespace()) {
        text.pop();
    }
    text.push('\n');
    (text, sources, scopes)
}

fn rewrite_v02_bare_paths(mut fields: Vec<(String, FieldValue)>, path: &Path, root: &Path) -> (Vec<(String, FieldValue)>, usize) {
    let mut changed = 0;
    for key in ["resource", "computation", "superseded_by"] {
        if let Some(value) = field(&fields, key).cloned() {
            let (next, did) = rewrite_one(&value, path, root);
            if did {
                set_field(&mut fields, key, next);
                changed += 1;
            }
        }
    }
    for family in ["executor", "attester"] {
        if let Some(FieldValue::Map(mut map)) = field(&fields, family).cloned() {
            if let Some(resource) = field(&map, "resource").cloned() {
                let (next, did) = rewrite_one(&resource, path, root);
                if did {
                    set_field(&mut map, "resource", next);
                    set_field(&mut fields, family, FieldValue::Map(map));
                    changed += 1;
                }
            }
        }
    }
    match field(&fields, "sources").cloned() {
        Some(FieldValue::List(mut items)) => {
            for item in &mut items {
                if let FieldValue::Map(map) = item {
                    if let Some(resource) = field(map, "resource").cloned() {
                        let (next, did) = rewrite_one(&resource, path, root);
                        if did {
                            set_field(map, "resource", next);
                            changed += 1;
                        }
                    }
                }
            }
            set_field(&mut fields, "sources", FieldValue::List(items));
        }
        Some(FieldValue::Map(mut map)) => {
            if let Some(resource) = field(&map, "resource").cloned() {
                let (next, did) = rewrite_one(&resource, path, root);
                if did {
                    set_field(&mut map, "resource", next);
                    set_field(&mut fields, "sources", FieldValue::Map(map));
                    changed += 1;
                }
            }
        }
        _ => {}
    }
    (fields, changed)
}

fn rewrite_one(value: &FieldValue, path: &Path, root: &Path) -> (FieldValue, bool) {
    let FieldValue::Text(raw_value) = value else {
        return (value.clone(), false);
    };
    let raw = raw_value.trim();
    if raw.is_empty() || raw.starts_with('/') || uri_re().is_match(raw) || raw.starts_with("./") || raw.starts_with("../") {
        return (value.clone(), false);
    }
    if path.parent().and_then(|parent| fs::canonicalize(parent).ok()) == fs::canonicalize(root).ok() {
        return (value.clone(), false);
    }
    let (kind, resolved) = resolve_okf_path(raw, path, root, Some("0.2"));
    if kind == "v02-fallback" && resolved.is_some() {
        return (FieldValue::Text(format!("/{}", raw.trim_start_matches('/'))), true);
    }
    (value.clone(), false)
}

fn resolve_okf_path(value: &str, containing: &Path, root: &Path, okf_version: Option<&str>) -> (&'static str, Option<PathBuf>) {
    let raw = value.trim();
    if raw.is_empty() {
        return ("invalid", None);
    }
    if uri_re().is_match(raw) {
        return ("url", None);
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
        if !inside_bundle(&cand, &root_abs) {
            return ("external", None);
        }
        return ("bundle", Some(cand));
    }
    let cand = normpath(&file_abs.parent().unwrap_or(Path::new(".")).join(&decoded));
    if !inside_bundle(&cand, &root_abs) {
        return ("external", None);
    }
    if cand.exists() {
        return ("bundle", Some(cand));
    }
    if allow_v02(okf_version) {
        let fallback = normpath(&root_abs.join(&decoded));
        if inside_bundle(&fallback, &root_abs) && fallback.exists() {
            return ("v02-fallback", Some(fallback));
        }
    }
    ("bundle", Some(cand))
}

fn migrate_log_cmd(args: &[String]) -> i32 {
    let mut file = None;
    let mut date = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--file" => {
                file = args.get(index + 1).cloned();
                index += 2;
            }
            "--date" => {
                date = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return fail("invalid arguments"),
        }
    }
    let (Some(file), Some(date)) = (file, date) else {
        return fail("invalid arguments");
    };
    match migrate_log(Path::new(&file), &date) {
        Ok(()) => 0,
        Err(message) => fail(&message),
    }
}

fn migrate_log(path: &Path, migration_date: &str) -> Result<(), String> {
    let text = read_text(path)?;
    let text = if text.starts_with("---") {
        frontmatter::parse_bytes(text.as_bytes()).map_err(|err| err.to_string())?.body
    } else {
        text
    };
    let mut preamble = Vec::new();
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        if let Some(date) = heading_date(raw) {
            current = Some(date.clone());
            if !groups.iter().any(|(key, _)| key == &date) {
                groups.push((date, Vec::new()));
            }
            continue;
        }
        if let Some((date, rest)) = dated_item(raw) {
            current = Some(date.clone());
            let entry = groups.iter_mut().find(|(key, _)| key == &date);
            if let Some((_, lines)) = entry {
                lines.push(format!("* **Update**: {rest}"));
            } else {
                groups.push((date, vec![format!("* **Update**: {rest}")]));
            }
            continue;
        }
        if let Some(date) = &current {
            if let Some((_, lines)) = groups.iter_mut().find(|(key, _)| key == date) {
                if !raw.is_empty() || !lines.is_empty() {
                    lines.push(raw.to_string());
                }
            }
        } else {
            preamble.push(raw.to_string());
        }
    }
    if groups.is_empty() {
        groups.push((migration_date.to_string(), vec!["* **Migration**: Converted to OKF v0.3.".into()]));
    }
    let mut output = if preamble.iter().any(|line| !line.trim().is_empty()) {
        preamble
    } else {
        vec!["# Directory Update Log".into()]
    };
    while output.last().map(|line| line.trim().is_empty()).unwrap_or(false) {
        output.pop();
    }
    groups.sort_by(|a, b| b.0.cmp(&a.0));
    for (date, mut entries) in groups {
        while entries.first().map(|line| line.trim().is_empty()).unwrap_or(false) {
            entries.remove(0);
        }
        while entries.last().map(|line| line.trim().is_empty()).unwrap_or(false) {
            entries.pop();
        }
        output.push(String::new());
        output.push(format!("## {date}"));
        output.extend(entries);
    }
    let mut text = output.join("\n");
    while text.ends_with(|ch: char| ch.is_whitespace()) {
        text.pop();
    }
    text.push('\n');
    okfwrite::atomic_write(path, text.as_bytes())
}

fn index_body(root: &Path) -> String {
    let mut lines = vec!["# LLM-Brain Knowledge".to_string(), String::new(), "## Project".to_string(), String::new()];
    if root.join("project.md").is_file() {
        lines.push("* [Project](project.md) - Project identity and scope.".into());
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir() && !path.file_name().and_then(|name| name.to_str()).unwrap_or("").starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    dirs.sort_by(|a, b| path_parts(a).cmp(&path_parts(b)));
    let mut groups = Vec::new();
    for directory in dirs {
        if has_concept_md(&directory, root) {
            let name = directory.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string();
            groups.push((name.replace('-', " ").split(' ').map(title_word).collect::<Vec<_>>().join(" "), name));
        }
    }
    if !groups.is_empty() {
        lines.push(String::new());
        lines.push("## Knowledge".into());
        lines.push(String::new());
        for (title, name) in groups {
            lines.push(format!("* [{title}]({name}/) - {title} concepts."));
        }
    }
    let mut text = lines.join("\n");
    while text.ends_with(|ch: char| ch.is_whitespace()) {
        text.pop();
    }
    text.push('\n');
    text
}

fn root_index_metadata(old: &[(String, FieldValue)], created_from_index: bool) -> Vec<(String, FieldValue)> {
    if created_from_index {
        return vec![("okf_version".into(), FieldValue::Text("0.3".into()))];
    }
    let mut preserved = old.to_vec();
    set_field(&mut preserved, "okf_version", FieldValue::Text("0.3".into()));
    preserved
}

fn status_for(fields: &[(String, FieldValue)]) -> String {
    if let Some(raw) = field(fields, "status") {
        if !absent(raw) {
            if let FieldValue::Text(text) = raw {
                if matches!(text.as_str(), "draft" | "stable" | "deprecated") {
                    return text.clone();
                }
                if !text.trim().is_empty() {
                    return text.trim().to_string();
                }
            }
        }
    }
    if matches!(field(fields, "type"), Some(FieldValue::Text(text)) if text == "Retraction") {
        return "stable".into();
    }
    let state = field(fields, "brain_review_state")
        .or_else(|| field(fields, "review_state"))
        .map(scalar_text)
        .unwrap_or_default();
    match state.as_str() {
        "approved" => "stable".into(),
        "proposed" | "draft" | "needs-validation" => "draft".into(),
        "rejected" | "superseded" => "deprecated".into(),
        _ => "stable".into(),
    }
}

fn concept_hint(path: &Path, root: &Path) -> Option<&'static str> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = relative.components();
    let first = parts.next()?.as_os_str().to_str()?;
    parts.next()?;
    match first {
        "claims" => Some("Claim"),
        "procedures" => Some("Procedure"),
        "topics" => Some("Topic"),
        "retractions" => Some("Retraction"),
        "references" => Some("Reference"),
        "computations" => Some("Attested Computation"),
        _ => None,
    }
}

fn valid_actor(value: &str) -> bool {
    actor_re().is_match(value)
}

fn valid_datetime(value: &str) -> bool {
    let text = value.trim();
    if text.is_empty() || date_re().is_match(text) {
        return false;
    }
    parse_rfc3339(text).is_some()
}

fn valid_timestamp(value: &FieldValue) -> bool {
    match value {
        FieldValue::Text(text) => {
            let text = text.trim();
            if text.is_empty() {
                return false;
            }
            if date_re().is_match(text) {
                return true;
            }
            parse_rfc3339(text).is_some()
        }
        _ => false,
    }
}

fn parse_rfc3339(text: &str) -> Option<()> {
    let normalized = text.replace('Z', "+00:00").replace('z', "+00:00");
    // Accept the same offset forms datetime.fromisoformat accepts for migration stamps.
    if normalized.len() < 19 {
        return None;
    }
    let (stamp, offset) = normalized.split_at(19);
    if stamp.as_bytes().get(10) != Some(&b'T') && stamp.as_bytes().get(10) != Some(&b' ') {
        return None;
    }
    if !(offset.starts_with('+') || offset.starts_with('-')) {
        return None;
    }
    Some(())
}

fn absent(value: &FieldValue) -> bool {
    match value {
        FieldValue::Null => true,
        FieldValue::Text(text) => text.is_empty(),
        FieldValue::List(items) => items.is_empty(),
        _ => false,
    }
}

fn owner_only(value: Option<&FieldValue>) -> bool {
    let Some(value) = value else {
        return false;
    };
    scalar_text(value).trim().trim_matches(|ch| ch == '"' || ch == '\'').trim().eq_ignore_ascii_case("true")
}

fn scalar_text(value: &FieldValue) -> String {
    match value {
        FieldValue::Null => String::new(),
        FieldValue::Bool(true) => "true".into(),
        FieldValue::Bool(false) => "false".into(),
        FieldValue::Int(n) => n.to_string(),
        FieldValue::Real(text) | FieldValue::Text(text) => text.clone(),
        FieldValue::List(_) | FieldValue::Map(_) => String::new(),
    }
}

fn field<'a>(fields: &'a [(String, FieldValue)], key: &str) -> Option<&'a FieldValue> {
    fields.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

fn set_field(fields: &mut Vec<(String, FieldValue)>, key: &str, value: FieldValue) {
    if let Some(slot) = fields.iter_mut().find(|(name, _)| name == key) {
        slot.1 = value;
    } else {
        fields.push((key.to_string(), value));
    }
}

fn set_default(fields: &mut Vec<(String, FieldValue)>, key: &str, value: FieldValue) {
    if field(fields, key).is_none() {
        fields.push((key.to_string(), value));
    }
}

fn take_field(fields: &mut Vec<(String, FieldValue)>, key: &str) -> Option<FieldValue> {
    let index = fields.iter().position(|(name, _)| name == key)?;
    Some(fields.remove(index).1)
}

fn read_text(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|err| err.to_string())?;
    String::from_utf8(raw).map_err(|_| "not valid UTF-8".into())
}

fn refuse_symlink(path: &Path) -> Result<(), String> {
    if path.symlink_metadata().map(|meta| meta.file_type().is_symlink()).unwrap_or(false) {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        return Err(format!("refusing to read or write through symlink: {name}"));
    }
    Ok(())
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

fn has_concept_md(dir: &Path, root: &Path) -> bool {
    let mut paths = Vec::new();
    collect_md(dir, &mut paths);
    paths.iter().any(|path| {
        path.file_name().and_then(|name| name.to_str()).map(|name| name != "index.md" && name != "log.md").unwrap_or(false)
            && !is_dot_path(path, root)
    })
}

fn is_dot_path(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root)
        .map(|rel| rel.components().any(|part| part.as_os_str().to_str().unwrap_or("").starts_with('.')))
        .unwrap_or(true)
}

fn inside_bundle(candidate: &Path, root: &Path) -> bool {
    let Ok(root_real) = fs::canonicalize(root) else {
        return false;
    };
    let cand = fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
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

fn path_parts(path: &Path) -> Vec<String> {
    path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect()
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

fn split_keep(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if ch == '\n' {
            lines.push(text[start..=index].to_string());
            start = index + 1;
        }
    }
    if start < text.len() {
        lines.push(text[start..].to_string());
    }
    lines
}

fn citation_heading(line: &str) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    trimmed == "# Citations" || trimmed.starts_with("# Citations") && trimmed["# Citations".len()..].chars().all(|ch| ch == ' ' || ch == '\t')
}

fn top_heading(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.first() == Some(&b'#') && bytes.get(1) != Some(&b'#') && matches!(bytes.get(1), Some(b' ' | b'\t'))
}

fn strip_bullet(text: &str) -> &str {
    let bytes = text.as_bytes();
    if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) && matches!(bytes.get(1), Some(b' ' | b'\t')) {
        text[1..].trim_start_matches([' ', '\t'])
    } else {
        text
    }
}

fn markdown_link(text: &str) -> Option<(String, String)> {
    let text = text.strip_prefix('[')?;
    let (title, rest) = text.split_once("](")?;
    let resource = rest.strip_suffix(')')?;
    if title.contains(']') || resource.contains(')') {
        return None;
    }
    Some((title.to_string(), resource.to_string()))
}

fn heading_date(line: &str) -> Option<String> {
    let rest = line.strip_prefix("##")?;
    let rest = rest.trim_start_matches([' ', '\t']);
    if date_re().is_match(rest.trim_end()) && rest.trim_end().len() == 10 {
        Some(rest.trim_end().to_string())
    } else {
        None
    }
}

fn dated_item(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix('-').or_else(|| line.strip_prefix('*'))?;
    let rest = rest.trim_start_matches([' ', '\t']);
    let (date, tail) = rest.split_once(':')?;
    if date_re().is_match(date) {
        Some((date.to_string(), tail.trim_start().to_string()))
    } else {
        None
    }
}

fn title_word(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn actor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:[A-Za-z][A-Za-z0-9+.-]*:[^\s]+|[A-Za-z0-9_.-]+/[A-Za-z0-9_.:+-]+)$").unwrap())
}

fn date_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap())
}

fn uri_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*:").unwrap())
}

fn link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[[^\]]+\]\([^)]+\)").unwrap())
}

fn frontmatter_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?sm)\A---[ \t]*\r?\n.*?^---[ \t]*\r?\n").unwrap())
}

fn fail(message: &str) -> i32 {
    eprintln!("okf:error {message}");
    65
}
