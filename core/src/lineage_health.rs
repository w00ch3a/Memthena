//! Vault health command ported from lib/memory_lineage.py.

use crate::frontmatter::FieldValue;
use crate::lineage::{self, BaseArgs};
use crate::lineage_more::human_review_state;
use crate::lineage_rest::{clean_field, require_project, split_frontmatter};
use crate::signals::{self};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn reserved_body_keys() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^(brain_[a-z_]+|verified|generated)\s*:").unwrap())
}

fn human_claim() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(human[- ]verified|verified by (?:a )?human|human[- ]approved)\b").unwrap())
}

fn norm_name(text: &str) -> String {
    let stripped = Regex::new(r"(?i)[ _-]*(copy|final|new|old|\(\d+\)|v\d+)$").unwrap().replace(text, "");
    stripped.to_lowercase().chars().filter(|ch| ch.is_ascii_alphanumeric()).collect()
}

fn sequence_ratio(left: &str, right: &str) -> f64 {
    if left.is_empty() && right.is_empty() {
        return 1.0;
    }
    let a: Vec<char> = left.chars().collect();
    let b: Vec<char> = right.chars().collect();
    let matches = matching_blocks(&a, &b);
    let length = a.len() + b.len();
    if length == 0 { 1.0 } else { 2.0 * matches as f64 / length as f64 }
}

fn matching_blocks(a: &[char], b: &[char]) -> usize {
    fn longest(a: &[char], b: &[char], alo: usize, ahi: usize, blo: usize, bhi: usize) -> (usize, usize, usize) {
        let mut besti = alo;
        let mut bestj = blo;
        let mut bestsize = 0usize;
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            let mut newj2len = HashMap::new();
            for j in blo..bhi {
                if a[i] != b[j] {
                    continue;
                }
                let k = j2len.get(&(j.wrapping_sub(1))).copied().unwrap_or(0) + 1;
                newj2len.insert(j, k);
                if k > bestsize {
                    besti = i + 1 - k;
                    bestj = j + 1 - k;
                    bestsize = k;
                }
            }
            j2len = newj2len;
        }
        (besti, bestj, bestsize)
    }
    fn collect(a: &[char], b: &[char], alo: usize, ahi: usize, blo: usize, bhi: usize, total: &mut usize) {
        let (i, j, k) = longest(a, b, alo, ahi, blo, bhi);
        if k == 0 {
            return;
        }
        collect(a, b, alo, i, blo, j, total);
        *total += k;
        collect(a, b, i + k, ahi, j + k, bhi, total);
    }
    let mut total = 0usize;
    collect(a, b, 0, a.len(), 0, b.len(), &mut total);
    total
}

fn close_name(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) >= 8 && sequence_ratio(a, b) >= 0.92)
}

fn namesakes_distinct(left: &Path, right: &Path) -> bool {
    let Ok((ma, ba)) = split_frontmatter(left) else { return false; };
    let Ok((mb, bb)) = split_frontmatter(right) else { return false; };
    signals::distinct_entity_ids(&ma, &ba, &mb, &bb).0
}

fn glob_okf(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let okf = root.join("okf");
    if !okf.is_dir() {
        return out;
    }
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return; };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(&path, out);
            } else if meta.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
    if let Ok(entries) = fs::read_dir(&okf) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                walk(&path, &mut out);
            }
        }
    }
    out.sort();
    out
}

