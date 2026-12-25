//! Source-aware retraction helpers ported from lib/memory_lineage.py.

use crate::frontmatter::{self, FieldValue};
use crate::lineage::{self, BaseArgs};
use crate::lineage_more::{human_review_state, record_embedded_sources};
use crate::lineage_rest::{as_list, clean_field, field, principal_visible_file, require_project, split_frontmatter, supporting_visible, vault_of};
use crate::okfwrite;
use crate::signals::{self, Vault};
use crate::visibility;
use crate::visread;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn source_key(fields: &[(String, FieldValue)], fallback: &str) -> String {
    for name in ["brain_source_ref", "brain_provenance"] {
        let value = clean_field(fields, name);
        if !value.is_empty() {
            return value;
        }
    }
    fallback.to_string()
}

fn source_carriers(vault: &mut Vault, target: &Path) -> HashMap<String, Vec<String>> {
    let target = PathBuf::from(crate::vault::vault_real_python(target));
    let trel = vault.rel(&target);
    let tmeta = vault.meta(&target).to_vec();
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    out.entry(source_key(&tmeta, &trel)).or_default().push(trel.clone());
    for emb in record_embedded_sources(&tmeta) {
        out.entry(emb).or_default().push(trel.clone());
    }
    if human_review_state(&tmeta) == "current" {
        out.entry("human-verification".into()).or_default().push(trel.clone());
    }
    let superseded = vault.superseded();
    for path in vault.semantic_files() {
        if crate::vault::vault_same(&path, &target) || superseded.iter().any(|item| item == &path) || !vault.resolver.effective(&path) {
            continue;
        }
        if !supporting_visible(vault, &path) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        if signals::ref_list(field(&fields, "brain_supports")).iter().any(|item| vault.resolver.canonical_ref(item).map(|resolved| crate::vault::vault_same(&resolved, &target)).unwrap_or(false)) {
            let rel = vault.rel(&path);
            out.entry(source_key(&fields, &rel)).or_default().push(rel);
        }
    }
    out
}

pub(crate) fn retract_source_plan_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut reference = None;
    let mut source = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--ref" => { reference = args.get(index + 1).cloned(); index += 2; }
            "--source" => { source = args.get(index + 1).cloned(); index += 2; }
            _ => return 2,
        }
    }
    let (Some(reference), Some(source)) = (reference, source) else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let target = vault.resolver.root.join(&reference);
    if !target.is_file() {
        eprintln!("memthena: canonical item missing: {reference}");
        return 66;
    }
    if !supporting_visible(&vault, &target) {
        eprintln!("memthena: canonical item missing in this scope: {reference}");
        return 66;
    }
    let carriers = source_carriers(&mut vault, &target);
    let done = lineage::retracted_sources(&vault.resolver.root, &reference);
    let live: HashMap<String, Vec<String>> = carriers.into_iter().filter(|(key, _)| !done.contains(key)).collect();
    let wanted = signals::clean(Some(&FieldValue::Text(source.clone())));
    let mut key = String::new();
    if live.contains_key(&wanted) {
        key = wanted.clone();
    } else {
        for (candidate, refs) in &live {
            if refs.iter().any(|item| item == &wanted) && wanted != reference {
                key = candidate.clone();
                break;
            }
        }
    }
    if key.is_empty() {
        let mut sources: Vec<String> = live.keys().cloned().collect();
        sources.sort();
        println!("backing=0 key= remaining={} sources={}", live.len(), if sources.is_empty() { "none".into() } else { sources.join(",") });
        return 0;
    }
    let mut remaining: Vec<String> = live.keys().filter(|item| *item != &key).cloned().collect();
    remaining.sort();
    let carriers_line = live.get(&key).cloned().unwrap_or_default().join(",");
    println!("backing=1 key={key} remaining={} sources={} carriers={carriers_line}", remaining.len(), if remaining.is_empty() { "none".into() } else { remaining.join(",") });
    0
}

fn strip_ref_error(root: &Path, reference: &str) -> String {
    let raw = reference;
    if raw.trim().is_empty() {
        return "empty ref".into();
    }
    if raw.starts_with('/') || raw.starts_with('\\') || Path::new(raw).is_absolute() {
        return "absolute ref".into();
    }
    if raw.replace('\\', "/").split('/').any(|part| part == "..") {
        return "ref contains a .. path component".into();
    }
    let root_res = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let target = root.join(raw);
    if target.is_symlink() {
        return "ref is a symlink".into();
    }
    let resolved = PathBuf::from(crate::vault::vault_real(&target));
    if !resolved.starts_with(&root_res) || resolved == root_res {
        if resolved != target && !resolved.starts_with(&root_res) {
            return "ref resolves outside the project".into();
        }
        if !resolved.starts_with(&root_res) {
            return "ref resolves outside the project".into();
        }
    }
    let mut current = root.to_path_buf();
    for part in Path::new(raw) {
        current = current.join(part);
        if current.is_symlink() {
            return "ref passes through a symlink".into();
        }
    }
    String::new()
}

