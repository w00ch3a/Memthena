//! OKF bundle audit and validation. Output matches lib/okf.py.

use crate::frontmatter::{self, Document, FieldValue};
use crate::visibility;
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

const RESERVED: [&str; 2] = ["index.md", "log.md"];
const SUPPORTED: [&str; 2] = ["0.2", "0.3"];

pub fn validate_bundle(root: &Path) -> i32 {
    let (issues, warnings, concepts) = validate_detailed(root);
    for (path, warn) in &warnings {
        println!("okf:warn path={} warning={warn}", path_text(path));
    }
    for (path, issue) in &issues {
        println!("okf:error path={} issue={issue}", path_text(path));
    }
    println!(
        "okf bundle={} version=0.3 concepts={concepts} errors={} warnings={}",
        root.display(),
        issues.len(),
        warnings.len()
    );
    if issues.is_empty() {
        0
    } else {
        1
    }
}

pub fn audit_bundle(root: &Path, json: bool) -> i32 {
    let counts = audit_counts(root);
    if json {
        println!(
            "{{\"bare_path_fields\":{},\"invalid_reserved\":{},\"invalid_standard_fields\":{},\"legacy_citations\":{},\"legacy_timestamps\":{},\"malformed_frontmatter\":{},\"missing_types\":{},\"okf_v02_bundles\":{}}}",
            counts.bare_path_fields,
            counts.invalid_reserved,
            counts.invalid_standard_fields,
            counts.legacy_citations,
            counts.legacy_timestamps,
            counts.malformed_frontmatter,
            counts.missing_types,
            counts.okf_v02_bundles
        );
    } else {
        println!(
            "malformed_frontmatter={} missing_types={} invalid_reserved={} legacy_timestamps={} legacy_citations={} invalid_standard_fields={} okf_v02_bundles={} bare_path_fields={}",
            counts.malformed_frontmatter,
            counts.missing_types,
            counts.invalid_reserved,
            counts.legacy_timestamps,
            counts.legacy_citations,
            counts.invalid_standard_fields,
            counts.okf_v02_bundles,
            counts.bare_path_fields
        );
    }
    0
}

struct Counts {
    malformed_frontmatter: u64,
    missing_types: u64,
    invalid_reserved: u64,
    legacy_timestamps: u64,
    legacy_citations: u64,
    invalid_standard_fields: u64,
    okf_v02_bundles: u64,
    bare_path_fields: u64,
}