fn health_findings(root: &Path, host_configs: &[String]) -> Vec<(String, String, String, String)> {
    let mut findings = Vec::new();
    let files = glob_okf(root);
    let mut parsed = Vec::new();
    for path in &files {
        let rel = path.strip_prefix(root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        match split_frontmatter(path) {
            Err(err) => {
                findings.push(("broken-frontmatter".into(), rel, lineage::one(&err, 120), "fix the YAML header; the record is invisible to recall".into()));
            }
            Ok((meta, body)) => {
                parsed.push((path.clone(), meta.clone(), body.clone()));
                let block_re = Regex::new(r"(?ms)^---[ \t]*\n(.*?)^---[ \t]*$").unwrap();
                for caps in block_re.captures_iter(&body) {
                    let block = caps.get(1).map(|item| item.as_str()).unwrap_or("");
                    let mut keys: Vec<String> = reserved_body_keys().captures_iter(block).filter_map(|item| item.get(1).map(|value| value.as_str().to_string())).collect();
                    if !keys.is_empty() {
                        keys.sort();
                        keys.dedup();
                        findings.push(("smuggled-frontmatter".into(), rel.clone(), format!("body block sets {}", keys.into_iter().take(4).collect::<Vec<_>>().join(",")), "remove the body block or move the fields into the real header".into()));
                        break;
                    }
                }
                let generated = match crate::lineage_rest::field(&meta, "generated") {
                    Some(FieldValue::Map(map)) => map.clone(),
                    _ => Vec::new(),
                };
                if human_review_state(&meta) == "lapsed" {
                    let at = signals::clean(generated.iter().find(|(key, _)| key == "at").map(|(_, value)| value));
                    findings.push(("human-review-lapsed".into(), rel.clone(), format!("edited at {at}, after the last human review"), "ask a person to re-verify: memthena verify PROJECT REF --reason TEXT".into()));
                }
                let verified = match crate::lineage_rest::field(&meta, "verified") {
                    Some(FieldValue::Map(map)) => map.clone(),
                    _ => Vec::new(),
                };
                let author = signals::clean(generated.iter().find(|(key, _)| key == "by").map(|(_, value)| value));
                let human_author = author.starts_with("human:");
                let reviewed_by = clean_field(&meta, "brain_reviewed_by");
                if !human_author && !reviewed_by.starts_with("human:") {
                    let verified_by = signals::clean(verified.iter().find(|(key, _)| key == "by").map(|(_, value)| value));
                    if verified_by.starts_with("human:") {
                        findings.push(("unproven-human-verification".into(), rel.clone(), format!("verified.by={verified_by} but written by {}", if author.is_empty() { "unknown" } else { &author }), "confirm with the person or drop the claim".into()));
                    } else if human_claim().is_match(&body) {
                        findings.push(("unproven-human-verification".into(), rel.clone(), format!("body claims human verification; written by {}", if author.is_empty() { "unknown" } else { &author }), "confirm with the person or drop the claim".into()));
                    }
                }
            }
        }
    }
    let mut linked = HashSet::new();
    let relation = ["brain_supports", "brain_conflicts", "brain_supersedes", "brain_version_of", "brain_depends_on", "brain_derived_from"];
    for (path, meta, _) in &parsed {
        for name in relation {
            for reference in signals::ref_list(crate::lineage_rest::field(meta, name)) {
                let target = if reference.starts_with("okf/") {
                    reference
                } else {
                    let parent = path.parent().and_then(|item| item.strip_prefix(root).ok()).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                    format!("{parent}/{}.md", reference.trim_end_matches(".md"))
                };
                let rel = path.strip_prefix(root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                linked.insert((rel.clone(), target.clone()));
                linked.insert((target, rel));
            }
        }
    }
    let mut by_folder: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for path in &files {
        by_folder.entry(path.parent().unwrap_or(root).to_path_buf()).or_default().push(path.clone());
    }
    let mut folders: Vec<PathBuf> = by_folder.keys().cloned().collect();
    folders.sort();
    for folder in folders {
        let members = by_folder.get(&folder).cloned().unwrap_or_default();
        let names: Vec<(PathBuf, String)> = members.iter().map(|path| (path.clone(), norm_name(path.file_stem().and_then(|name| name.to_str()).unwrap_or("")))).collect();
        let mut buckets: HashMap<String, Vec<(PathBuf, String)>> = HashMap::new();
        for (path, name) in names {
            buckets.entry(name.chars().take(5).collect()).or_default().push((path, name));
        }
        for bucket in buckets.values() {
            if bucket.len() > 200 {
                continue;
            }
            for index in 0..bucket.len() {
                for other in (index + 1)..bucket.len() {
                    let (left, a) = &bucket[index];
                    let (right, b2) = &bucket[other];
                    let pair = (
                        left.strip_prefix(root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default(),
                        right.strip_prefix(root).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default(),
                    );
                    if !a.is_empty() && close_name(a, b2) && !linked.contains(&pair) {
                        if namesakes_distinct(left, right) {
                            findings.push(("namesake".into(), pair.0, format!("~{}", pair.1), "different entities with look-alike names: keep both, do not merge".into()));
                            continue;
                        }
                        findings.push(("near-duplicate-name".into(), pair.0, format!("~{}", pair.1), "merge or supersede one of them".into()));
                    }
                }
            }
        }
    }
    let mut keys: Vec<String> = parsed.iter().map(|(_, meta, _)| clean_field(meta, "brain_state_key")).filter(|key| !key.is_empty()).collect();
    keys.sort();
    keys.dedup();
    let normalised: Vec<(String, String)> = keys.into_iter().map(|key| {
        let norm = key.to_lowercase().chars().filter(|ch| ch.is_ascii_alphanumeric()).collect();
        (key, norm)
    }).collect();
    for index in 0..normalised.len() {
        for other in (index + 1)..normalised.len() {
            let (a, na) = &normalised[index];
            let (b2, nb) = &normalised[other];
            if na == nb || (na.len().min(nb.len()) >= 6 && close_name(na, nb)) {
                findings.push(("state-key-near-collision".into(), format!("state:{a}"), format!("~state:{b2}"), "use one state key so updates resolve".into()));
            }
        }
    }
    if files.len() >= 20 {
        let mut minutes: HashMap<i64, usize> = HashMap::new();
        for path in &files {
            if let Ok(meta) = fs::metadata(path) {
                if let Ok(modified) = meta.modified() {
                    if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
                        let minute = (duration.as_secs() / 60) as i64;
                        *minutes.entry(minute).or_insert(0) += 1;
                    }
                }
            }
        }
        if let Some((minute, count)) = minutes.iter().max_by(|left, right| left.1.cmp(right.1).then(left.0.cmp(right.0))) {
            if *count >= 20 && (*count as f64) >= 0.8 * files.len() as f64 {
                let when = signals::iso(Some(*minute * 60 * 1_000_000));
                let stamp = format!("{}Z", when.chars().take(16).collect::<String>());
                findings.push(("mass-rewrite".into(), "okf/".into(), format!("{count}/{} files modified at {stamp}", files.len()), "check for a sync or tool that rewrote the vault; do not trust mtimes".into()));
            }
        }
    }
    for config in host_configs {
        let path = PathBuf::from(shellexpand(config));
        if !path.is_file() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue; };
        if !["memthena", "llm-brain", "llm_brain"].iter().any(|name| text.contains(name)) {
            findings.push(("dropped-host-config".into(), path.to_string_lossy().into_owned(), "host config no longer declares memthena (MCP, hook or plugin)".into(), "re-run the host install or re-add the memthena entry".into()));
        }
    }
    findings
}

fn shellexpand(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        format!("{}/{}", std::env::var("HOME").unwrap_or_else(|_| "~".into()), rest)
    } else {
        path.to_string()
    }
}