fn ref_token_present(text: &str, reference: &str) -> bool {
    if reference.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = text[start..].find(reference) {
        let at = start + pos;
        let end = at + reference.len();
        let before_ok = if at == 0 {
            true
        } else {
            let ch = text[..at].chars().last().unwrap();
            !ch.is_ascii_alphanumeric() && ch != '_' && ch != '.' && ch != '/' && ch != '~' && ch != '%' && ch != '-'
        };
        let after = &text[end..];
        let after_ok = if after.is_empty() {
            true
        } else if after.starts_with('.') {
            let rest = after.chars().nth(1);
            !matches!(rest, Some(ch) if ch.is_ascii_alphanumeric() || ch == '_')
                && !after.chars().next().map(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '/' || ch == '~' || ch == '%' || ch == '-').unwrap_or(false)
        } else {
            let ch = after.chars().next().unwrap();
            !ch.is_ascii_alphanumeric() && ch != '_' && ch != '/' && ch != '~' && ch != '%' && ch != '-'
        };
        if before_ok && after_ok {
            return true;
        }
        start = at + 1;
        if start >= text.len() {
            break;
        }
    }
    false
}

fn derived_markdown_files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if folder.is_symlink() || !folder.is_dir() {
        return out;
    }
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return; };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                dirs.push(path);
            } else if meta.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                files.push(path);
            }
        }
        dirs.sort();
        files.sort();
        for path in files {
            out.push(path);
        }
        for dir in dirs {
            walk(&dir, out);
        }
    }
    walk(folder, &mut out);
    out
}

fn strip_extra_secret() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i:(?:api[_-]?key|secret|password|token)[ \t]*[:=][ \t]*'[A-Za-z0-9_./+=-]{8,}')|(?i:[a-z][a-z0-9+.-]*://[^/\s:@]+:[^/\s:@]+@)").unwrap())
}

fn rewrite_protected(raw: &[u8], fields: &[(String, FieldValue)]) -> bool {
    if visibility::secret_bearing(raw) || strip_extra_secret().is_match(&String::from_utf8_lossy(raw)) {
        return true;
    }
    let owner = clean_field(fields, "brain_owner_only");
    if owner.trim().trim_matches(|ch| ch == '"' || ch == '\'').trim().eq_ignore_ascii_case("true") {
        return true;
    }
    let mut sensitivity = clean_field(fields, "brain_sensitivity");
    if sensitivity.is_empty() {
        sensitivity = clean_field(fields, "sensitivity");
    }
    if matches!(sensitivity.trim_matches(|ch| ch == '"' || ch == '\'').to_lowercase().as_str(), "restricted" | "private") {
        return true;
    }
    matches!(clean_field(fields, "brain_share_scope").trim_matches(|ch| ch == '"' || ch == '\'').to_lowercase().as_str(), "this-owner" | "this-agent")
}

fn source_footnote_ids(fields: &[(String, FieldValue)]) -> HashMap<String, HashSet<String>> {
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    for entry in as_list(field(fields, "sources")) {
        if let FieldValue::Map(map) = entry {
            let res = signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value));
            let eid = signals::clean(map.iter().find(|(key, _)| key == "id").map(|(_, value)| value));
            if !res.is_empty() && !eid.is_empty() {
                out.entry(res).or_default().insert(eid);
            }
        }
    }
    out
}

fn derived_fields(text: &str) -> Vec<(String, FieldValue)> {
    visread::derived_meta(text.as_bytes()).fields
}

fn structured_backing_refs(fields: &[(String, FieldValue)]) -> HashSet<String> {
    let mut refs = HashSet::new();
    for key in ["brain_evidence_refs", "brain_source_ref", "brain_corroborating_sources", "brain_association_a", "brain_association_b"] {
        for item in signals::ref_list(field(fields, key)) {
            let token = signals::clean(Some(&FieldValue::Text(item))).trim_matches(|ch| ch == '"' || ch == '\'' || ch == '`').to_string();
            if !token.is_empty() && token != "none" {
                refs.insert(token);
            }
        }
    }
    for entry in as_list(field(fields, "sources")) {
        match entry {
            FieldValue::Map(map) => {
                let token = signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value));
                if !token.is_empty() {
                    refs.insert(token);
                }
            }
            other => {
                let token = signals::clean(Some(&other));
                if !token.is_empty() {
                    refs.insert(token);
                }
            }
        }
    }
    refs
}

fn pack_sections(text: &str) -> Vec<(usize, usize, String)> {
    let expansion = Regex::new(r"^Expansion: <code>([^<]*)</code>\s*$").unwrap();
    let mut lines = Vec::new();
    let mut offsets = Vec::new();
    let mut pos = 0usize;
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(&text[start..=i]);
            offsets.push(pos);
            pos += i + 1 - start;
            start = i + 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
        offsets.push(pos);
    }
    let mut sections = Vec::new();
    let mut section_start: Option<usize> = None;
    let in_front = !lines.is_empty() && lines[0].trim() == "---";
    let mut front_done = !in_front;
    for (idx, line) in lines.iter().enumerate() {
        if !front_done {
            if idx > 0 && line.trim() == "---" {
                front_done = true;
            }
            continue;
        }
        if line.starts_with("### ") {
            if let Some(start) = section_start {
                sections.push((start, offsets[idx], String::new()));
            }
            section_start = Some(offsets[idx]);
            continue;
        }
        if let Some(caps) = expansion.captures(line.trim_end_matches(['\r', '\n'])) {
            if let Some(start) = section_start {
                sections.push((start, offsets[idx] + line.len(), caps.get(1).map(|item| item.as_str().trim().to_string()).unwrap_or_default()));
                section_start = None;
            }
        }
    }
    if let Some(start) = section_start {
        sections.push((start, text.len(), String::new()));
    }
    sections
}