fn audit_counts(root: &Path) -> Counts {
    let mut counts = Counts {
        malformed_frontmatter: 0,
        missing_types: 0,
        invalid_reserved: 0,
        legacy_timestamps: 0,
        legacy_citations: 0,
        invalid_standard_fields: 0,
        okf_v02_bundles: 0,
        bare_path_fields: 0,
    };
    if !root.is_dir() {
        return counts;
    }
    let ver = bundle_okf_version(root);
    if ver.as_deref().map(allow_v02).unwrap_or(true) {
        counts.okf_v02_bundles = 1;
    }
    for path in walk_md(root) {
        if is_dot_path(&path, root) || !inside_bundle(&path, root) {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if RESERVED.contains(&name) {
            match reserved_diagnostics(&path, root) {
                Ok((issues, _)) => counts.invalid_reserved += issues.len() as u64,
                Err(_) => {
                    counts.invalid_reserved += 1;
                    counts.malformed_frontmatter += 1;
                }
            }
            continue;
        }
        let raw = match read_text(&path) {
            Ok(text) => text,
            Err(_) => {
                counts.malformed_frontmatter += 1;
                continue;
            }
        };
        if !frontmatter_match(&raw) {
            if raw.starts_with("---") {
                counts.malformed_frontmatter += 1;
            } else {
                counts.missing_types += 1;
            }
            continue;
        }
        let doc = match frontmatter::parse_text(&raw, raw.as_bytes().to_vec()) {
            Ok(doc) => doc,
            Err(_) => {
                counts.malformed_frontmatter += 1;
                continue;
            }
        };
        if owner_only(doc.get("brain_owner_only")) || visibility::secret_bearing(raw.as_bytes()) {
            continue;
        }
        if !nonempty_text(doc.get("type")) {
            counts.missing_types += 1;
            continue;
        }
        if doc.get("timestamp").is_some() {
            counts.legacy_timestamps += 1;
        }
        if has_citations(&doc.body) {
            counts.legacy_citations += 1;
        }
        let (issues, _) = concept_diagnostics(&doc);
        counts.invalid_standard_fields += issues.len() as u64;
        counts.bare_path_fields += count_bare_paths(&doc, &path, root);
    }
    counts
}

pub fn validate_detailed(root: &Path) -> (Vec<(PathBuf, String)>, Vec<(PathBuf, String)>, u64) {
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let mut concepts = 0u64;
    if !root.is_dir() {
        issues.push((root.to_path_buf(), "bundle directory missing".into()));
        return (issues, warnings, concepts);
    }
    for path in walk_md(root) {
        if is_dot_path(&path, root) {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if !inside_bundle(&path, root) {
            warnings.push((rel, "symlink escapes bundle root; skipped".into()));
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if RESERVED.contains(&name) {
            match reserved_diagnostics(&path, root) {
                Ok((errs, warns)) => {
                    issues.extend(errs.into_iter().map(|issue| (rel.clone(), issue)));
                    warnings.extend(warns.into_iter().map(|warn| (rel.clone(), warn)));
                }
                Err(err) => issues.push((rel, err)),
            }
            continue;
        }
        let raw = match read_text(&path) {
            Ok(text) => text,
            Err(err) => {
                issues.push((rel, err));
                continue;
            }
        };
        if !frontmatter_match(&raw) {
            if raw.starts_with("---") {
                issues.push((rel, "missing or unterminated YAML frontmatter".into()));
            } else {
                warnings.push((
                    rel,
                    "non-concept markdown file (no frontmatter); skipped".into(),
                ));
            }
            continue;
        }
        let doc = match frontmatter::parse_text(&raw, raw.as_bytes().to_vec()) {
            Ok(doc) => doc,
            Err(err) => {
                issues.push((rel, err.to_string()));
                continue;
            }
        };
        if !nonempty_text(doc.get("type")) {
            warnings.push((
                rel,
                "non-concept markdown file (missing type); skipped".into(),
            ));
            continue;
        }
        concepts += 1;
        let (errs, warns) = concept_diagnostics(&doc);
        issues.extend(errs.into_iter().map(|issue| (rel.clone(), issue)));
        warnings.extend(warns.into_iter().map(|warn| (rel.clone(), warn)));
    }
    (issues, warnings, concepts)
}

fn reserved_diagnostics(path: &Path, root: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let raw = read_text(path)?;
    let (metadata, body) = if raw.starts_with("---") {
        let doc = frontmatter::parse_text(&raw, raw.as_bytes().to_vec()).map_err(|e| e.to_string())?;
        (Some(doc), String::new())
    } else {
        (None, raw.clone())
    };
    let body = metadata
        .as_ref()
        .map(|doc| doc.body.clone())
        .unwrap_or(body);
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let relative = path.strip_prefix(root).unwrap_or(path);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name == "index.md" {
        if relative == Path::new("index.md") {
            if let Some(doc) = metadata.as_ref() {
                if let Some(ver) = doc.get("okf_version") {
                    if !matches!(ver, FieldValue::Text(text) if !text.trim().is_empty()) {
                        issues.push("root index okf_version must be a non-empty quoted string".into());
                    } else if let FieldValue::Text(text) = ver {
                        if !SUPPORTED.contains(&text.as_str()) {
                            warnings.push(format!(
                                "unrecognised okf_version {}; consuming best-effort",
                                python_repr_str(text)
                            ));
                        }
                    }
                }
                for key in ["title", "description", "license"] {
                    if let Some(value) = doc.get(key) {
                        if !absent(Some(value)) && !matches!(value, FieldValue::Text(_)) {
                            issues.push(format!("root index {key} must be a string"));
                        }
                    }
                }
            } else {
                warnings.push("root index.md has no okf_version frontmatter".into());
            }
            if !has_md_link(&body) {
                issues.push("root index must contain progressive-disclosure links".into());
            }
        } else if metadata.is_some() {
            issues.push("non-root index must not contain frontmatter".into());
        }
    } else {
        if metadata.is_some() {
            issues.push("log must not contain frontmatter".into());
        }
        let mut dates = Vec::new();
        for heading in log_headings(&body) {
            let trimmed = heading.trim();
            if !valid_date_text(trimmed) {
                issues.push(format!("invalid log date heading {}", python_repr_str(&heading)));
            } else {
                dates.push(trimmed.to_string());
            }
        }
        let mut sorted = dates.clone();
        sorted.sort();
        sorted.reverse();
        if dates != sorted {
            issues.push("log date headings must be newest first".into());
        }
    }
    Ok((issues, warnings))
}

fn concept_diagnostics(doc: &Document) -> (Vec<String>, Vec<String>) {
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    if !nonempty_text(doc.get("type")) {
        issues.push("missing non-empty type".into());
    }
    if let Some(generated) = doc.get("generated") {
        if !absent(Some(generated)) {
            match generated {
                FieldValue::Map(_) => {
                    if !valid_actor(map_get(generated, "by")) {
                        issues.push("generated.by is not a valid actor".into());
                    }
                    if map_has(generated, "at")
                        && !absent(map_get(generated, "at"))
                        && !valid_timestamp(map_get(generated, "at"))
                    {
                        issues.push("generated.at is not a valid RFC 3339 timestamp or date".into());
                    }
                }
                _ => issues.push("generated must be a mapping".into()),
            }
        }
    }
    if let Some(verified) = doc.get("verified") {
        if !absent(Some(verified)) {
            for (index, event) in as_list(verified).iter().enumerate() {
                let FieldValue::Map(_) = event else {
                    warnings.push(format!("verified[{index}] is not a mapping and was ignored"));
                    continue;
                };
                let by_val = map_get(event, "by");
                let at_val = map_get(event, "at");
                if absent(by_val) || absent(at_val) {
                    warnings.push(format!(
                        "verified[{index}] missing required by/at and was ignored"
                    ));
                    continue;
                }
                if !valid_actor(by_val) {
                    issues.push(format!("verified[{index}].by is not a valid actor"));
                }
                if !valid_timestamp(at_val) {
                    issues.push(format!(
                        "verified[{index}].at is not a valid RFC 3339 timestamp or date"
                    ));
                }
            }
        }
    }
    if let Some(sources) = doc.get("sources") {
        if !absent(Some(sources)) {
            for (index, source) in as_list(sources).iter().enumerate() {
                let FieldValue::Map(_) = source else {
                    warnings.push(format!("sources[{index}] is not a mapping and was ignored"));
                    continue;
                };
                if !nonempty_text(map_get(source, "resource")) {
                    warnings.push(format!(
                        "sources[{index}] missing required resource and was ignored"
                    ));
                    continue;
                }
                if map_has(source, "author")
                    && !absent(map_get(source, "author"))
                    && !valid_actor(map_get(source, "author"))
                {
                    warnings.push(format!(
                        "sources[{index}].author is not a recognised actor format"
                    ));
                }
                if map_has(source, "usage_count") && !absent(map_get(source, "usage_count")) {
                    let bad = match map_get(source, "usage_count") {
                        Some(FieldValue::Int(n)) if *n >= 0 => false,
                        _ => true,
                    };
                    if bad {
                        issues.push(format!("sources[{index}].usage_count must be non-negative"));
                    }
                }
                if map_has(source, "last_modified")
                    && !absent(map_get(source, "last_modified"))
                    && !valid_timestamp(map_get(source, "last_modified"))
                {
                    issues.push(format!(
                        "sources[{index}].last_modified must be a valid RFC 3339 timestamp or date"
                    ));
                }
                let entry_uw = map_get(source, "usage_window");
                if !absent(entry_uw) && !valid_window(entry_uw) {
                    issues.push(format!(
                        "sources[{index}].usage_window must contain valid from and to timestamps"
                    ));
                }
            }
        }
    }
    let usage_window = doc.get("usage_window");
    if !absent(usage_window) && !valid_window(usage_window) {
        issues.push("usage_window must contain valid from and to timestamps".into());
    }
    if let Some(status) = doc.get("status") {
        if !absent(Some(status)) {
            match status {
                FieldValue::Text(text) if matches!(text.as_str(), "draft" | "stable" | "deprecated") => {}
                FieldValue::Text(text) => warnings.push(format!(
                    "unknown status value {}; excluded from current knowledge",
                    python_repr_str(text)
                )),
                _ => warnings.push("status is not a string; excluded from current knowledge".into()),
            }
        }
    }
    if let Some(superseded) = doc.get("superseded_by") {
        if !absent(Some(superseded)) {
            if !nonempty_text(Some(superseded)) {
                warnings.push("superseded_by should be a non-empty path string".into());
            } else if !matches!(doc.get("status"), Some(FieldValue::Text(text)) if text == "deprecated")
            {
                warnings.push("superseded_by only has meaning with status: deprecated".into());
            }
        }
    }
    if doc.get("stale_after").is_some() && !absent(doc.get("stale_after")) && !valid_timestamp(doc.get("stale_after"))
    {
        warnings.push("stale_after is malformed and will not be treated as fresh".into());
    }
    for field in [
        "brain_observed_at",
        "brain_first_seen_at",
        "brain_valid_from",
        "brain_valid_to",
        "brain_last_verified_at",
    ] {
        if doc.get(field).is_some() && !absent(doc.get(field)) && !valid_datetime(doc.get(field)) {
            issues.push(format!("{field} must be an ISO 8601 datetime with timezone"));
        }
    }
    if !absent(doc.get("brain_valid_from")) && !absent(doc.get("brain_valid_to")) {
        if let (Some(start), Some(end)) = (
            parse_timestamp(doc.get("brain_valid_from")),
            parse_timestamp(doc.get("brain_valid_to")),
        ) {
            if start >= end {
                issues.push("brain_valid_from must be earlier than brain_valid_to".into());
            }
        }
    }
    if doc.get("brain_version_of").is_some() && !nonempty_text(doc.get("brain_version_of")) {
        issues.push("brain_version_of must be a non-empty reference".into());
    }
    check_refs(doc.get("brain_derived_from"), "brain_derived_from must contain non-empty references", &mut issues);
    if let Some(state_key) = doc.get("brain_state_key") {
        if !nonempty_text(Some(state_key)) {
            issues.push("brain_state_key must be a non-empty string".into());
        }
    }
    check_refs(doc.get("brain_depends_on"), "brain_depends_on must contain non-empty references", &mut issues);
    for field in ["brain_supersedes", "brain_conflicts", "brain_supports"] {
        if doc.get(field).is_some() {
            let values = ref_values(doc.get(field));
            if values.is_empty() || values.iter().any(|item| !nonempty_text(Some(item))) {
                issues.push(format!("{field} must contain non-empty references"));
            }
        }
    }
    if let Some(paths) = doc.get("brain_paths") {
        let values = ref_values(Some(paths));
        let bad = values.is_empty()
            || values.iter().any(|item| {
                let Some(FieldValue::Text(text)) = Some(item) else {
                    return true;
                };
                let trimmed = text.trim();
                trimmed.is_empty()
                    || trimmed.starts_with('/')
                    || Path::new(trimmed).components().any(|part| part.as_os_str() == "..")
            });
        if bad {
            issues.push("brain_paths must contain non-empty relative path globs".into());
        }
    }
    if let Some(anchors) = doc.get("brain_code_anchors") {
        let values = ref_values(Some(anchors));
        let bad = values.is_empty()
            || values.iter().any(|item| {
                let FieldValue::Text(text) = item else {
                    return true;
                };
                let trimmed = text.trim();
                !code_anchor(trimmed)
                    || trimmed.starts_with('/')
                    || trimmed
                        .rsplit_once('@')
                        .map(|(path, _)| path)
                        .unwrap_or(trimmed)
                        .split('/')
                        .any(|part| part == "..")
            });
        if bad {
            issues.push("brain_code_anchors must contain relative path@commit anchors".into());
        }
    }
    if let Some(bindings) = doc.get("brain_required_bindings") {
        if !nonempty_text(Some(bindings)) {
            issues.push("brain_required_bindings must be a non-empty string".into());
        }
    }
    if let Some(commitment) = doc.get("brain_commitment_action") {
        let ok = matches!(
            commitment,
            FieldValue::Text(text)
                if matches!(
                    text.as_str(),
                    "persist" | "use-now" | "reverify" | "ask" | "quarantine" | "undetermined"
                )
        );
        if !ok {
            issues.push("brain_commitment_action is not recognised".into());
        }
    }
    if doc.get("brain_reverify_after").is_some() && !valid_datetime(doc.get("brain_reverify_after")) {
        issues.push("brain_reverify_after must be an ISO 8601 datetime with timezone".into());
    }
    if let Some(origin) = doc.get("brain_authority_origin") {
        let ok = matches!(
            origin,
            FieldValue::Text(text)
                if matches!(
                    text.as_str(),
                    "human-directive"
                        | "repository"
                        | "runtime-proof"
                        | "approved-canonical"
                        | "source"
                        | "provider"
                        | "external-observation"
                        | "unknown"
                )
        );
        if !ok {
            issues.push("brain_authority_origin is not a recognised authority origin".into());
        }
    }
    if matches!(doc.get("type"), Some(FieldValue::Text(text)) if text == "Attested Computation") {
        if !nonempty_text(doc.get("runtime")) {
            issues.push("Attested Computation requires a non-empty runtime".into());
        }
        if let Some(parameters) = doc.get("parameters") {
            if !absent(Some(parameters)) {
                for (index, parameter) in as_list(parameters).iter().enumerate() {
                    let FieldValue::Map(_) = parameter else {
                        warnings.push(format!("parameters[{index}] is not a mapping and was ignored"));
                        continue;
                    };
                    if !nonempty_text(map_get(parameter, "name")) {
                        warnings.push(format!(
                            "parameters[{index}] missing required name and was ignored"
                        ));
                        continue;
                    }
                    if !nonempty_text(map_get(parameter, "type")) {
                        warnings.push(format!(
                            "parameters[{index}] missing required type and was ignored"
                        ));
                        continue;
                    }
                    if map_has(parameter, "required")
                        && !matches!(map_get(parameter, "required"), Some(FieldValue::Bool(_)))
                    {
                        warnings.push(format!("parameters[{index}].required should be boolean"));
                    }
                }
            }
        }
        for family in ["executor", "attester"] {
            if let Some(value) = doc.get(family) {
                if !absent(Some(value))
                    && (!matches!(value, FieldValue::Map(_)) || !nonempty_text(map_get(value, "resource")))
                {
                    issues.push(format!("{family} must contain a non-empty resource"));
                }
            }
        }
        let computation = doc.get("computation");
        if !absent(computation) && !nonempty_text(computation) {
            issues.push("computation must be a non-empty path".into());
        }
        if absent(computation) && !has_computation_heading(&doc.body) {
            issues.push("Attested Computation needs computation or a # Computation section".into());
        }
    }
    (issues, warnings)
}

fn check_refs(value: Option<&FieldValue>, message: &str, issues: &mut Vec<String>) {
    let Some(value) = value else {
        return;
    };
    let values = ref_values(Some(value));
    if values.is_empty() || values.iter().any(|item| !nonempty_text(Some(item))) {
        issues.push(message.into());
    }
}

fn ref_values(value: Option<&FieldValue>) -> Vec<&FieldValue> {
    match value {
        Some(FieldValue::List(items)) => items.iter().collect(),
        Some(other) => vec![other],
        None => Vec::new(),
    }
}

fn count_bare_paths(doc: &Document, path: &Path, root: &Path) -> u64 {
    let mut changed = 0u64;
    for field in ["resource", "computation", "superseded_by"] {
        if rewrites(doc.get(field), path, root) {
            changed += 1;
        }
    }
    for family in ["executor", "attester"] {
        if let Some(FieldValue::Map(_)) = doc.get(family) {
            if rewrites(map_get(doc.get(family).unwrap(), "resource"), path, root) {
                changed += 1;
            }
        }
    }
    match doc.get("sources") {
        Some(FieldValue::List(items)) => {
            for entry in items {
                if matches!(entry, FieldValue::Map(_)) && rewrites(map_get(entry, "resource"), path, root) {
                    changed += 1;
                }
            }
        }
        Some(FieldValue::Map(_)) => {
            if rewrites(map_get(doc.get("sources").unwrap(), "resource"), path, root) {
                changed += 1;
            }
        }
        _ => {}
    }
    changed
}

fn rewrites(value: Option<&FieldValue>, path: &Path, root: &Path) -> bool {
    let Some(FieldValue::Text(raw_value)) = value else {
        return false;
    };
    let raw = raw_value.trim();
    if raw.is_empty() || raw.starts_with('/') || uri_scheme(raw) {
        return false;
    }
    if raw.starts_with("./") || raw.starts_with("../") {
        return false;
    }
    let parent = path.parent().unwrap_or(path);
    if real_eq(parent, root) {
        return false;
    }
    matches!(resolve_okf_path(raw, path, root, Some("0.2")), ("v02-fallback", Some(_)))
}

fn resolve_okf_path(value: &str, containing: &Path, root: &Path, version: Option<&str>) -> (&'static str, Option<PathBuf>) {
    if value.trim().is_empty() {
        return ("invalid", None);
    }
    let raw = value.trim();
    if uri_scheme(raw) {
        return ("url", None);
    }
    let target = raw.split('#').next().unwrap_or("");
    if target.is_empty() {
        if !inside_bundle(containing, root) {
            return ("external", None);
        }
        return ("bundle", Some(containing.to_path_buf()));
    }
    let decoded = unquote(target);
    if decoded.contains('\0') {
        return ("invalid", None);
    }
    let root_abs = absolutize(root);
    let file_abs = absolutize(containing);
    if decoded.starts_with('/') {
        let cand = normalize(&root_abs.join(decoded.trim_start_matches('/')));
        if !inside_bundle(&cand, &root_abs) {
            return ("external", None);
        }
        return ("bundle", Some(cand));
    }
    let cand = normalize(&file_abs.parent().unwrap_or(&file_abs).join(&decoded));
    if !inside_bundle(&cand, &root_abs) {
        return ("external", None);
    }
    if cand.exists() {
        return ("bundle", Some(cand));
    }
    if allow_v02(version.unwrap_or("")) || version.is_none() {
        let fallback = normalize(&root_abs.join(&decoded));
        if inside_bundle(&fallback, &root_abs) && fallback.exists() {
            return ("v02-fallback", Some(fallback));
        }
    }
    ("bundle", Some(cand))
}

fn bundle_okf_version(root: &Path) -> Option<String> {
    let index = root.join("index.md");
    if !index.is_file() {
        return None;
    }
    let raw = read_text(&index).ok()?;
    if !raw.starts_with("---") {
        return None;
    }
    let doc = frontmatter::parse_text(&raw, raw.as_bytes().to_vec()).ok()?;
    match doc.get("okf_version") {
        Some(FieldValue::Text(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Some(FieldValue::Int(n)) => Some(n.to_string()),
        Some(FieldValue::Real(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        _ => None,
    }
}

fn allow_v02(version: &str) -> bool {
    if version.is_empty() {
        return true;
    }
    let mut parts = version.split('.');
    let major = parts.next().and_then(|p| p.parse::<i64>().ok());
    let minor = parts.next().and_then(|p| p.parse::<i64>().ok()).unwrap_or(0);
    match major {
        Some(major) => (major, minor) <= (0, 2),
        None => false,
    }
}

fn walk_md(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_dir(root, &mut out);
    out.sort_by(|a, b| path_parts_cmp(a, b, root));
    out
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            if path.extension().and_then(|e| e.to_str()) == Some("md") && path.is_file() {
                out.push(path);
            }
            continue;
        }
        if meta.is_dir() {
            walk_dir(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(path);
        }
    }
}

fn path_parts_cmp(a: &Path, b: &Path, root: &Path) -> Ordering {
    let ap: Vec<_> = a.strip_prefix(root).unwrap_or(a).components().collect();
    let bp: Vec<_> = b.strip_prefix(root).unwrap_or(b).components().collect();
    ap.cmp(&bp)
}

fn is_dot_path(path: &Path, root: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return true;
    };
    rel.components().any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
}

fn inside_bundle(candidate: &Path, root: &Path) -> bool {
    let Ok(root_real) = fs::canonicalize(root) else {
        return false;
    };
    let cand_real = fs::canonicalize(candidate).unwrap_or_else(|_| absolutize(candidate));
    cand_real == root_real || cand_real.starts_with(&root_real)
}

fn read_text(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|err| err.to_string())?;
    String::from_utf8(raw).map_err(|_| "not valid UTF-8".into())
}

fn frontmatter_match(text: &str) -> bool {
    let bytes = text.as_bytes();
    if !bytes.starts_with(b"---") {
        return false;
    }
    let mut i = 3;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\r' {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'\n' {
        return false;
    }
    let rest = &text[i + 1..];
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        let fence = trimmed.trim_end_matches([' ', '\t']);
        if fence == "---" && line.ends_with('\n') {
            return true;
        }
    }
    false
}

fn absent(value: Option<&FieldValue>) -> bool {
    match value {
        None | Some(FieldValue::Null) => true,
        Some(FieldValue::Text(text)) if text.is_empty() => true,
        Some(FieldValue::List(items)) if items.is_empty() => true,
        _ => false,
    }
}

fn nonempty_text(value: Option<&FieldValue>) -> bool {
    matches!(value, Some(FieldValue::Text(text)) if !text.trim().is_empty())
}

fn as_list(value: &FieldValue) -> Vec<&FieldValue> {
    match value {
        FieldValue::List(items) => items.iter().collect(),
        other => vec![other],
    }
}

fn map_get<'a>(value: &'a FieldValue, key: &str) -> Option<&'a FieldValue> {
    match value {
        FieldValue::Map(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, item)| item),
        _ => None,
    }
}