fn health_score(findings: &[(String, String, String, String)]) -> i64 {
    let weights = [
        ("broken-frontmatter", 10, 40),
        ("smuggled-frontmatter", 10, 30),
        ("unproven-human-verification", 8, 24),
        ("dropped-host-config", 15, 30),
        ("missing-host-plugin", 15, 30),
        ("missing-memory-provider", 15, 30),
        ("stale-host-plugin", 8, 24),
        ("mass-rewrite", 10, 10),
        ("near-duplicate-name", 2, 20),
        ("state-key-near-collision", 3, 15),
        ("namesake", 0, 0),
        ("human-review-lapsed", 2, 20),
    ];
    let mut penalty: HashMap<String, i64> = HashMap::new();
    for (category, _, _, _) in findings {
        let (weight, cap) = weights.iter().find(|item| item.0 == category).map(|item| (item.1, item.2)).unwrap_or((2, 10));
        let entry = penalty.entry(category.clone()).or_insert(0);
        *entry = cap.min(*entry + weight);
    }
    (100 - penalty.values().sum::<i64>()).max(0)
}

fn default_host_configs() -> Vec<String> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "~".into()));
    let hermes = PathBuf::from(std::env::var("HERMES_HOME").unwrap_or_else(|_| home.join(".hermes").to_string_lossy().into_owned()));
    vec![
        hermes.join("config.yaml").to_string_lossy().into_owned(),
        home.join(".codex").join("config.toml").to_string_lossy().into_owned(),
        home.join(".claude").join("settings.json").to_string_lossy().into_owned(),
        home.join(".gemini").join("settings.json").to_string_lossy().into_owned(),
    ]
}