fn strip_footnotes(text: &str, ids: &HashSet<String>) -> String {
    if ids.is_empty() {
        return text.to_string();
    }
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        if ids.iter().any(|rid| line.trim_start().starts_with(&format!("[^{rid}]:"))) {
            continue;
        }
        let mut current = line.to_string();
        for rid in ids {
            current = current.replace(&format!("[^{rid}]"), "");
        }
        out.push_str(&current);
    }
    out
}

fn receipt_record_hashes(root: &Path, rel: &str) -> HashSet<String> {
    let folder = root.join("okf").join("retractions").join("receipts");
    let mut out = HashSet::new();
    if !folder.is_dir() {
        return out;
    }
    let mut paths = Vec::new();
    if let Ok(entries) = fs::read_dir(&folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("md") && !path.is_symlink() {
                paths.push(path);
            }
        }
    }
    paths.sort();
    for path in paths {
        let Ok((fields, _)) = split_frontmatter(&path) else { continue; };
        if !crate::lineage::retracted_sources(root, rel).is_empty() || true {
            let left = clean_field(&fields, "brain_source_of");
            if left != rel && !crate::vault::vault_same(&root.join(&left), &root.join(rel)) {
                continue;
            }
        }
        let digest = clean_field(&fields, "brain_record_hash_before").to_lowercase();
        if digest.len() == 64 && digest.chars().all(|ch| ch.is_ascii_hexdigit()) {
            out.insert(digest);
        }
    }
    out
}