fn map_has(value: &FieldValue, key: &str) -> bool {
    matches!(value, FieldValue::Map(fields) if fields.iter().any(|(name, _)| name == key))
}

fn owner_only(value: Option<&FieldValue>) -> bool {
    share_text(value).eq_ignore_ascii_case("true")
}

fn share_text(value: Option<&FieldValue>) -> String {
    let text = match value {
        None | Some(FieldValue::Null) => String::new(),
        Some(FieldValue::Bool(true)) => "True".into(),
        Some(FieldValue::Bool(false)) => "False".into(),
        Some(FieldValue::Int(n)) => n.to_string(),
        Some(FieldValue::Real(text)) | Some(FieldValue::Text(text)) => text.clone(),
        Some(other) => format!("{other:?}"),
    };
    text.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}

fn valid_actor(value: Option<&FieldValue>) -> bool {
    let Some(FieldValue::Text(text)) = value else {
        return false;
    };
    actor_ok(text)
}

fn actor_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if let Some(colon) = text.find(':') {
        let scheme = &text[..colon];
        let rest = &text[colon + 1..];
        let mut chars = scheme.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if first.is_ascii_alphabetic()
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            && !rest.is_empty()
            && !rest.chars().any(|c| c.is_whitespace())
        {
            return true;
        }
    }
    if let Some(slash) = text.find('/') {
        let left = &text[..slash];
        let right = &text[slash + 1..];
        return !left.is_empty()
            && !right.is_empty()
            && left.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            && right
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '+' | '-'));
    }
    false
}