fn host_plugin_findings() -> Vec<(String, String, String, String)> {
    let helper = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("lib").join("host_plugin_health.py");
    let helper = if helper.is_file() {
        helper
    } else {
        PathBuf::from("lib/host_plugin_health.py")
    };
    if !helper.is_file() {
        return Vec::new();
    }
    let Ok(output) = Command::new("python3").arg(&helper).arg("--json").output() else { return Vec::new(); };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut findings = Vec::new();
    // Parse the compact JSON list of findings objects without a JSON crate.
    let mut rest = text.as_ref();
    while let Some(start) = rest.find("{\"category\":") {
        rest = &rest[start..];
        let category = json_field(rest, "category");
        let refer = json_field(rest, "ref");
        let detail = json_field(rest, "detail");
        let recommendation = json_field(rest, "recommendation");
        if !category.is_empty() {
            findings.push((category, refer, detail, recommendation));
        }
        rest = &rest[1..];
    }
    findings
}

fn json_field(text: &str, key: &str) -> String {
    let needle = format!("\"{key}\":");
    let Some(at) = text.find(&needle) else { return String::new(); };
    let rest = text[at + needle.len()..].trim_start();
    if !rest.starts_with('"') {
        return String::new();
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => break,
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            },
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn health_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut host_config = Vec::new();
    let mut hosts = "none".to_string();
    let mut fail_under = None;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--host-config" => { if let Some(value) = args.get(index + 1) { host_config.push(value.clone()); } index += 2; }
            "--hosts" => { hosts = args.get(index + 1).cloned().unwrap_or_else(|| "none".into()); index += 2; }
            "--fail-under" => { fail_under = args.get(index + 1).and_then(|value| value.parse().ok()); index += 2; }
            "--json" => { json = true; index += 1; }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() { return 2; }
    let root = fs::canonicalize(&base.project).unwrap_or_else(|_| PathBuf::from(&base.project));
    let mut hosts_list = host_config;
    if hosts == "auto" {
        hosts_list.extend(default_host_configs());
    }
    let mut findings = health_findings(&root, &hosts_list);
    findings.sort();
    findings.dedup();
    if hosts == "auto" {
        findings.extend(host_plugin_findings());
        findings.sort();
        findings.dedup();
    }
    let score = health_score(&findings);
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"score\":");
        out.push_str(&score.to_string());
        out.push_str(",\"findings\":[");
        for (i, (category, refer, detail, recommendation)) in findings.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str("{\"category\":");
            lineage::json_string(category, &mut out);
            out.push_str(",\"ref\":");
            lineage::json_string(refer, &mut out);
            out.push_str(",\"detail\":");
            lineage::json_string(detail, &mut out);
            out.push_str(",\"recommendation\":");
            lineage::json_string(recommendation, &mut out);
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
    } else {
        println!("category\tref\tdetail\trecommendation");
        for row in findings {
            println!("{}\t{}\t{}\t{}", row.0, row.1, row.2, row.3);
        }
        println!("health_score={score}");
    }
    if fail_under.map(|limit| score < limit).unwrap_or(false) { 1 } else { 0 }
}