fn sha_bytes(raw: &[u8]) -> String {
    Sha256::digest(raw).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn writable(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.to_string_lossy().as_bytes()) else { return false; };
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

pub(crate) fn retract_source_strip_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut reference = None;
    let mut source = None;
    let mut remaining = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--ref" => { reference = args.get(index + 1).cloned(); index += 2; }
            "--source" => { source = args.get(index + 1).cloned(); index += 2; }
            "--remaining" => { remaining = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            _ => return 2,
        }
    }
    let (Some(reference), Some(source)) = (reference, source) else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let root = PathBuf::from(&base.project);
    let problem = strip_ref_error(&root, &reference);
    if !problem.is_empty() {
        eprintln!("memthena: retract-source-strip refused: {problem}: {reference}");
        return 65;
    }
    let target = root.join(&reference);
    let principal = signals::clean(Some(&FieldValue::Text(base.principal.clone())));
    let revoked = signals::clean(Some(&FieldValue::Text(source)));
    let mut stripped = 0usize;
    let mut derived_purged = 0usize;
    let mut derived_refreshed = 0usize;
    let remaining_list: Vec<String> = remaining.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty() && item != "none").collect();
    let mut record_meta = Vec::new();
    let mut record_hash = String::new();
    if target.is_file() {
        if let Ok(raw) = fs::read(&target) {
            record_hash = sha_bytes(&raw);
            if let Ok((fields, _)) = split_frontmatter(&target) {
                record_meta = fields;
            }
        }
    }
    let footnote_ids = source_footnote_ids(&record_meta);
    let revoked_ids = footnote_ids.get(&revoked).cloned().unwrap_or_default();
    let mut dead_sources = HashSet::new();
    if !revoked.is_empty() {
        dead_sources.insert(revoked.clone());
        dead_sources.extend(lineage::retracted_sources(&root, &reference));
    }
    let live_remaining: Vec<String> = remaining_list.iter().filter(|item| !dead_sources.contains(*item)).cloned().collect();
    let remaining_set: HashSet<String> = live_remaining.iter().cloned().collect();
    let real_remaining_set: HashSet<String> = remaining_set.iter().filter(|item| *item != "human-verification").cloned().collect();
    let record_rel = Path::new(&reference).to_string_lossy().replace('\\', "/");
    let mut record_refs = HashSet::from([record_rel.clone()]);
    if let Some(rest) = record_rel.strip_prefix("okf/") {
        record_refs.insert(rest.to_string());
    }
    let root_res = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let target_hidden = !principal.is_empty() && target.is_file() && !principal_visible_file(&target, &principal);
    if !revoked.is_empty() && !target_hidden {
        for sub in ["context-packs", "projections"] {
            let folder = root.join(sub);
            if folder.is_symlink() || !folder.is_dir() {
                continue;
            }
            if derived_markdown_files(&folder).is_empty() {
                continue;
            }
            if !writable(&folder) {
                eprintln!("memthena: retract-source-strip could not remove derived file: {sub} is not writable");
                return 74;
            }
            fn walk_writable(dir: &Path) -> Option<String> {
                let Ok(entries) = fs::read_dir(dir) else { return None; };
                let mut has_md = false;
                let mut dirs = Vec::new();
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    if meta.is_dir() {
                        dirs.push(path);
                    } else if meta.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                        has_md = true;
                    }
                }
                if has_md && !writable(dir) {
                    return Some(dir.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string());
                }
                for child in dirs {
                    if let Some(name) = walk_writable(&child) {
                        return Some(name);
                    }
                }
                None
            }
            if let Some(name) = walk_writable(&folder) {
                eprintln!("memthena: retract-source-strip could not remove derived file: {name} is not writable");
                return 74;
            }
        }
    }
    if !target_hidden {
        for sub in ["context-packs", "projections"] {
            for path in derived_markdown_files(&root.join(sub)) {
                let resolved = PathBuf::from(crate::vault::vault_real(&path));
                if !resolved.starts_with(&root_res) {
                    continue;
                }
                if revoked.is_empty() {
                    continue;
                }
                if !principal.is_empty() && !principal_visible_file(&path, &principal) {
                    continue;
                }
                let Ok(raw) = fs::read(&path) else { continue; };
                let text = String::from_utf8_lossy(&raw).into_owned();
                let cites_record = record_refs.iter().any(|item| ref_token_present(&text, item));
                let mut known_hashes = HashSet::new();
                if !record_hash.is_empty() {
                    known_hashes.insert(record_hash.clone());
                }
                known_hashes.extend(receipt_record_hashes(&root, &reference));
                if !cites_record && !known_hashes.iter().any(|hash| !hash.is_empty() && text.contains(hash)) {
                    continue;
                }
                let dmeta = derived_fields(&text);
                let backing: HashSet<String> = structured_backing_refs(&dmeta).difference(&record_refs).cloned().collect();
                let extends = |token: &str, keys: &HashSet<String>| -> bool {
                    for key in keys {
                        if key.is_empty() || token == key || !token.starts_with(&format!("{key}.")) {
                            continue;
                        }
                        let suffix = &token[key.len() + 1..];
                        if suffix.chars().all(|ch| ch.is_ascii_digit()) {
                            continue;
                        }
                        let last = key.rsplit('/').next().unwrap_or(key);
                        if !last.contains('.') && suffix.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                            continue;
                        }
                        return true;
                    }
                    false
                };
                let mut look_keys = real_remaining_set.clone();
                look_keys.extend(dead_sources.iter().cloned());
                let live_backing: HashSet<String> = backing.iter().filter(|item| {
                    !dead_sources.contains(*item) && *item != "human-verification" && !extends(item, &look_keys)
                }).cloned().collect();
                if !backing.is_empty() && backing.is_disjoint(&dead_sources) && backing.iter().all(|item| extends(item, &dead_sources)) {
                    continue;
                }
                let revoked_backing = !backing.is_disjoint(&dead_sources) || ref_token_present(&text, &revoked);
                let mut live_ids = HashSet::new();
                let mut dead_ids = HashSet::new();
                for (key, ids) in &footnote_ids {
                    if dead_sources.contains(key) {
                        dead_ids.extend(ids.iter().cloned());
                    } else {
                        live_ids.extend(ids.iter().cloned());
                    }
                }
                let quoted_live = live_ids.iter().any(|rid| text.contains(&format!("[^{rid}]")));
                if live_remaining.is_empty() {
                    if !live_backing.is_empty() {
                        continue;
                    }
                    if fs::remove_file(&path).is_err() {
                        eprintln!("memthena: retract-source-strip could not remove derived file: {}", path.file_name().and_then(|name| name.to_str()).unwrap_or(""));
                        return 74;
                    }
                    derived_purged += 1;
                    continue;
                }
                let keep = if !live_backing.is_empty() {
                    true
                } else if !backing.is_empty() && revoked_backing {
                    quoted_live
                } else if !backing.is_empty() {
                    continue;
                } else if revoked_backing && !quoted_live && !real_remaining_set.iter().any(|item| ref_token_present(&text, item)) {
                    false
                } else {
                    true
                };
                if !keep {
                    if fs::remove_file(&path).is_err() {
                        eprintln!("memthena: retract-source-strip could not remove derived file: {}", path.file_name().and_then(|name| name.to_str()).unwrap_or(""));
                        return 74;
                    }
                    derived_purged += 1;
                    continue;
                }
                if !revoked_backing && !revoked_ids.iter().any(|rid| text.contains(&format!("[^{rid}]"))) {
                    continue;
                }
                if revoked_ids.is_empty() {
                    continue;
                }
                let sections = pack_sections(&text);
                let new_text = if !sections.is_empty() && cites_record {
                    let mut pieces = String::new();
                    let mut cursor = 0usize;
                    for (start, end, expansion) in sections {
                        pieces.push_str(&text[cursor..start]);
                        let mut chunk = text[start..end].to_string();
                        if record_refs.contains(&expansion) || record_refs.iter().any(|item| ref_token_present(&chunk, item)) {
                            chunk = strip_footnotes(&chunk, &revoked_ids);
                        }
                        pieces.push_str(&chunk);
                        cursor = end;
                    }
                    pieces.push_str(&text[cursor..]);
                    pieces
                } else {
                    strip_footnotes(&text, &revoked_ids)
                };
                if new_text != text {
                    if okfwrite::atomic_write(&path, new_text.as_bytes()).is_err() {
                        eprintln!("memthena: retract-source-strip could not refresh derived file: {}", path.file_name().and_then(|name| name.to_str()).unwrap_or(""));
                        return 74;
                    }
                    derived_refreshed += 1;
                }
            }
        }
    }
    if target.is_file() && !revoked.is_empty() && remaining.trim() != "none" {
        let raw = fs::read(&target).unwrap_or_default();
        let mut fields = Vec::new();
        let mut body = String::new();
        let mut parsed = false;
        if !visibility::secret_bearing(&raw) {
            if let Ok((meta, text)) = split_frontmatter(&target) {
                fields = meta;
                body = text;
                parsed = true;
            }
        }
        let protected = if parsed { rewrite_protected(&raw, &fields) } else { true };
        let hidden = !principal.is_empty() && !principal_visible_file(&target, &principal);
        if parsed && !protected && !hidden {
            let mut changed = false;
            let corrob = signals::ref_list(field(&fields, "brain_corroborating_sources"));
            if !corrob.is_empty() {
                let kept: Vec<String> = corrob.iter().filter(|item| signals::clean(Some(&FieldValue::Text((*item).clone()))) != revoked).cloned().collect();
                if kept.len() != corrob.len() {
                    stripped += corrob.len() - kept.len();
                    changed = true;
                    if kept.is_empty() {
                        fields.retain(|(key, _)| key != "brain_corroborating_sources");
                    } else {
                        set_text(&mut fields, "brain_corroborating_sources", &kept.join(", "));
                    }
                }
            }
            if field(&fields, "sources").is_some() {
                let items = as_list(field(&fields, "sources"));
                let mut kept_sources = Vec::new();
                let mut removed_ids = HashSet::new();
                let mut src_changed = false;
                for entry in items {
                    let drop = match &entry {
                        FieldValue::Map(map) => signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value)) == revoked,
                        _ => false,
                    };
                    if drop {
                        stripped += 1;
                        src_changed = true;
                        changed = true;
                        if let FieldValue::Map(map) = &entry {
                            let eid = signals::clean(map.iter().find(|(key, _)| key == "id").map(|(_, value)| value));
                            if !eid.is_empty() {
                                removed_ids.insert(eid);
                            }
                        }
                    } else {
                        kept_sources.push(entry);
                    }
                }
                if src_changed {
                    if kept_sources.is_empty() {
                        fields.retain(|(key, _)| key != "sources");
                    } else {
                        set_value(&mut fields, "sources", FieldValue::List(kept_sources));
                    }
                    if !removed_ids.is_empty() {
                        body = strip_footnotes(&body, &removed_ids);
                    }
                }
            }
            if clean_field(&fields, "brain_source_ref") == revoked {
                let real_remaining: Vec<String> = live_remaining.iter().filter(|item| *item != "human-verification").cloned().collect();
                if !real_remaining.is_empty() {
                    set_text(&mut fields, "brain_source_ref", &real_remaining[0]);
                } else {
                    fields.retain(|(key, _)| key != "brain_source_ref");
                }
                stripped += 1;
                changed = true;
            }
            if changed {
                if okfwrite::dump_document(&target, &fields, &body).is_err() {
                    eprintln!("memthena: retract-source-strip could not rewrite record: {}", target.file_name().and_then(|name| name.to_str()).unwrap_or(""));
                    return 74;
                }
            }
        }
    }
    println!("retract_source_strip=ok stripped={stripped} derived_purged={derived_purged} derived_refreshed={derived_refreshed}");
    0
}