fn valid_window(value: Option<&FieldValue>) -> bool {
    let Some(FieldValue::Map(_)) = value else {
        return false;
    };
    let value = value.unwrap();
    valid_timestamp(map_get(value, "from")) && valid_timestamp(map_get(value, "to"))
}

fn valid_timestamp(value: Option<&FieldValue>) -> bool {
    parse_timestamp(value).is_some()
}

fn valid_datetime(value: Option<&FieldValue>) -> bool {
    let Some(FieldValue::Text(text)) = value else {
        return false;
    };
    let text = text.trim();
    if text.is_empty() || valid_date_text(text) {
        return false;
    }
    parse_datetime(text).is_some()
}

fn valid_date_text(text: &str) -> bool {
    if text.len() != 10 || text.as_bytes()[4] != b'-' || text.as_bytes()[7] != b'-' {
        return false;
    }
    let year: i32 = text[0..4].parse().unwrap_or(0);
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    valid_ymd(year, month, day)
}

fn parse_timestamp(value: Option<&FieldValue>) -> Option<i64> {
    let value = value?;
    if absent(Some(value)) {
        return None;
    }
    let FieldValue::Text(text) = value else {
        return None;
    };
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if valid_date_text(text) {
        let year: i32 = text[0..4].parse().ok()?;
        let month: u32 = text[5..7].parse().ok()?;
        let day: u32 = text[8..10].parse().ok()?;
        return Some(days_from_civil(year, month, day) * 86400);
    }
    parse_datetime(text)
}