fn set_text(fields: &mut Vec<(String, FieldValue)>, key: &str, value: &str) {
    set_value(fields, key, FieldValue::Text(value.to_string()));
}

fn set_value(fields: &mut Vec<(String, FieldValue)>, key: &str, value: FieldValue) {
    if let Some(slot) = fields.iter_mut().find(|(name, _)| name == key) {
        slot.1 = value;
    } else {
        fields.push((key.to_string(), value));
    }
}

fn mentions(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| !needle.is_empty() && text.contains(needle))
}

fn purge_refs_json(value: &JsonLite, rel: &str, tomb: &str) -> JsonLite {
    match value {
        JsonLite::Array(items) => JsonLite::Array(items.iter().map(|item| {
            if item.as_str() == Some(rel) { JsonLite::String(tomb.to_string()) } else { purge_refs_json(item, rel, tomb) }
        }).collect()),
        JsonLite::String(text) => JsonLite::String(text.replace(rel, tomb)),
        other => other.clone(),
    }
}

#[derive(Clone)]
enum JsonLite {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonLite>),
    Object(Vec<(String, JsonLite)>),
}

impl JsonLite {
    fn as_str(&self) -> Option<&str> {
        match self { JsonLite::String(text) => Some(text), _ => None }
    }
}

fn parse_json_lite(text: &str) -> Option<JsonLite> {
    let mut chars = text.chars().peekable();
    parse_json_value(&mut chars)
}

fn skip_ws(chars: &mut std::iter::Peekable<std::str::Chars>) {
    while chars.peek().map(|ch| ch.is_whitespace()).unwrap_or(false) { chars.next(); }
}

fn parse_json_value(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<JsonLite> {
    skip_ws(chars);
    match chars.peek().copied()? {
        'n' => { for ch in ['n','u','l','l'] { if chars.next()? != ch { return None; } } Some(JsonLite::Null) }
        't' => { for ch in ['t','r','u','e'] { if chars.next()? != ch { return None; } } Some(JsonLite::Bool(true)) }
        'f' => { for ch in ['f','a','l','s','e'] { if chars.next()? != ch { return None; } } Some(JsonLite::Bool(false)) }
        '"' => Some(JsonLite::String(parse_json_string(chars)?)),
        '[' => {
            chars.next();
            let mut items = Vec::new();
            skip_ws(chars);
            if chars.peek() == Some(&']') { chars.next(); return Some(JsonLite::Array(items)); }
            loop {
                items.push(parse_json_value(chars)?);
                skip_ws(chars);
                match chars.next()? { ',' => continue, ']' => return Some(JsonLite::Array(items)), _ => return None }
            }
        }
        '{' => {
            chars.next();
            let mut items = Vec::new();
            skip_ws(chars);
            if chars.peek() == Some(&'}') { chars.next(); return Some(JsonLite::Object(items)); }
            loop {
                skip_ws(chars);
                if chars.next()? != '"' { return None; }
                let key = parse_json_string_body(chars)?;
                skip_ws(chars);
                if chars.next()? != ':' { return None; }
                items.push((key, parse_json_value(chars)?));
                skip_ws(chars);
                match chars.next()? { ',' => continue, '}' => return Some(JsonLite::Object(items)), _ => return None }
            }
        }
        ch if ch == '-' || ch.is_ascii_digit() => {
            let mut text = String::new();
            while chars.peek().map(|item| *item == '-' || *item == '+' || *item == '.' || *item == 'e' || *item == 'E' || item.is_ascii_digit()).unwrap_or(false) {
                text.push(chars.next()?);
            }
            Some(JsonLite::Number(text))
        }
        _ => None,
    }
}

fn parse_json_string(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
    if chars.next()? != '"' { return None; }
    parse_json_string_body(chars)
}

fn parse_json_string_body(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'), '\\' => out.push('\\'), '/' => out.push('/'),
                'b' => out.push('\u{0008}'), 'f' => out.push('\u{000c}'),
                'n' => out.push('\n'), 'r' => out.push('\r'), 't' => out.push('\t'),
                'u' => {
                    let mut hex = String::new();
                    for _ in 0..4 { hex.push(chars.next()?); }
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                _ => return None,
            },
            ch => out.push(ch),
        }
    }
}

fn json_dump_sorted(value: &JsonLite) -> String {
    match value {
        JsonLite::Null => "null".into(),
        JsonLite::Bool(true) => "true".into(),
        JsonLite::Bool(false) => "false".into(),
        JsonLite::Number(text) => text.clone(),
        JsonLite::String(text) => { let mut out = String::new(); lineage::json_string(text, &mut out); out }
        JsonLite::Array(items) => format!("[{}]", items.iter().map(json_dump_sorted).collect::<Vec<_>>().join(", ")),
        JsonLite::Object(items) => {
            let mut keys = items.clone();
            keys.sort_by(|left, right| left.0.cmp(&right.0));
            format!("{{{}}}", keys.iter().map(|(key, value)| {
                let mut name = String::new();
                lineage::json_string(key, &mut name);
                format!("{name}: {}", json_dump_sorted(value))
            }).collect::<Vec<_>>().join(", "))
        }
    }
}

fn purge_receipts(root: &Path, rel: &str, cid: &str, chash: &str) -> Result<usize, String> {
    let path = root.join("audit").join("retrieval-receipts.jsonl");
    if !path.is_file() {
        return Ok(0);
    }
    let tomb = format!("okf/retractions/{cid}.md");
    let mut file = OpenOptions::new().read(true).write(true).open(&path).map_err(|err| err.to_string())?;
    unsafe { libc::flock(std::os::unix::io::AsRawFd::as_raw_fd(&file), libc::LOCK_EX); }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|err| err.to_string())?;
    let mut out = Vec::new();
    let mut changed = 0usize;
    let keep = ["schema", "receipt_identity_version", "receipt_id", "recorded_at", "surface", "project_id",
        "selected", "rendered_selection", "evidence_refs", "retrieval_mode", "degraded", "intent",
        "principal", "context_truncated", "context_rendered_count", "evidence_opened", "evidence_incomplete"];
    for line in text.lines() {
        let Some(JsonLite::Object(items)) = parse_json_lite(line) else {
            out.push(line.to_string());
            continue;
        };
        if !mentions(line, &[rel, chash]) {
            out.push(line.to_string());
            continue;
        }
        let mut row = Vec::new();
        for (key, value) in items {
            if keep.iter().any(|item| *item == key) {
                row.push((key, purge_refs_json(&value, rel, &tomb)));
            }
        }
        row.push(("query_sha256".into(), JsonLite::String("purged".into())));
        row.push(("purged_for".into(), JsonLite::String(cid.to_string())));
        out.push(json_dump_sorted(&JsonLite::Object(row)));
        changed += 1;
    }
    if changed > 0 {
        let tmp = path.with_file_name(format!("{}.tmp.{}", path.file_name().and_then(|name| name.to_str()).unwrap_or("receipts"), std::process::id()));
        fs::write(&tmp, out.iter().map(|item| format!("{item}\n")).collect::<String>()).map_err(|err| err.to_string())?;
        fs::rename(&tmp, &path).map_err(|err| err.to_string())?;
    }
    Ok(changed)
}