fn parse_datetime(text: &str) -> Option<i64> {
    let text = text.replace('Z', "+00:00").replace('z', "+00:00");
    let (date, rest) = text.split_once(['T', ' '])?;
    if !valid_date_text(date) {
        return None;
    }
    let (time, offset) = split_offset(rest)?;
    let mut parts = time.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second_text = parts.next().unwrap_or("0");
    if parts.next().is_some() {
        return None;
    }
    let second: i64 = second_text.split('.').next()?.parse().ok()?;
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..60).contains(&second) {
        return None;
    }
    let year: i32 = date[0..4].parse().ok()?;
    let month: u32 = date[5..7].parse().ok()?;
    let day: u32 = date[8..10].parse().ok()?;
    let local = days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second;
    Some(local - offset)
}

fn split_offset(rest: &str) -> Option<(&str, i64)> {
    let bytes = rest.as_bytes();
    let mut idx = None;
    for (i, b) in bytes.iter().enumerate().skip(1) {
        if *b == b'+' || *b == b'-' {
            idx = Some(i);
        }
    }
    let idx = idx?;
    let time = &rest[..idx];
    let off = &rest[idx..];
    let sign = if off.starts_with('-') { -1 } else { 1 };
    let body = &off[1..];
    let (hh, mm) = if let Some((h, m)) = body.split_once(':') {
        (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
    } else if body.len() == 4 {
        let hours = body.get(..2)?;
        let minutes = body.get(2..)?;
        (hours.parse().ok()?, minutes.parse().ok()?)
    } else if body.len() == 2 {
        (body.parse().ok()?, 0)
    } else {
        return None;
    };
    Some((time, sign * (hh * 3600 + mm * 60)))
}

fn valid_ymd(year: i32, month: u32, day: u32) -> bool {
    if year < 1 || !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let dim = [0, 31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    day <= dim[month as usize]
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn has_citations(body: &str) -> bool {
    body.lines().any(|line| {
        let line = line.trim_end_matches('\r');
        line == "# Citations" || line.starts_with("# Citations") && line["# Citations".len()..].chars().all(|c| c == ' ' || c == '\t')
    })
}

fn has_computation_heading(body: &str) -> bool {
    body.lines().any(|line| {
        let line = line.trim_end_matches('\r');
        line == "# Computation"
            || line.starts_with("# Computation") && line["# Computation".len()..].chars().all(|c| c == ' ' || c == '\t')
    })
}

fn has_md_link(body: &str) -> bool {
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(close) = body[i + 1..].find(']') {
                let after = i + 1 + close + 1;
                if body[after..].starts_with('(') {
                    if let Some(end) = body[after + 1..].find(')') {
                        if end > 0 && close > 0 {
                            return true;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    false
}

fn log_headings(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("##") {
            if rest.starts_with(' ') || rest.starts_with('\t') {
                out.push(rest.trim_start_matches([' ', '\t']).to_string());
            }
        }
    }
    out
}

fn code_anchor(text: &str) -> bool {
    let Some((path, commit)) = text.rsplit_once('@') else {
        return false;
    };
    if path.is_empty() || path.chars().any(|c| c.is_whitespace()) || text.starts_with('@') {
        return false;
    }
    let n = commit.len();
    (7..=40).contains(&n) && commit.chars().all(|c| c.is_ascii_hexdigit())
}

fn uri_scheme(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    let mut saw_colon = false;
    for c in chars {
        if c == ':' {
            saw_colon = true;
            break;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
            return false;
        }
    }
    saw_colon
}

fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn python_repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize(path)
    } else {
        normalize(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path))
    }
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn real_eq(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => absolutize(a) == absolutize(b),
    }
}