fn purge_feedback(root: &Path, rel: &str, cid: &str, chash: &str, packs: &HashSet<String>) -> Result<usize, String> {
    let folder = root.join("feedback");
    if !folder.is_dir() {
        return Ok(0);
    }
    let marker = format!("purged: retracted {cid}");
    let mut changed = 0usize;
    let mut paths = Vec::new();
    if let Ok(entries) = fs::read_dir(&folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    for path in paths {
        let text = fs::read_to_string(&path).unwrap_or_default();
        let Ok((fields, _)) = split_frontmatter(&path) else { continue; };
        if clean_field(&fields, "brain_purged_for") == cid {
            continue;
        }
        if !packs.contains(&clean_field(&fields, "brain_pack_ref")) && !mentions(&text, &[rel, chash, &format!("{cid}.md")]) {
            continue;
        }
        let mut head = Vec::new();
        let mut body = Vec::new();
        let mut fences = 0;
        for line in text.split('\n') {
            if fences < 2 {
                if line == "---" {
                    fences += 1;
                    if fences == 2 {
                        head.push(format!("brain_purged_for: {cid}"));
                    }
                    head.push(line.to_string());
                    continue;
                }
                if line.starts_with("brain_notes:") {
                    head.push(format!("brain_notes: \"{marker}\""));
                } else {
                    head.push(line.to_string());
                }
            } else {
                body.push(line.to_string());
            }
        }
        let mut kept = Vec::new();
        for line in body {
            kept.push(line.clone());
            if line.starts_with("Principal:") {
                break;
            }
        }
        let mut new = head;
        new.extend(kept);
        new.push(String::new());
        new.push(marker.clone());
        new.push(String::new());
        let tmp = path.with_file_name(format!("{}.tmp.{}", path.file_name().and_then(|name| name.to_str()).unwrap_or("fb"), std::process::id()));
        fs::write(&tmp, new.join("\n")).map_err(|err| err.to_string())?;
        fs::rename(&tmp, &path).map_err(|err| err.to_string())?;
        changed += 1;
    }
    Ok(changed)
}

fn bf_is_ours(path: &Path) -> bool {
    let Ok(raw) = fs::read(path) else { return false; };
    let line = raw.split(|byte| *byte == b'\n').next().unwrap_or(&[]);
    let line = if line.last() == Some(&b'\r') { &line[..line.len() - 1] } else { line };
    line == b"<!-- memthena:okf-index v1 (generated; `llm-brain index build` refreshes it) -->"
}

fn rglob_files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return; };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    walk(folder, &mut out);
    out
}

pub(crate) fn retract_finish_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut reference = None;
    let mut cid = None;
    let mut chash = String::new();
    let mut affected = String::new();
    let mut index_dir = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--ref" => { reference = args.get(index + 1).cloned(); index += 2; }
            "--id" => { cid = args.get(index + 1).cloned(); index += 2; }
            "--hash" => { chash = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--affected" => { affected = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--index-dir" => { index_dir = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            _ => return 2,
        }
    }
    let (Some(reference), Some(cid)) = (reference, cid) else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let root = vault.resolver.root.clone();
    let record = root.join(&reference);
    let mut title = String::new();
    if record.is_file() {
        if let Ok((fields, _)) = split_frontmatter(&record) {
            title = clean_field(&fields, "title");
        }
    }
    let packs: HashSet<String> = affected.split(',').filter(|item| item.starts_with("context-packs/")).map(|item| item.to_string()).collect();
    let mut stores = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    match purge_receipts(&root, &reference, &cid, &chash) {
        Ok(count) => stores.push(("receipts".to_string(), "ok".to_string(), format!("purged={count}"))),
        Err(_) => { stores.push(("receipts".into(), "failed".into(), "error=OSError".into())); failed.push("receipts".into()); }
    }
    match purge_feedback(&root, &reference, &cid, &chash, &packs) {
        Ok(count) => stores.push(("feedback".to_string(), "ok".to_string(), format!("purged={count}"))),
        Err(_) => { stores.push(("feedback".into(), "failed".into(), "error=OSError".into())); failed.push("feedback".into()); }
    }
    let mut bases = Vec::new();
    if !index_dir.is_empty() {
        bases.push((PathBuf::from(&index_dir), "cache:".to_string()));
    }
    bases.push((root.clone(), String::new()));
    let mut removed = 0usize;
    let mut left = Vec::new();
    for (base_dir, label) in &bases {
        let embeddings = base_dir.join("indexes").join("embeddings");
        if !chash.is_empty() && embeddings.is_dir() {
            let mut paths = Vec::new();
            if let Ok(entries) = fs::read_dir(&embeddings) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.file_name().and_then(|name| name.to_str()).map(|name| name.starts_with(&format!("{chash}-"))).unwrap_or(false) {
                        paths.push(path);
                    }
                }
            }
            paths.sort();
            for path in &paths {
                if fs::remove_file(path).is_ok() {
                    removed += 1;
                }
            }
            let mut leftover = Vec::new();
            if let Ok(entries) = fs::read_dir(&embeddings) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.file_name().and_then(|name| name.to_str()).map(|name| name.starts_with(&format!("{chash}-"))).unwrap_or(false) {
                        leftover.push(path);
                    }
                }
            }
            leftover.sort();
            for path in leftover {
                left.push(format!("{label}{}", path.file_name().and_then(|name| name.to_str()).unwrap_or("")));
            }
        }
    }
    let embed_state = if left.is_empty() { "ok" } else { "failed" };
    let embed_detail = format!("removed={removed}{}", if left.is_empty() { String::new() } else { format!(" residual={}", left.join(",")) });
    stores.push(("embeddings".into(), embed_state.into(), embed_detail));
    if embed_state == "failed" { failed.push("embeddings".into()); }

    let mut residual = Vec::new();
    for (base_dir, label) in &bases {
        let indexes = base_dir.join("indexes");
        if !indexes.is_dir() {
            continue;
        }
        let embeddings = indexes.join("embeddings");
        let summaries = indexes.join("summaries");
        let mut paths = rglob_files(&indexes);
        paths.sort();
        for path in paths {
            if !path.is_file() || path.starts_with(&embeddings) || path.starts_with(&summaries) {
                continue;
            }
            let ext = path.extension().and_then(|item| item.to_str()).unwrap_or("");
            if !matches!(ext, "tsv" | "txt" | "json" | "md" | "jsonl") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue; };
            if mentions(&text, &[&reference, &chash]) {
                let rel = path.strip_prefix(base_dir).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                residual.push(format!("{label}{rel}"));
            }
        }
    }
    let search_state = if residual.is_empty() { "ok" } else { "failed" };
    stores.push(("search-index".into(), search_state.into(), format!("residual={}", if residual.is_empty() { "none".into() } else { residual.join(",") })));
    if search_state == "failed" { failed.push("search-index".into()); }

    let mut summary_residual = Vec::new();
    let record_name = record.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string();
    for (base_dir, label) in &bases {
        let summaries = base_dir.join("indexes").join("summaries");
        if !summaries.is_dir() {
            continue;
        }
        for folder in lineage::summary_folders(&vault) {
            let name = folder.strip_prefix(&root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default().replace('/', "__") + ".md";
            let text = lineage::summary_text(&mut vault, &folder);
            let target = summaries.join(&name);
            let current = fs::read_to_string(&target).ok();
            if current.as_deref() != Some(text.as_str()) {
                let tmp = target.with_extension("tmp");
                let _ = fs::write(&tmp, &text);
                let _ = fs::rename(&tmp, &target);
            }
        }
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(&summaries) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        for path in paths {
            if fs::read_to_string(&path).unwrap_or_default().contains(&format!("]({record_name})")) {
                let rel = path.strip_prefix(base_dir).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                summary_residual.push(format!("{label}{rel}"));
            }
        }
    }
    let folder_index = record.parent().unwrap_or(&root).join("index.md");
    if folder_index.is_file() && bf_is_ours(&folder_index) {
        if let Ok(text) = fs::read_to_string(&folder_index) {
            for line in text.lines() {
                if line.contains(&format!("]({record_name})")) && ((!title.is_empty() && line.contains(&title)) || line.contains(" - ")) {
                    summary_residual.push(folder_index.strip_prefix(&root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default());
                    break;
                }
            }
        }
    }
    let summary_state = if summary_residual.is_empty() { "ok" } else { "failed" };
    stores.push(("folder-summary".into(), summary_state.into(), format!("residual={}", if summary_residual.is_empty() { "none".into() } else { summary_residual.join(",") })));
    if summary_state == "failed" { failed.push("folder-summary".into()); }

    let cache_base = std::env::var("MEMTHENA_CACHE_DIR").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| {
        let xdg = std::env::var("XDG_CACHE_HOME").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| {
            format!("{}/.cache", std::env::var("HOME").unwrap_or_else(|_| "~".into()))
        });
        format!("{xdg}/llm-brain")
    });
    let mut dropped = 0usize;
    let mut kept_copies = Vec::new();
    let records = PathBuf::from(&cache_base).join("records");
    if records.is_dir() {
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(&records) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("pickle") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        for path in paths {
            let Ok(data) = fs::read(&path) else { continue; };
            let hit = [reference.as_bytes(), chash.as_bytes()].iter().any(|item| !item.is_empty() && data.windows(item.len()).any(|window| window == *item));
            if !hit {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                dropped += 1;
            } else {
                kept_copies.push(path.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string());
            }
        }
    }
    let cache_state = if kept_copies.is_empty() { "ok" } else { "failed" };
    stores.push(("record-cache".into(), cache_state.into(), format!("dropped={dropped}{}", if kept_copies.is_empty() { String::new() } else { format!(" residual={}", kept_copies.join(",")) })));
    if cache_state == "failed" { failed.push("record-cache".into()); }

    let registry = root.join("audit").join("neural-expansion-exports.tsv");
    let mut stale = Vec::new();
    if registry.is_file() {
        let mut outputs = Vec::new();
        if let Ok(text) = fs::read_to_string(&registry) {
            for line in text.lines().skip(1) {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() >= 3 && !outputs.iter().any(|item| item == parts[2]) {
                    outputs.push(parts[2].to_string());
                }
            }
        }
        for output in outputs {
            let page = PathBuf::from(&output);
            let text = if page.is_file() { fs::read_to_string(&page).unwrap_or_default() } else { String::new() };
            let title_needle = if title.len() >= 8 { title.as_str() } else { "" };
            if mentions(&text, &[&reference, &chash, title_needle]) {
                stale.push(output);
            }
        }
    }
    let neural_state = if stale.is_empty() { "ok" } else { "failed" };
    stores.push(("neural-expansion-export".into(), neural_state.into(), format!("stale={}", if stale.is_empty() { "none".into() } else { stale.join(",") })));
    if neural_state == "failed" { failed.push("neural-expansion-export".into()); }

    for (name, state, detail) in stores {
        println!("derived_store={name} state={state} {detail}");
    }
    println!("failed_stores={}", if failed.is_empty() { "none".into() } else { failed.join(",") });
    0
}

#[allow(dead_code)]
fn _keep() {
    let _ = OpenOptions::new().custom_flags(0);
    let _ = Write::write(&mut Vec::<u8>::new(), b"");
    let _ = frontmatter::parse_bytes(b"");
}
