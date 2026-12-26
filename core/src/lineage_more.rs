//! Remaining lineage read/write commands after the first lineage_rest batch.

use crate::frontmatter::FieldValue;
use crate::lineage::{self, BaseArgs};
use crate::lineage_rest::{self, clean_field, date_of, days_between, field, parse_now, require_project, split_frontmatter, supporting_visible, vault_of};
use crate::signals::{self, Vault};
use crate::vault;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

const RELATION_FIELDS: [&str; 6] = [
    "brain_supports",
    "brain_conflicts",
    "brain_supersedes",
    "brain_version_of",
    "brain_depends_on",
    "brain_derived_from",
];

pub(crate) fn history_state(vault: &mut Vault, path: &Path, now: i64, derived: &HashMap<String, Vec<(String, String, String)>>) -> (String, String) {
    let rel = vault.rel(path);
    let entries = derived.get(&rel).cloned().unwrap_or_default();
    let recorded = signals::record_created(vault.meta(path));
    if let Some(recorded) = recorded {
        if recorded > now {
            return ("future".into(), format!("RECORDED AFTER the as-of date ({}); not evidence as of {}", date_of(recorded), date_of(now)));
        }
    }
    for (label, target, stamp) in &entries {
        let when = signals::parse_time_text(stamp);
        if label == "retracted" && (when.is_none() || when.unwrap() <= now) {
            let on = when.map(|item| format!(" on {}", date_of(item))).unwrap_or_default();
            return ("retracted".into(), format!("RETRACTED{on} (`{target}`)"));
        }
    }
    let mut later = Vec::new();
    for (label, target, stamp) in &entries {
        let when = signals::parse_time_text(stamp);
        if (label == "superseded-by" || label == "revised") && (when.is_none() || when.unwrap() <= now) {
            later.push((when.unwrap_or(now), target.clone()));
        }
    }
    if !later.is_empty() {
        later.sort();
        let (when, target) = later.last().cloned().unwrap();
        let title = vault.resolver.canonical_ref(&target).map(|item| lineage::one(&vault.title(&item), 80)).unwrap_or_else(|| target.clone());
        return ("historical".into(), format!("HISTORICAL, superseded by `{target}` ({title}) on {}", date_of(when)));
    }
    let fields = vault.meta(path).to_vec();
    if let Some(valid_to) = signals::parse_time(field(&fields, "brain_valid_to")) {
        if valid_to <= now {
            return ("expired".into(), format!("EXPIRED on {} (valid_to)", date_of(valid_to)));
        }
    }
    let key = clean_field(&fields, "brain_state_key");
    let created = signals::record_created(&fields);
    if !key.is_empty() {
        if let Some(created) = created {
            let mut newer = Vec::new();
            for other in vault.semantic_files() {
                if other == path || clean_field(vault.meta(&other), "brain_state_key") != key {
                    continue;
                }
                if !vault.resolver.effective(&other) || !vault.resolver.visible(&other, true) {
                    continue;
                }
                if let Some(when) = signals::record_created(vault.meta(&other)) {
                    if created < when && when <= now {
                        newer.push((when, vault.rel(&other)));
                    }
                }
            }
            if !newer.is_empty() {
                newer.sort();
                let (when, target) = newer.last().cloned().unwrap();
                return ("older-value".into(), format!("OLDER VALUE for state `{key}`; newer record `{target}` on {} (not an explicit supersession)", date_of(when)));
            }
        }
    }
    ("current".into(), format!("CURRENT as of {}", date_of(now)))
}

pub(crate) fn history_states_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut selected = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--selected" {
            selected = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(selected) = selected else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    let derived = lineage::derived_labels(&mut vault);
    let refs = read_lines(&selected);
    let mut rows = Vec::new();
    for (index, reference) in refs.iter().enumerate() {
        let Some(path) = vault.resolver.canonical_ref(reference) else {
            rows.push((i64::MAX, index, reference.clone(), String::new(), "unknown".to_string(), false));
            continue;
        };
        let (state, label) = history_state(&mut vault, &path, now, &derived);
        let created = signals::record_created(vault.meta(&path));
        rows.push((created.unwrap_or(i64::MAX), index, reference.clone(), label, state, created.is_some()));
    }
    rows.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    for (created, _, reference, label, state, known) in rows {
        let observed = if known { signals::iso(Some(created)) } else { String::new() };
        println!("{reference}\t{observed}\t{state}\t{label}");
    }
    0
}

fn content_set(text: &str) -> HashSet<String> {
    lineage::terms(text).into_iter().collect()
}

fn superseded_match(vault: &mut Vault, review: &Path, now: i64) -> HashMap<String, String> {
    let Ok((fields, body)) = split_frontmatter(review) else {
        return HashMap::from([("verdict".into(), "ok".into())]);
    };
    let text = format!("{}\n{}", clean_field(&fields, "title"), body);
    let terms = content_set(&text);
    let tokens: HashSet<String> = signals::answer_tokens(&text).into_iter().map(|item| item.to_lowercase()).collect();
    if terms.is_empty() {
        return HashMap::from([("verdict".into(), "ok".into())]);
    }
    let mut targets = HashSet::new();
    for name in ["brain_supersedes", "brain_version_of"] {
        for reference in signals::ref_list(field(&fields, name)) {
            if let Some(path) = vault.resolver.canonical_ref(&reference) {
                targets.insert(path);
            }
        }
    }
    let derived = lineage::derived_labels(vault);
    let mut best: Option<(f64, PathBuf, String)> = None;
    for path in vault.semantic_files() {
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let (state, label) = history_state(vault, &path, now, &derived);
        if !matches!(state.as_str(), "historical" | "older-value" | "retracted" | "expired") {
            continue;
        }
        let other = format!("{}\n{}", vault.title(&path), vault.body(&path));
        let other_terms = content_set(&other);
        if other_terms.is_empty() {
            continue;
        }
        let inter = terms.intersection(&other_terms).count() as f64;
        let union = terms.union(&other_terms).count() as f64;
        let jaccard = if union == 0.0 { 0.0 } else { inter / union };
        let other_tokens: HashSet<String> = signals::answer_tokens(&other).into_iter().map(|item| item.to_lowercase()).collect();
        if jaccard < 0.8 || tokens != other_tokens {
            continue;
        }
        if best.as_ref().map(|item| jaccard > item.0).unwrap_or(true) {
            best = Some((jaccard, path, label));
        }
    }
    let Some((score, path, label)) = best else {
        return HashMap::from([("verdict".into(), "ok".into())]);
    };
    let mut replacement = String::new();
    for (name, target, _) in derived.get(&vault.rel(&path)).cloned().unwrap_or_default() {
        if (name == "superseded-by" || name == "revised") && !target.is_empty() {
            replacement = target;
        }
    }
    if !replacement.is_empty() {
        if let Some(rpath) = vault.resolver.canonical_ref(&replacement) {
            if targets.contains(&rpath) {
                return HashMap::from([("verdict".into(), "ok".into())]);
            }
        }
    }
    HashMap::from([
        ("verdict".into(), "hold".into()),
        ("matches".into(), vault.rel(&path)),
        ("label".into(), label),
        ("similarity".into(), format!("{score:.2}")),
    ])
}

pub(crate) fn superseded_match_cmd(args: &[String]) -> i32 {
    let (base, review) = match review_base(args) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    let row = superseded_match(&mut vault, Path::new(&review), now);
    println!("{}\t{}\t{}\t{}", row.get("verdict").cloned().unwrap_or_default(), row.get("matches").cloned().unwrap_or_default(), row.get("label").cloned().unwrap_or_default(), row.get("similarity").cloned().unwrap_or_default());
    0
}

fn flip_flop(vault: &mut Vault, review: &Path) -> HashMap<String, String> {
    let Ok((fields, body)) = split_frontmatter(review) else {
        return HashMap::from([("verdict".into(), "ok".into())]);
    };
    let key = clean_field(&fields, "brain_state_key");
    if key.is_empty() {
        return HashMap::from([("verdict".into(), "ok".into())]);
    }
    let mut records = Vec::new();
    for path in vault.semantic_files() {
        if clean_field(vault.meta(&path), "brain_state_key") != key || !vault.resolver.visible(&path, true) {
            continue;
        }
        records.push((signals::record_created(vault.meta(&path)).unwrap_or(i64::MIN), vault.rel(&path), content_set(&format!("{}\n{}", vault.title(&path), vault.body(&path)))));
    }
    if records.len() < 2 {
        return HashMap::from([("verdict".into(), "ok".into())]);
    }
    records.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    let mine = content_set(&format!("{}\n{}", clean_field(&fields, "title"), body));
    let mut shared = mine.clone();
    for (_, _, terms) in &records {
        shared = shared.intersection(terms).cloned().collect();
    }
    let own: HashSet<String> = mine.difference(&shared).cloned().collect();
    let current: HashSet<String> = records.last().unwrap().2.difference(&shared).cloned().collect();
    let carries = |value: &HashSet<String>| if value.is_empty() { 0.0 } else { own.intersection(value).count() as f64 / value.len() as f64 };
    if own.is_empty() || carries(&current) >= 0.5 {
        return HashMap::from([("verdict".into(), "ok".into())]);
    }
    for (_, rel, terms) in records.iter().rev().skip(1) {
        let older: HashSet<String> = terms.difference(&shared).cloned().collect();
        if !older.is_empty() && older != current && carries(&older) >= 0.6 {
            return HashMap::from([
                ("verdict".into(), "hold".into()),
                ("matches".into(), rel.clone()),
                ("current".into(), records.last().unwrap().1.clone()),
                ("changes".into(), records.len().to_string()),
            ]);
        }
    }
    HashMap::from([("verdict".into(), "ok".into())])
}

pub(crate) fn flip_flop_cmd(args: &[String]) -> i32 {
    let (base, review) = match review_base(args) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let mut vault = vault_of(&base);
    let row = flip_flop(&mut vault, Path::new(&review));
    println!("{}\t{}\t{}\t{}", row.get("verdict").cloned().unwrap_or_default(), row.get("matches").cloned().unwrap_or_default(), row.get("current").cloned().unwrap_or_default(), row.get("changes").cloned().unwrap_or_default());
    0
}

fn current_filter(vault: &mut Vault, refs: &[String], now: i64, window_days: i64, min_uses: i64) -> (Vec<(String, String)>, Vec<String>) {
    let derived = lineage::derived_labels(vault);
    let mut drops = Vec::new();
    let mut notices = Vec::new();
    let mut kept = Vec::new();
    for reference in refs {
        let Some(path) = vault.resolver.canonical_ref(reference) else { continue; };
        let (state, label) = history_state(vault, &path, now, &derived);
        if matches!(state.as_str(), "historical" | "older-value" | "retracted") {
            drops.push((reference.clone(), label));
        } else {
            kept.push(path);
        }
    }
    let (table, _) = signals::usage_table(vault);
    for path in kept {
        let created = signals::record_created(vault.meta(&path));
        let Some(created) = created else { continue; };
        if created > now || days_between(now, created) > window_days {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        let mut predecessors = Vec::new();
        for name in ["brain_supersedes", "brain_version_of"] {
            for reference in signals::ref_list(field(&fields, name)) {
                if let Some(target) = vault.resolver.canonical_ref(&reference) {
                    if target != path {
                        predecessors.push(target);
                    }
                }
            }
        }
        let key = clean_field(&fields, "brain_state_key");
        if !key.is_empty() && predecessors.is_empty() {
            let mut older = Vec::new();
            for other in vault.semantic_files() {
                if other == path || clean_field(vault.meta(&other), "brain_state_key") != key {
                    continue;
                }
                if let Some(when) = signals::record_created(vault.meta(&other)) {
                    if when < created && vault.resolver.effective(&other) {
                        older.push((when, other));
                    }
                }
            }
            if !older.is_empty() {
                older.sort_by(|left, right| left.0.cmp(&right.0));
                predecessors.push(older.last().unwrap().1.clone());
            }
        }
        for old in predecessors {
            if !vault.resolver.visible(&old, true) {
                continue;
            }
            let entry = table.get(&vault.rel(&old));
            let uses = entry.map(|item| item.uses + item.useful + item.partial).unwrap_or(0);
            if uses < min_uses {
                continue;
            }
            let lead_old = lineage::one(&signals::lead_sentences(&vault.body(&old), 120), 120);
            let lead_new = lineage::one(&signals::lead_sentences(&vault.body(&path), 120), 120);
            notices.push(format!("Changed on {}: was \"{lead_old}\" (`{}`), now \"{lead_new}\" (`{}`).", date_of(created), vault.rel(&old), vault.rel(&path)));
        }
    }
    (drops, notices)
}

pub(crate) fn current_filter_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut selected = None;
    let mut window = env_i64("MEMTHENA_CHANGE_NOTICE_DAYS", 30);
    let mut min_uses = env_i64("MEMTHENA_CHANGE_NOTICE_MIN_USES", 1);
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--selected" => { selected = args.get(index + 1).cloned(); index += 2; }
            "--window-days" => { window = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(window); index += 2; }
            "--min-uses" => { min_uses = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(min_uses); index += 2; }
            _ => return 2,
        }
    }
    let Some(selected) = selected else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    let (drops, notices) = current_filter(&mut vault, &read_lines(&selected), now, window, min_uses);
    for (reference, label) in drops {
        println!("drop\t{reference}\t{label}");
    }
    for line in notices {
        println!("notice\t{line}");
    }
    0
}

fn env_i64(name: &str, fallback: i64) -> i64 {
    std::env::var(name).ok().and_then(|value| if value.is_empty() { None } else { value.parse().ok() }).unwrap_or(fallback)
}

fn episode_first_seen(fields: &[(String, FieldValue)]) -> Option<i64> {
    signals::parse_time(field(fields, "brain_first_seen_at")).or_else(|| signals::parse_time(field(fields, "timestamp")))
}

fn norm_body(text: &str) -> String {
    let stripped = Regex::new(r"^\s*# [^\n]*\n").unwrap().replacen(text, 1, "");
    stripped.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

pub(crate) fn first_seen(root: &Path, source_hash: &str, review: &str) -> Option<i64> {
    let mut candidates = Vec::new();
    let mut hashes = HashSet::new();
    if !source_hash.is_empty() {
        hashes.insert(source_hash.to_string());
    }
    let mut episode_ids = HashSet::new();
    let mut body = String::new();
    if !review.is_empty() {
        if let Ok((fields, text)) = split_frontmatter(Path::new(review)) {
            body = text;
            if let Some(when) = signals::parse_time(field(&fields, "brain_first_seen_at")) {
                candidates.push(when);
            }
            let hash = clean_field(&fields, "brain_source_hash_sha256");
            if !hash.is_empty() {
                hashes.insert(hash);
            }
            let provenance = clean_field(&fields, "brain_provenance");
            if let Some(id) = provenance.strip_prefix("episode://") {
                episode_ids.insert(id.to_string());
            }
        }
    }
    let episodes = root.join("episodes");
    if (!hashes.is_empty() || !episode_ids.is_empty()) && episodes.is_dir() {
        for path in rglob_md(&episodes) {
            if path.is_symlink() || !path.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue; };
            if !hashes.iter().chain(episode_ids.iter()).any(|item| !item.is_empty() && text.contains(item)) {
                continue;
            }
            let Ok((fields, _)) = split_frontmatter(&path) else { continue; };
            if hashes.contains(&clean_field(&fields, "brain_source_hash_sha256")) || episode_ids.contains(&clean_field(&fields, "brain_episode_id")) {
                if let Some(when) = episode_first_seen(&fields) {
                    candidates.push(when);
                }
            }
        }
    }
    let wanted = norm_body(&body);
    if !wanted.is_empty() && wanted.len() >= 24 && root.join("okf").is_dir() {
        let probe = wanted.split(' ').next().unwrap_or("");
        for path in rglob_md(&root.join("okf")) {
            if path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()) == Some("retractions") || path.is_symlink() || !path.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue; };
            if !text.to_lowercase().contains(probe) {
                continue;
            }
            let Ok((fields, other)) = split_frontmatter(&path) else { continue; };
            if norm_body(&other) == wanted {
                if let Some(when) = signals::parse_time(field(&fields, "brain_first_seen_at")).or_else(|| signals::record_created(&fields)) {
                    candidates.push(when);
                }
            }
        }
    }
    candidates.into_iter().min()
}

pub(crate) fn first_seen_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut source_hash = String::new();
    let mut review = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--source-hash" => { source_hash = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--review" => { review = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() { return 2; }
    if let Some(when) = first_seen(Path::new(&base.project), &source_hash, &review) {
        println!("{}", signals::iso(Some(when)));
    }
    0
}

fn historical_sufficiency(vault: &mut Vault, refs: &[String], now: i64, task: &str) -> Vec<(String, String, String, String)> {
    let derived = lineage::derived_labels(vault);
    let mut keys = Vec::new();
    for reference in refs {
        let Some(path) = vault.resolver.canonical_ref(reference) else { continue; };
        let key = clean_field(vault.meta(&path), "brain_state_key");
        if !key.is_empty() && !keys.iter().any(|item| item == &key) {
            keys.push(key);
        }
    }
    let task_terms: HashSet<String> = lineage::terms(task).into_iter().collect();
    if !task_terms.is_empty() {
        for path in vault.semantic_files() {
            let key = clean_field(vault.meta(&path), "brain_state_key");
            let words: Vec<String> = Regex::new(r"[a-z0-9]+").unwrap().find_iter(&key.to_lowercase()).map(|item| item.as_str().to_string()).filter(|item| item.len() > 2).collect();
            if !key.is_empty() && !keys.iter().any(|item| item == &key) && !words.is_empty() && words.iter().all(|word| task_terms.contains(word)) && vault.resolver.visible(&path, true) {
                keys.push(key);
            }
        }
    }
    let mut rows = Vec::new();
    for key in keys {
        let mut holders = Vec::new();
        for path in vault.semantic_files() {
            if clean_field(vault.meta(&path), "brain_state_key") != key {
                continue;
            }
            if !vault.resolver.visible(&path, true) {
                continue;
            }
            holders.push(path);
        }
        let visible: Vec<PathBuf> = holders.iter().filter(|path| signals::record_created(vault.meta(path)).unwrap_or(now) <= now).cloned().collect();
        let later = holders.len() - visible.len();
        let mut current = Vec::new();
        for path in &visible {
            let (state, _) = history_state(vault, path, now, &derived);
            if state == "current" {
                current.push(vault.rel(path));
            }
        }
        if current.len() == 1 {
            rows.push((key, "determined".into(), current[0].clone(), format!("one value is in force as of {}", date_of(now))));
            continue;
        }
        let mut reason = if visible.is_empty() {
            "nothing about it was recorded by this date".to_string()
        } else if current.is_empty() {
            "every value recorded by this date had been superseded, retracted or had expired".to_string()
        } else {
            format!("{} competing values were in force", current.len())
        };
        if later > 0 {
            reason.push_str(&format!("; {later} later record(s) exist but are not evidence for this date"));
        }
        current.sort();
        rows.push((key, "insufficient".into(), if current.is_empty() { "-".into() } else { current.join(",") }, reason));
    }
    rows
}

pub(crate) fn historical_sufficiency_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut selected = None;
    let mut task = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--selected" => { selected = args.get(index + 1).cloned(); index += 2; }
            "--task" => { task = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            _ => return 2,
        }
    }
    let Some(selected) = selected else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    for row in historical_sufficiency(&mut vault, &read_lines(&selected), now, &task) {
        println!("{}\t{}\t{}\t{}", row.0, row.1, row.2, row.3);
    }
    0
}

pub(crate) fn handover_changes(vault: &mut Vault, since: i64, now: i64, limit: usize) -> Vec<String> {
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let derived = lineage::derived_labels(vault);
    for (reference, entries) in derived {
        for (label, target, stamp) in entries {
            let Some(when) = signals::parse_time_text(&stamp) else { continue; };
            if !(since < when && when <= now) {
                continue;
            }
            let title = vault.resolver.canonical_ref(&reference).map(|path| lineage::one(&vault.title(&path), 70)).unwrap_or_else(|| reference.clone());
            if label == "superseded-by" {
                events.push((when, format!("- {} superseded: {title} → `{target}`", date_of(when))));
                seen.insert(target);
            } else if label == "retracted" {
                events.push((when, format!("- {} retracted: {title} (`{reference}`)", date_of(when))));
            }
        }
    }
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, true) {
            continue;
        }
        let rel = vault.rel(&path);
        if seen.contains(&rel) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        let mut times = Vec::new();
        if let Some(when) = signals::record_created(&fields) { times.push(when); }
        if let Some(when) = signals::parse_time(field(&fields, "brain_reviewed_at")) { times.push(when); }
        times.extend(signals::verification_times(&fields));
        let changed = times.into_iter().filter(|when| since < *when && *when <= now).max();
        if let Some(changed) = changed {
            events.push((changed, format!("- {} new or re-verified: {} (`{rel}`)", date_of(changed), lineage::one(&vault.title(&path), 70))));
        }
    }
    events.sort_by(|left, right| right.0.cmp(&left.0).then(right.1.cmp(&left.1)));
    let extra = events.len().saturating_sub(limit);
    let mut lines: Vec<String> = events.into_iter().take(limit).map(|item| item.1).collect();
    if extra > 0 {
        lines.push(format!("- … {extra} more; run `memthena lineage show` or search for detail"));
    }
    lines
}

fn touches(text: &str) -> HashSet<String> {
    let mut found = HashSet::new();
    let body = Regex::new(r"((?:[A-Za-z0-9_.@-]+/)+[A-Za-z0-9_.@*-]+|[A-Za-z0-9_-]+\.(?:py|pyi|js|jsx|ts|tsx|mjs|cjs|go|rs|rb|java|kt|swift|c|h|cc|cpp|hpp|cs|php|sh|bash|zsh|md|json|yaml|yml|toml|ini|cfg|sql|html|css|scss|vue|svelte|lock|tf|gradle|xml))").unwrap();
    for caps in body.captures_iter(text) {
        let Some(found_match) = caps.get(1) else { continue; };
        let start = found_match.start();
        let end = found_match.end();
        let before_ok = start == 0 || !text[..start].chars().last().map(|ch| ch.is_ascii_alphanumeric() || ch == '_').unwrap_or(false);
        let after_ok = end == text.len() || !text[end..].chars().next().map(|ch| ch.is_ascii_alphanumeric() || ch == '_').unwrap_or(false);
        if before_ok && after_ok {
            found.insert(format!("path:{}", found_match.as_str().trim_matches(|ch| ch == '.' || ch == '/')));
        }
    }
    let state_re = Regex::new(r"\bstate[:=]\s*([A-Za-z0-9_.-]+)").unwrap();
    for caps in state_re.captures_iter(text) {
        if let Some(value) = caps.get(1) {
            found.insert(format!("state:{}", value.as_str()));
        }
    }
    found
}

pub(crate) fn handover_collisions(vault: &mut Vault, session: &str, limit: usize) -> Vec<String> {
    let mut owners: HashMap<String, HashSet<String>> = HashMap::new();
    let mut other = Vec::new();
    for item in lineage::open_working(&vault.resolver.root, "") {
        let owner = item.get("session").cloned().filter(|value| !value.is_empty()).unwrap_or_else(|| "-".into());
        for key in touches(item.get("text").map(String::as_str).unwrap_or("")) {
            owners.entry(key).or_default().insert(owner.clone());
        }
        if !session.is_empty() && owner != "-" && owner != session {
            other.push(format!("- [{owner}] {} (`{}`)", item.get("text").cloned().unwrap_or_default(), item.get("item_id").cloned().unwrap_or_default()));
        }
    }
    for (path, fields) in vault.frontmatter_dir("intentions") {
        let status = {
            let value = clean_field(&fields, "brain_intention_status");
            if value.is_empty() { "open".into() } else { value }
        };
        if clean_field(&fields, "type") != "Intention" || status != "open" {
            continue;
        }
        let scoped = signals::ref_list(field(&fields, "brain_principal"));
        if !scoped.is_empty() && !scoped.iter().any(|item| item == &vault.resolver.principal) {
            continue;
        }
        let kind = clean_field(&fields, "brain_trigger_kind");
        let value = clean_field(&fields, "brain_trigger_value");
        let key = match kind.as_str() {
            "path" => Some(format!("path:{}", value.trim_matches(|ch| ch == '.' || ch == '/'))),
            "state" => Some(format!("state:{value}")),
            _ => None,
        };
        if let Some(key) = key {
            let iid = {
                let value = clean_field(&fields, "brain_intention_id");
                if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
            };
            owners.entry(key).or_default().insert(format!("intention:{iid}"));
        }
    }
    let mut lines: Vec<String> = other.into_iter().take(limit).collect();
    let mut keys: Vec<String> = owners.keys().cloned().collect();
    keys.sort();
    for key in keys {
        if owners.get(&key).map(|set| set.len()).unwrap_or(0) >= 2 {
            let mut names: Vec<String> = owners.get(&key).unwrap().iter().cloned().collect();
            names.sort();
            lines.push(format!("- COLLISION on `{}`: {} — coordinate before editing", key.split_once(':').map(|(_, rest)| rest).unwrap_or(&key), names.join(", ")));
        }
    }
    lines.truncate(limit + 4);
    lines
}

pub(crate) fn handover_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut since = String::new();
    let mut session = String::new();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--since" => { since = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--session" => { session = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--json" => { json = true; index += 1; }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let since_parsed = if since.is_empty() { None } else { signals::parse_time_text(&since) };
    if !since.is_empty() && since_parsed.is_none() {
        eprintln!("--since must be an ISO-8601 datetime with timezone");
        return 64;
    }
    let mut vault = vault_of(&base);
    let changes = since_parsed.map(|when| handover_changes(&mut vault, when, now, 8)).unwrap_or_default();
    let others = handover_collisions(&mut vault, &session, 6);
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"since\":");
        match since_parsed {
            Some(when) => lineage::json_string(&signals::iso(Some(when)), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\"changes\":[");
        for (i, line) in changes.iter().enumerate() {
            if i > 0 { out.push(','); }
            lineage::json_string(line, &mut out);
        }
        out.push_str("],\"others\":[");
        for (i, line) in others.iter().enumerate() {
            if i > 0 { out.push(','); }
            lineage::json_string(line, &mut out);
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    if let Some(when) = since_parsed {
        println!("Since your last session ({}):", date_of(when));
        if changes.is_empty() {
            println!("- no approved changes");
        } else {
            println!("{}", changes.join("\n"));
        }
    }
    if !others.is_empty() {
        println!("Other agents' open work here:");
        println!("{}", others.join("\n"));
    }
    0
}

pub(crate) struct ForgottenReport {
    pub(crate) receipts: usize,
    pub(crate) usage_evidence: String,
    pub(crate) never_recalled_count: usize,
    pub(crate) never_recalled: Vec<(String, String, String)>,
    pub(crate) stale_requests_count: usize,
    pub(crate) stale_requests: Vec<(String, String, String, String)>,
}

pub(crate) fn forgotten_report(vault: &mut Vault, now: i64, days: i64, limit: usize) -> ForgottenReport {
    let (table, receipts) = signals::usage_table(vault);
    let mut never = Vec::new();
    if receipts > 0 {
        for path in vault.semantic_files() {
            if !vault.eligible(&path, now, true) {
                continue;
            }
            let rel = vault.rel(&path);
            if let Some(entry) = table.get(&rel) {
                if entry.uses != 0 || entry.rendered != 0 {
                    continue;
                }
            }
            let created = signals::record_created(vault.meta(&path));
            if let Some(created) = created {
                if days_between(now, created) < days {
                    continue;
                }
            }
            never.push((rel, lineage::one(&vault.title(&path), 100), created.map(|when| signals::iso(Some(when))).unwrap_or_default()));
        }
    }
    let mut stale = Vec::new();
    for (path, fields) in vault.frontmatter_dir("intentions") {
        let status = {
            let value = clean_field(&fields, "brain_intention_status");
            if value.is_empty() { "open".into() } else { value }
        };
        if clean_field(&fields, "type") != "Intention" || status != "open" {
            continue;
        }
        let scoped = signals::ref_list(field(&fields, "brain_principal"));
        if !scoped.is_empty() && !scoped.iter().any(|item| item == &vault.resolver.principal) {
            continue;
        }
        let iid = {
            let value = clean_field(&fields, "brain_intention_id");
            if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
        };
        let mut times = Vec::new();
        if let Some(when) = signals::parse_time(field(&fields, "brain_created_at")) { times.push(when); }
        if let Some(when) = signals::parse_time(field(&fields, "brain_last_fired_at")) { times.push(when); }
        for row in lineage_rest::patches(&vault.resolver.root, &iid) {
            if let Some(first) = row.first() {
                if let Some(when) = signals::parse_time_text(first) {
                    times.push(when);
                }
            }
        }
        if let Some(last) = times.into_iter().max() {
            if days_between(now, last) >= days {
                stale.push((iid, "intention".into(), lineage::one(&clean_field(&fields, "brain_intention_action"), 120), signals::iso(Some(last))));
            }
        }
    }
    for item in lineage::open_working(&vault.resolver.root, "") {
        if let Some(last) = item.get("recorded_at").and_then(|value| signals::parse_time_text(value)) {
            if days_between(now, last) >= days {
                stale.push((item.get("item_id").cloned().unwrap_or_default(), "working".into(), lineage::one(item.get("text").map(String::as_str).unwrap_or(""), 120), signals::iso(Some(last))));
            }
        }
    }
    never.sort_by(|left, right| left.2.cmp(&right.2).then(left.0.cmp(&right.0)));
    stale.sort_by(|left, right| left.3.cmp(&right.3).then(left.0.cmp(&right.0)));
    ForgottenReport {
        receipts,
        usage_evidence: if receipts > 0 { "receipts".into() } else { "none (receipts are opt-in: --receipt or MEMTHENA_RECEIPTS=1)".into() },
        never_recalled_count: never.len(),
        never_recalled: never.into_iter().take(limit).collect(),
        stale_requests_count: stale.len(),
        stale_requests: stale.into_iter().take(limit).collect(),
    }
}

pub(crate) fn forgotten_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut days = 30i64;
    let mut limit = 20usize;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--days" => { days = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(30); index += 2; }
            "--limit" => { limit = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(20); index += 2; }
            "--json" => { json = true; index += 1; }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    let report = forgotten_report(&mut vault, now, days, limit);
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"days\":");
        out.push_str(&days.to_string());
        out.push_str(",\"receipts\":");
        out.push_str(&report.receipts.to_string());
        out.push_str(",\"usage_evidence\":");
        lineage::json_string(&report.usage_evidence, &mut out);
        out.push_str(",\"never_recalled_count\":");
        out.push_str(&report.never_recalled_count.to_string());
        out.push_str(",\"never_recalled\":[");
        for (i, row) in report.never_recalled.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str("{\"ref\":");
            lineage::json_string(&row.0, &mut out);
            out.push_str(",\"title\":");
            lineage::json_string(&row.1, &mut out);
            out.push_str(",\"saved\":");
            lineage::json_string(&row.2, &mut out);
            out.push('}');
        }
        out.push_str("],\"stale_requests_count\":");
        out.push_str(&report.stale_requests_count.to_string());
        out.push_str(",\"stale_requests\":[");
        for (i, row) in report.stale_requests.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str("{\"id\":");
            lineage::json_string(&row.0, &mut out);
            out.push_str(",\"kind\":");
            lineage::json_string(&row.1, &mut out);
            out.push_str(",\"text\":");
            lineage::json_string(&row.2, &mut out);
            out.push_str(",\"last_update\":");
            lineage::json_string(&row.3, &mut out);
            out.push('}');
        }
        out.push_str("]}");
        println!("{out}");
        return 0;
    }
    println!("forgotten=ok days={days} receipts={} never_recalled={} stale_requests={}", report.receipts, report.never_recalled_count, report.stale_requests_count);
    if report.receipts == 0 {
        println!("usage evidence: {}", report.usage_evidence);
    }
    for row in report.never_recalled {
        println!("never-recalled\t{}\t{}\t{}", row.0, row.2.chars().take(10).collect::<String>(), row.1);
    }
    for row in report.stale_requests {
        println!("stale-{}\t{}\t{}\t{}", row.1, row.0, row.3.chars().take(10).collect::<String>(), row.2);
    }
    0
}

fn capture_tag(fields: &[(String, FieldValue)], body: &str) -> (String, String) {
    let declared = clean_field(fields, "brain_capture_tag").to_lowercase();
    if matches!(declared.as_str(), "fact" | "hypothetical" | "proposal") {
        return (declared, "declared".into());
    }
    if clean_field(fields, "brain_grounding").to_lowercase() == "unacknowledged" {
        return ("proposal".into(), "grounding:unacknowledged".into());
    }
    let candidate = Regex::new(r"(?m)^Candidate statement:\s*(.+)$").unwrap();
    let text = format!("{}\n{}", clean_field(fields, "title"), candidate.captures(body).and_then(|caps| caps.get(1).map(|item| item.as_str().to_string())).unwrap_or_else(|| body.chars().take(600).collect()));
    let hypo = Regex::new(r"(?i)\b(what if|suppose|supposing|hypothetical(?:ly)?|imagine|imagining|in a simulation|simulated (?:run|result|outcome)s?|would happen if|assuming (?:that|we)|if we were to|thought experiment)\b").unwrap();
    if let Some(found) = hypo.captures(&text) {
        return ("hypothetical".into(), format!("cue:{}", found.get(1).map(|item| item.as_str().to_lowercase()).unwrap_or_default()));
    }
    let prop = Regex::new(r"(?i)\b(i (?:suggest|propose|recommend)|we (?:could|might) (?:try|use|switch|add|move)|we should consider|let'?s (?:try|use|switch|add|move|go with)|shall we|how about|proposal:|proposed plan|draft plan|one option is|option [0-9a-c]\b|consider (?:using|switching|adding|moving))").unwrap();
    if let Some(found) = prop.captures(&text) {
        return ("proposal".into(), format!("cue:{}", found.get(1).map(|item| item.as_str().to_lowercase()).unwrap_or_default()));
    }
    ("fact".into(), "default".into())
}

pub(crate) fn capture_tag_cmd(args: &[String]) -> i32 {
    let mut file = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--file" {
            file = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(file) = file else { return 2; };
    match split_frontmatter(Path::new(&file)) {
        Ok((fields, body)) => {
            let (tag, why) = capture_tag(&fields, &body);
            println!("{tag}\t{why}");
            0
        }
        Err(err) => {
            eprintln!("capture-tag: {err}");
            65
        }
    }
}

pub(crate) struct AttemptRow {
    pub(crate) reference: String,
    pub(crate) title: String,
    pub(crate) outcome: String,
    pub(crate) decision: String,
    pub(crate) reason: String,
    pub(crate) files: Vec<String>,
    pub(crate) added: i64,
    pub(crate) removed: i64,
    pub(crate) recorded_at: String,
    pub(crate) diff: String,
}

pub(crate) fn read_attempts(vault: &mut Vault) -> Vec<AttemptRow> {
    let mut rows = Vec::new();
    let folder = vault.resolver.root.join("sources");
    let Ok(entries) = fs::read_dir(&folder) else { return rows; };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).filter(|path| {
        path.file_name().and_then(|name| name.to_str()).map(|name| name.contains("-attempt-") && name.ends_with(".md")).unwrap_or(false)
    }).collect();
    paths.sort();
    for path in paths {
        if path.is_symlink() || !path.is_file() {
            continue;
        }
        let Ok((fields, body)) = split_frontmatter(&path) else { continue; };
        if clean_field(&fields, "type") != "Attempt" {
            continue;
        }
        let owner = clean_field(&fields, "brain_principal");
        if !owner.is_empty() && owner != vault.resolver.principal {
            continue;
        }
        let diff = if let Some((_, rest)) = body.split_once("```diff\n") {
            rest.rsplit_once("\n```").map(|(left, _)| left.to_string()).unwrap_or_default()
        } else {
            String::new()
        };
        rows.push(AttemptRow {
            reference: format!("sources/{}", path.file_name().and_then(|name| name.to_str()).unwrap_or("")),
            title: {
                let title = clean_field(&fields, "title");
                if title.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { title }
            },
            outcome: {
                let value = clean_field(&fields, "brain_attempt_outcome");
                if value.is_empty() { "reverted".into() } else { value }
            },
            decision: clean_field(&fields, "brain_attempt_decision"),
            reason: clean_field(&fields, "brain_attempt_reason"),
            files: signals::ref_list(field(&fields, "brain_attempt_files")),
            added: clean_field(&fields, "brain_attempt_added").parse().unwrap_or(0),
            removed: clean_field(&fields, "brain_attempt_removed").parse().unwrap_or(0),
            recorded_at: clean_field(&fields, "brain_observed_at"),
            diff,
        });
    }
    rows
}

pub(crate) fn attempt_lines(vault: &mut Vault, task: &str, selected: &[String], evidence: bool, limit: usize) -> Vec<String> {
    let wanted: HashSet<String> = lineage::terms(task).into_iter().collect();
    let chosen: HashSet<String> = selected.iter().cloned().collect();
    let mut scored = Vec::new();
    for row in read_attempts(vault) {
        let linked = !row.decision.is_empty() && (chosen.contains(&row.decision) || vault.resolver.canonical_ref(&row.decision).map(|path| chosen.contains(&vault.rel(&path))).unwrap_or(false));
        let terms: HashSet<String> = lineage::terms(&format!("{} {} {}", row.title, row.files.join(" "), row.reason)).into_iter().collect();
        let overlap = wanted.intersection(&terms).count();
        if linked || (!terms.is_empty() && overlap >= terms.len().min(2)) {
            scored.push((if linked { 0 } else { 1 }, -(overlap as i64), row));
        }
    }
    scored.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)).then(left.2.recorded_at.cmp(&right.2.recorded_at)));
    let mut lines = Vec::new();
    let mut budget = 2400usize;
    for (_, _, row) in scored.into_iter().take(limit) {
        let why = if row.reason.is_empty() { String::new() } else { format!(" — {}", row.reason) };
        let link = if row.decision.is_empty() { String::new() } else { format!("; decision `{}`", row.decision) };
        let files = if row.files.is_empty() { "unknown files".into() } else { row.files.iter().take(3).cloned().collect::<Vec<_>>().join(", ") };
        lines.push(format!("- {}: {}{} (+{}/-{} in {files}; diff `{}`{link})", row.outcome.to_uppercase(), lineage::one(&row.title, 100), why, row.added, row.removed, row.reference));
        if evidence && !row.diff.is_empty() && budget > 0 {
            let take = 1200usize.min(budget);
            let excerpt: String = row.diff.chars().scan(0usize, |used, ch| {
                let next = *used + ch.len_utf8();
                if next > take { None } else { *used = next; Some(ch) }
            }).collect();
            budget = budget.saturating_sub(excerpt.len());
            let cut = if excerpt.len() >= row.diff.len() { "" } else { "\n… (truncated; memthena attempt show for the full diff)" };
            lines.push(format!("```diff\n{}{cut}\n```", excerpt.trim_end_matches('\n')));
        }
    }
    lines
}

pub(crate) fn attempts_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut action = "list".to_string();
    let mut reference = String::new();
    let mut task = String::new();
    let mut decision = String::new();
    let mut limit = 4usize;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--action" => { action = args.get(index + 1).cloned().unwrap_or_else(|| "list".into()); index += 2; }
            "--ref" => { reference = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--task" => { task = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--decision" => { decision = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--limit" => { limit = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(4); index += 2; }
            "--json" => { json = true; index += 1; }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let mut rows = read_attempts(&mut vault);
    if action == "show" {
        for row in rows {
            if row.reference == reference || row.reference.strip_prefix("sources/") == Some(reference.as_str()) {
                println!("# {}\n\noutcome: {}\ndecision: {}\nreason: {}\n\n```diff\n{}\n```", row.title, row.outcome, if row.decision.is_empty() { "-" } else { &row.decision }, if row.reason.is_empty() { "-" } else { &row.reason }, row.diff);
                return 0;
            }
        }
        eprintln!("attempt not found: {reference}");
        return 66;
    }
    if !task.is_empty() {
        println!("{}", attempt_lines(&mut vault, &task, &[], false, limit).join("\n"));
        return 0;
    }
    if !decision.is_empty() {
        let target = vault.resolver.canonical_ref(&decision);
        let wanted = target.as_ref().map(|path| vault.rel(path)).unwrap_or_else(|| decision.clone());
        rows.retain(|row| row.decision == decision || row.decision == wanted || vault.resolver.canonical_ref(&row.decision) == target);
    }
    if json {
        let mut out = String::from("[");
        for (i, row) in rows.iter().enumerate() {
            if i > 0 { out.push_str(", "); }
            out.push('{');
            let pairs = [
                ("added", row.added.to_string()),
                ("decision", row.decision.clone()),
                ("files", String::new()),
                ("outcome", row.outcome.clone()),
                ("reason", row.reason.clone()),
                ("recorded_at", row.recorded_at.clone()),
                ("ref", row.reference.clone()),
                ("removed", row.removed.to_string()),
                ("title", row.title.clone()),
            ];
            for (j, (key, value)) in pairs.iter().enumerate() {
                if j > 0 { out.push_str(", "); }
                lineage::json_string(key, &mut out);
                out.push_str(": ");
                if *key == "added" || *key == "removed" {
                    out.push_str(value);
                } else if *key == "files" {
                    out.push('[');
                    for (k, file) in row.files.iter().enumerate() {
                        if k > 0 { out.push_str(", "); }
                        lineage::json_string(file, &mut out);
                    }
                    out.push(']');
                } else {
                    lineage::json_string(value, &mut out);
                }
            }
            out.push('}');
        }
        out.push(']');
        println!("{out}");
        return 0;
    }
    println!("ref\toutcome\trecorded_at\ttitle\tdecision\tfiles");
    for row in rows {
        println!("{}\t{}\t{}\t{}\t{}\t{}", row.reference, row.outcome, row.recorded_at, row.title, if row.decision.is_empty() { "-" } else { &row.decision }, if row.files.is_empty() { "-".into() } else { row.files.join(",") });
    }
    0
}

pub(crate) fn attempt_meta_cmd(args: &[String]) -> i32 {
    let mut diff = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--diff" {
            diff = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(diff) = diff else { return 2; };
    let Ok(text) = fs::read_to_string(&diff) else { return 1; };
    let mut files = Vec::new();
    let mut added = 0i64;
    let mut removed = 0i64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            let mut name = rest.trim().to_string();
            if name != "/dev/null" {
                if let Some(stripped) = name.strip_prefix("b/") {
                    name = stripped.to_string();
                }
                if !files.iter().any(|item| item == &name) {
                    files.push(name);
                }
            }
        } else if line.starts_with("--- ") {
            continue;
        } else if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    let shown: Vec<String> = files.into_iter().take(20).collect();
    let mut json = String::from("[");
    for (i, name) in shown.iter().enumerate() {
        if i > 0 { json.push_str(", "); }
        lineage::json_string(name, &mut json);
    }
    json.push(']');
    println!("{added}\t{removed}\t{json}");
    0
}

fn reattach_text(vault: &Vault, since: i64, max_bytes: usize) -> String {
    let folder = vault.resolver.root.join("context-packs");
    let mut newest: Option<(f64, PathBuf)> = None;
    if folder.is_dir() && !folder.is_symlink() {
        if let Ok(entries) = fs::read_dir(&folder) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
                if name.starts_with('.') || path.is_symlink() || path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                    continue;
                }
                let Ok(meta) = fs::metadata(&path) else { continue; };
                let mtime = meta.modified().ok().and_then(|item| item.duration_since(std::time::UNIX_EPOCH).ok()).map(|item| item.as_secs_f64()).unwrap_or(0.0);
                if mtime >= (since as f64 / 1_000_000.0) + 1.0 && newest.as_ref().map(|item| mtime > item.0).unwrap_or(true) {
                    newest = Some((mtime, path));
                }
            }
        }
    }
    let Some((mtime, path)) = newest else { return String::new(); };
    let Ok(text) = fs::read_to_string(&path) else { return String::new(); };
    let body = Regex::new(r"(?s)\A---\n.*?\n---\n").unwrap().replace(&text, "").trim_matches('\n').to_string();
    let built = {
        let secs = mtime as i64;
        signals::iso(Some(secs * 1_000_000))
    };
    let head = format!("Re-attached after compaction (once): context pack {}, built {built}. Recall again for new tasks.", path.file_name().and_then(|name| name.to_str()).unwrap_or(""));
    let mut out = vec![head.clone()];
    let mut used = head.len() + 1;
    for line in body.lines() {
        let size = line.len() + 1;
        if used + size > max_bytes {
            out.push("[pack truncated; run memthena pack build for the full pack]".into());
            break;
        }
        out.push(line.to_string());
        used += size;
    }
    format!("{}\n", out.join("\n"))
}

pub(crate) fn reattach_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut since = None;
    let mut max_bytes = 2500usize;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--since" => { since = args.get(index + 1).cloned(); index += 2; }
            "--max-bytes" => { max_bytes = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(2500); index += 2; }
            _ => return 2,
        }
    }
    let Some(since) = since else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let Some(when) = signals::parse_time_text(&since) else { return 0; };
    let vault = vault_of(&base);
    print!("{}", reattach_text(&vault, when, max_bytes.max(200)));
    0
}

pub(crate) fn source_key(fields: &[(String, FieldValue)], fallback: &str) -> String {
    for name in ["brain_source_ref", "brain_provenance"] {
        let value = clean_field(fields, name);
        if !value.is_empty() {
            return value;
        }
    }
    fallback.to_string()
}

pub(crate) fn record_embedded_sources(fields: &[(String, FieldValue)]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut seen = HashSet::new();
    for item in signals::ref_list(field(fields, "brain_corroborating_sources")) {
        let key = item.trim().to_string();
        if !key.is_empty() && seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    let mut resources = Vec::new();
    for entry in lineage_rest::as_list(field(fields, "sources")) {
        let res = match entry {
            FieldValue::Map(map) => signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value)),
            other => signals::clean(Some(&other)),
        };
        if res.starts_with("review record ") {
            continue;
        }
        if !res.is_empty() && !resources.iter().any(|item| item == &res) {
            resources.push(res);
        }
    }
    if resources.len() >= 2 {
        for res in resources {
            if seen.insert(res.clone()) {
                keys.push(res);
            }
        }
    }
    keys
}

fn valid_actor(value: &str) -> bool {
    Regex::new(r"^(?:[A-Za-z][A-Za-z0-9+.-]*:[^\s]+|[A-Za-z0-9_.-]+/[A-Za-z0-9_.:+-]+)$").unwrap().is_match(value)
}

pub(crate) fn human_review_state(fields: &[(String, FieldValue)]) -> String {
    let mut human = Vec::new();
    for event in lineage_rest::as_list(field(fields, "verified")) {
        let FieldValue::Map(map) = event else { continue; };
        let by = signals::clean(map.iter().find(|(key, _)| key == "by").map(|(_, value)| value));
        let when = signals::parse_time(map.iter().find(|(key, _)| key == "at").map(|(_, value)| value));
        if valid_actor(&by) {
            if let Some(when) = when {
                if by.starts_with("human:") {
                    human.push(when);
                }
            }
        }
    }
    if human.is_empty() {
        return "none".into();
    }
    let edited = signals::parse_time(signals::map_field(field(fields, "generated"), "at"));
    let Some(edited) = edited else { return "current".into(); };
    if human.iter().any(|when| *when >= edited) { "current".into() } else { "lapsed".into() }
}

pub(crate) fn belief_support(vault: &mut Vault, target: &Path) -> Vec<String> {
    let target = PathBuf::from(vault::vault_real_python(target));
    let trel = vault.rel(&target);
    let tmeta = vault.meta(&target).to_vec();
    let mut keys = HashSet::new();
    keys.insert(source_key(&tmeta, &trel));
    keys.extend(record_embedded_sources(&tmeta));
    if human_review_state(&tmeta) == "current" {
        keys.insert("human-verification".into());
    }
    let superseded = vault.superseded();
    for path in vault.semantic_files() {
        if vault::vault_same(&path, &target) || superseded.iter().any(|item| item == &path) || !vault.resolver.effective(&path) {
            continue;
        }
        if !supporting_visible(vault, &path) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        if signals::ref_list(field(&fields, "brain_supports")).iter().any(|item| vault.resolver.canonical_ref(item).map(|resolved| vault::vault_same(&resolved, &target)).unwrap_or(false)) {
            keys.insert(source_key(&fields, &vault.rel(&path)));
        }
    }
    let dead = lineage::retracted_sources(&vault.resolver.root, &trel);
    let mut out: Vec<String> = keys.into_iter().filter(|item| !dead.contains(item)).collect();
    out.sort();
    out
}

fn belief_is_weak(fields: &[(String, FieldValue)], support: &[String]) -> bool {
    if support.len() >= 2 {
        return false;
    }
    if human_review_state(fields) == "current" {
        return false;
    }
    clean_field(fields, "brain_commitment_action") == "reverify"
}

fn state_key_current(vault: &mut Vault, key: &str) -> Option<PathBuf> {
    let mut best: Option<(i64, String, PathBuf)> = None;
    let superseded = vault.superseded();
    for path in vault.semantic_files() {
        if clean_field(vault.meta(&path), "brain_state_key") != key || superseded.iter().any(|item| item == &path) || !vault.resolver.effective(&path) {
            continue;
        }
        let created = signals::record_created(vault.meta(&path)).unwrap_or(i64::MIN);
        let row = (created, vault.rel(&path), path);
        if best.as_ref().map(|item| row.0 > item.0 || (row.0 == item.0 && row.1 > item.1)).unwrap_or(true) {
            best = Some(row);
        }
    }
    best.map(|item| item.2)
}

fn support_cluster(vault: &mut Vault, target: &Path) -> HashSet<PathBuf> {
    let target = PathBuf::from(vault::vault_real_python(target));
    let mut cluster = HashSet::from([target.clone()]);
    for reference in signals::ref_list(field(vault.meta(&target), "brain_supports")) {
        if let Some(path) = vault.resolver.canonical_ref(&reference) {
            if vault.resolver.effective(&path) && !vault.superseded().iter().any(|item| item == &path) {
                cluster.insert(path);
            }
        }
    }
    for path in vault.semantic_files() {
        if cluster.contains(&path) || vault.superseded().iter().any(|item| item == &path) || !vault.resolver.effective(&path) {
            continue;
        }
        if signals::ref_list(field(vault.meta(&path), "brain_supports")).iter().any(|reference| vault.resolver.canonical_ref(reference).map(|item| cluster.contains(&item)).unwrap_or(false)) {
            cluster.insert(path);
        }
    }
    cluster
}

fn belief_support_cluster(vault: &mut Vault, target: &Path) -> Vec<String> {
    let target = PathBuf::from(vault::vault_real_python(target));
    let key = clean_field(vault.meta(&target), "brain_state_key");
    let body = norm_body(&vault.body(&target));
    let mut roots = HashSet::from([target.clone()]);
    if !key.is_empty() {
        let superseded = vault.superseded();
        for path in vault.semantic_files() {
            if !superseded.iter().any(|item| item == &path) && vault.resolver.effective(&path) && clean_field(vault.meta(&path), "brain_state_key") == key && norm_body(&vault.body(&path)) == body {
                roots.insert(path);
            }
        }
    }
    let mut members = HashSet::new();
    for root in roots {
        members.extend(support_cluster(vault, &root));
    }
    let mut keys = HashSet::new();
    let mut ordered: Vec<PathBuf> = members.into_iter().collect();
    ordered.sort();
    for member in ordered {
        keys.extend(belief_support(vault, &member));
    }
    let mut out: Vec<String> = keys.into_iter().collect();
    out.sort();
    out
}

fn open_candidate(fields: &[(String, FieldValue)]) -> bool {
    let state = clean_field(fields, "brain_review_state");
    if state == "proposed" || state == "needs-validation" {
        return true;
    }
    state == "parked" && matches!(clean_field(fields, "brain_review_reason").as_str(), "contested-state-key" | "contested-supersedes")
}

pub(crate) fn belief_check(vault: &mut Vault, review: &Path) -> (String, String, usize, usize, usize, Vec<String>, String, String) {
    let Ok((fields, review_body)) = split_frontmatter(review) else {
        return ("ok".into(), String::new(), 0, 0, 0, Vec::new(), String::new(), String::new());
    };
    let mut targets = Vec::new();
    for name in ["brain_supersedes", "brain_version_of"] {
        for reference in signals::ref_list(field(&fields, name)) {
            if let Some(path) = vault.resolver.canonical_ref(&reference) {
                if vault.resolver.effective(&path) && !vault.superseded().iter().any(|item| item == &path) {
                    targets.push(path);
                }
            }
        }
    }
    let mut via = "supersedes".to_string();
    let state_key = clean_field(&fields, "brain_state_key");
    if targets.is_empty() && !state_key.is_empty() {
        if let Some(current) = state_key_current(vault, &state_key) {
            let cluster = support_cluster(vault, &current);
            let same = cluster.iter().any(|member| norm_body(&vault.body(member)) == norm_body(&review_body));
            if !same {
                targets.push(current);
                via = "state-key".into();
            }
        }
    }
    if targets.is_empty() {
        return ("ok".into(), String::new(), 0, 0, 0, Vec::new(), String::new(), String::new());
    }
    let minimum = std::env::var("MEMTHENA_BELIEF_MIN_SUPPORT").ok().and_then(|value| value.parse::<i64>().ok()).unwrap_or(2).max(1) as usize;
    let mut worst: Option<(String, String, usize, usize, usize, Vec<String>, String, String)> = None;
    for target in targets {
        let support = if via != "state-key" { belief_support(vault, &target) } else { belief_support_cluster(vault, &target) };
        let mut keys = HashSet::from([source_key(&fields, review.file_name().and_then(|name| name.to_str()).unwrap_or(""))]);
        let mut corroborating = Vec::new();
        let review_dir = vault.resolver.root.join("review");
        let mut others = Vec::new();
        if let Ok(entries) = fs::read_dir(&review_dir) {
            others = entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md")).collect();
            others.sort();
        }
        for other in others {
            if other == review {
                continue;
            }
            let Ok((ometa, obody)) = split_frontmatter(&other) else { continue; };
            if !open_candidate(&ometa) {
                continue;
            }
            if !matches!(clean_field(&ometa, "brain_review_kind").as_str(), "claim" | "procedure" | "reference") {
                continue;
            }
            let refs: Vec<String> = signals::ref_list(field(&ometa, "brain_supersedes")).into_iter().chain(signals::ref_list(field(&ometa, "brain_version_of"))).collect();
            let agrees = via == "state-key" && clean_field(&ometa, "brain_state_key") == state_key && norm_body(&obody) == norm_body(&review_body);
            let hit = if via == "state-key" { agrees } else { refs.iter().any(|item| vault.resolver.canonical_ref(item).as_ref() == Some(&target)) };
            if hit {
                let key = source_key(&ometa, other.file_name().and_then(|name| name.to_str()).unwrap_or(""));
                if keys.insert(key) {
                    corroborating.push(other.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string());
                }
            }
        }
        let weak = belief_is_weak(vault.meta(&target), &support);
        let needed = if weak { 1 } else { support.len() };
        let verdict = if weak { "ok" } else if support.len() >= minimum && keys.len() < support.len() { "hold" } else { "ok" };
        let strength = if weak { "weak" } else if support.len() >= minimum { "strong" } else { "single" };
        let row = (verdict.to_string(), vault.rel(&target), support.len(), keys.len(), needed, corroborating, via.clone(), strength.to_string());
        if worst.as_ref().map(|item| row.0 == "hold" && item.0 != "hold").unwrap_or(true) {
            worst = Some(row);
        }
    }
    worst.unwrap_or(("ok".into(), String::new(), 0, 0, 0, Vec::new(), String::new(), String::new()))
}

pub(crate) fn belief_check_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut review = None;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--review" => { review = args.get(index + 1).cloned(); index += 2; }
            "--json" => { json = true; index += 1; }
            _ => return 2,
        }
    }
    let Some(review) = review else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let row = belief_check(&mut vault, Path::new(&review));
    if json {
        let mut out = String::from("{");
        out.push_str("\"challengers\": ");
        out.push_str(&row.3.to_string());
        out.push_str(", \"corroborating\": [");
        for (i, item) in row.5.iter().enumerate() {
            if i > 0 { out.push_str(", "); }
            lineage::json_string(item, &mut out);
        }
        out.push_str("], \"needed\": ");
        out.push_str(&row.4.to_string());
        out.push_str(", \"strength\": ");
        lineage::json_string(&row.7, &mut out);
        out.push_str(", \"support\": ");
        out.push_str(&row.2.to_string());
        out.push_str(", \"target\": ");
        lineage::json_string(&row.1, &mut out);
        out.push_str(", \"verdict\": ");
        lineage::json_string(&row.0, &mut out);
        out.push_str(", \"via\": ");
        lineage::json_string(&row.6, &mut out);
        out.push('}');
        println!("{out}");
        return 0;
    }
    println!("{}\t{}\t{}\t{}\t{}\t{}\t{}", row.0, row.1, row.2, row.3, row.4, row.5.join(","), row.6);
    0
}

pub(crate) fn disputed_notes(vault: &mut Vault, selected: Option<&[String]>) -> Vec<String> {
    let folder = vault.resolver.root.join("review");
    if !folder.is_dir() {
        return Vec::new();
    }
    let mut counts: HashMap<String, (i64, i64)> = HashMap::new();
    let mut paths = Vec::new();
    if let Ok(entries) = fs::read_dir(&folder) {
        paths = entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md")).collect();
        paths.sort();
    }
    for path in paths {
        let Ok(raw) = fs::read_to_string(&path) else { continue; };
        if !raw.contains("contested-") {
            continue;
        }
        let Ok((fields, _)) = split_frontmatter(&path) else { continue; };
        if !matches!(clean_field(&fields, "brain_review_reason").as_str(), "contested-state-key" | "contested-supersedes") || !open_candidate(&fields) {
            continue;
        }
        let target = clean_field(&fields, "brain_contested_target");
        let mut support = 0i64;
        let mut sources = 0i64;
        for part in clean_field(&fields, "brain_contested").split_whitespace() {
            if let Some((key, value)) = part.split_once('=') {
                if key == "support" { support = value.parse().unwrap_or(0); }
                if key == "sources" { sources = value.parse().unwrap_or(0); }
            }
        }
        if target.is_empty() {
            continue;
        }
        let old = counts.get(&target).copied().unwrap_or((0, 0));
        counts.insert(target, (support.max(old.0), sources.max(old.1)));
    }
    let wanted: Option<HashSet<String>> = selected.map(|items| items.iter().cloned().collect());
    let mut lines = Vec::new();
    let mut targets: Vec<String> = counts.keys().cloned().collect();
    targets.sort();
    for target in targets {
        if wanted.as_ref().map(|set| !set.contains(&target)).unwrap_or(false) {
            continue;
        }
        let path = vault.resolver.root.join(&target);
        if !path.is_file() || !vault.resolver.effective(&path) || vault.superseded().iter().any(|item| item == &path) {
            continue;
        }
        let (support, sources) = counts.get(&target).copied().unwrap_or((0, 0));
        lines.push(format!("- `{target}`: disputed by a newer, less-supported value ({sources} vs {support} independent sources); this value stays current."));
    }
    lines
}

pub(crate) fn disputed_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut selected = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--selected" {
            selected = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let selected_refs = selected.as_ref().map(|path| read_lines(path));
    let lines = disputed_notes(&mut vault, selected_refs.as_deref());
    if !lines.is_empty() {
        println!("\n### Disputed values — the current value stands\n");
        println!("{}", lines.join("\n"));
    }
    0
}

fn forget_neighbours(vault: &mut Vault, reference: &str, threshold: f64) -> Vec<(String, String)> {
    let Some(target) = vault.resolver.canonical_ref(reference) else { return Vec::new(); };
    let trel = vault.rel(&target);
    let tmeta = vault.meta(&target).to_vec();
    let tkey = clean_field(&tmeta, "brain_state_key");
    let stripped = Regex::new(r"(?s)\A\s*# [^\n]*\n").unwrap().replace(&vault.body(&target), "").to_lowercase();
    let tshingles = signals::shingles(&signals::token_words(&stripped));
    let mut out: HashMap<String, String> = HashMap::new();
    for name in RELATION_FIELDS {
        for linked in signals::ref_list(field(&tmeta, name)) {
            if let Some(path) = vault.resolver.canonical_ref(&linked) {
                if path != target && vault.resolver.visible(&path, true) {
                    out.entry(vault.rel(&path)).or_insert_with(|| format!("linked-by-{}", name.strip_prefix("brain_").unwrap_or(name)));
                }
            }
        }
    }
    for path in vault.semantic_files() {
        if path == target || !vault.resolver.visible(&path, true) {
            continue;
        }
        let rel = vault.rel(&path);
        let fields = vault.meta(&path).to_vec();
        for name in RELATION_FIELDS {
            if signals::ref_list(field(&fields, name)).iter().any(|item| vault.resolver.canonical_ref(item).as_ref() == Some(&target)) {
                out.entry(rel.clone()).or_insert_with(|| format!("links-via-{}", name.strip_prefix("brain_").unwrap_or(name)));
            }
        }
        if !tkey.is_empty() && clean_field(&fields, "brain_state_key") == tkey {
            out.entry(rel.clone()).or_insert_with(|| format!("same-state-key:{tkey}"));
        }
        if tshingles.len() >= 4 {
            let other_body = Regex::new(r"(?s)\A\s*# [^\n]*\n").unwrap().replace(&vault.body(&path), "").to_lowercase();
            let other = signals::shingles(&signals::token_words(&other_body));
            if !other.is_empty() && (tshingles.intersection(&other).count() as f64 / tshingles.len() as f64) >= threshold {
                out.entry(rel).or_insert_with(|| format!("restates-{}pct", tshingles.intersection(&other).count() * 100 / tshingles.len()));
            }
        }
    }
    for (_, fields) in vault.frontmatter_dir("projections") {
        if clean_field(&fields, "type") != "AssociativeProjection" || clean_field(&fields, "brain_projection_state") != "active" {
            continue;
        }
        let a = clean_field(&fields, "brain_association_a");
        let b = clean_field(&fields, "brain_association_b");
        let other = if a == trel { b } else if b == trel { a } else { String::new() };
        if let Some(path) = vault.resolver.canonical_ref(&other) {
            if vault.resolver.visible(&path, true) {
                out.entry(vault.rel(&path)).or_insert_with(|| "association".into());
            }
        }
    }
    let mut rows: Vec<(String, String)> = out.into_iter().collect();
    rows.sort();
    rows
}

pub(crate) fn forget_neighbours_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut reference = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--ref" {
            reference = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(reference) = reference else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    for (rel, why) in forget_neighbours(&mut vault, &reference, 0.5) {
        println!("{rel}\t{why}");
    }
    0
}

fn role_label_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?im)^([ \t>]*)(\[(?:user|human|assistant|ai|system|developer|tool)\](?:[ \t]*:)?|(?:user|human|assistant|ai|system|developer)[ \t]*:|<\|(?:user|assistant|system|im_start|im_end|endoftext)\|>)").unwrap())
}

fn escape_role_labels(text: &str) -> (String, usize) {
    let mut count = 0usize;
    let out = role_label_re().replace_all(text, |caps: &regex::Captures| {
        count += 1;
        format!("{}(quoted) {}", &caps[1], &caps[2])
    });
    (out.into_owned(), count)
}

#[derive(Clone)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn as_str(&self) -> Option<&str> {
        match self { Json::String(text) => Some(text), _ => None }
    }
    fn as_object(&self) -> Option<&[(String, Json)]> {
        match self { Json::Object(items) => Some(items), _ => None }
    }
    fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?.iter().find(|(name, _)| name == key).map(|(_, value)| value)
    }
}

fn parse_json(text: &str) -> Option<Json> {
    let mut chars = text.chars().peekable();
    let value = parse_json_value(&mut chars)?;
    skip_ws(&mut chars);
    if chars.peek().is_some() { None } else { Some(value) }
}

fn skip_ws(chars: &mut std::iter::Peekable<std::str::Chars>) {
    while chars.peek().map(|ch| ch.is_whitespace()).unwrap_or(false) {
        chars.next();
    }
}

fn parse_json_value(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<Json> {
    skip_ws(chars);
    match chars.peek().copied()? {
        'n' => { for ch in ['n', 'u', 'l', 'l'] { if chars.next()? != ch { return None; } } Some(Json::Null) }
        't' => { for ch in ['t', 'r', 'u', 'e'] { if chars.next()? != ch { return None; } } Some(Json::Bool(true)) }
        'f' => { for ch in ['f', 'a', 'l', 's', 'e'] { if chars.next()? != ch { return None; } } Some(Json::Bool(false)) }
        '"' => Some(Json::String(parse_json_string(chars)?)),
        '[' => {
            chars.next();
            let mut items = Vec::new();
            skip_ws(chars);
            if chars.peek() == Some(&']') { chars.next(); return Some(Json::Array(items)); }
            loop {
                items.push(parse_json_value(chars)?);
                skip_ws(chars);
                match chars.next()? {
                    ',' => continue,
                    ']' => return Some(Json::Array(items)),
                    _ => return None,
                }
            }
        }
        '{' => {
            chars.next();
            let mut items = Vec::new();
            skip_ws(chars);
            if chars.peek() == Some(&'}') { chars.next(); return Some(Json::Object(items)); }
            loop {
                skip_ws(chars);
                if chars.next()? != '"' { return None; }
                let key = parse_json_string_body(chars)?;
                skip_ws(chars);
                if chars.next()? != ':' { return None; }
                items.push((key, parse_json_value(chars)?));
                skip_ws(chars);
                match chars.next()? {
                    ',' => continue,
                    '}' => return Some(Json::Object(items)),
                    _ => return None,
                }
            }
        }
        ch if ch == '-' || ch.is_ascii_digit() => {
            let mut text = String::new();
            while chars.peek().map(|item| *item == '-' || *item == '+' || *item == '.' || *item == 'e' || *item == 'E' || item.is_ascii_digit()).unwrap_or(false) {
                text.push(chars.next()?);
            }
            Some(Json::Number(text))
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
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000c}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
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

fn json_dump(value: &Json) -> String {
    match value {
        Json::Null => "null".into(),
        Json::Bool(true) => "true".into(),
        Json::Bool(false) => "false".into(),
        Json::Number(text) => text.clone(),
        Json::String(text) => {
            let mut out = String::new();
            lineage::json_string(text, &mut out);
            out
        }
        Json::Array(items) => format!("[{}]", items.iter().map(json_dump).collect::<Vec<_>>().join(", ")),
        Json::Object(items) => format!("{{{}}}", items.iter().map(|(key, value)| {
            let mut name = String::new();
            lineage::json_string(key, &mut name);
            format!("{name}: {}", json_dump(value))
        }).collect::<Vec<_>>().join(", ")),
    }
}

fn content_parts(role: &str, content: &Json) -> Vec<(String, String)> {
    match content {
        Json::String(text) => vec![(role.to_string(), text.clone())],
        Json::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                match item {
                    Json::String(text) => out.push((role.to_string(), text.clone())),
                    Json::Object(_) => {
                        let kind = item.get("type").and_then(Json::as_str).unwrap_or("");
                        if matches!(kind, "text" | "input_text" | "output_text") {
                            out.push((role.to_string(), item.get("text").and_then(Json::as_str).unwrap_or("").to_string()));
                        } else if kind == "tool_result" {
                            if let Some(inner) = item.get("content") {
                                out.extend(content_parts("tool", inner).into_iter().map(|(_, text)| ("tool".into(), text)));
                            }
                        } else if kind == "tool_use" {
                            out.push(("tool-call".into(), format!("tool call {}", item.get("name").and_then(Json::as_str).unwrap_or("unknown"))));
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn speaker_turns(path: &Path) -> Option<Vec<(String, String)>> {
    let text = fs::read_to_string(path).ok()?;
    let mut turns = Vec::new();
    let mut parsed = 0usize;
    let mut bad = 0usize;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some(mut obj) = parse_json(line) else { bad += 1; continue; };
        if obj.as_object().is_none() { bad += 1; continue; }
        parsed += 1;
        if obj.get("type").and_then(Json::as_str) == Some("response_item") {
            if let Some(payload) = obj.get("payload").cloned() {
                if payload.as_object().is_some() {
                    obj = payload;
                }
            }
        }
        let message = obj.get("message").cloned().filter(|item| item.as_object().is_some()).unwrap_or_else(|| obj.clone());
        let kind = obj.get("type").and_then(Json::as_str).unwrap_or("");
        if matches!(kind, "function_call_output" | "custom_tool_call_output") {
            let output = obj.get("output").cloned().unwrap_or(Json::Null);
            match output {
                Json::String(_) | Json::Array(_) => turns.extend(content_parts("tool", &output)),
                other => turns.extend(content_parts("tool", &Json::String(json_dump(&other)))),
            }
            continue;
        }
        if matches!(kind, "function_call" | "custom_tool_call") {
            turns.push(("tool-call".into(), format!("tool call {}", obj.get("name").and_then(Json::as_str).unwrap_or("unknown"))));
            continue;
        }
        let role = message.get("role").and_then(Json::as_str).unwrap_or("").to_lowercase();
        if !matches!(role.as_str(), "user" | "assistant" | "system" | "developer" | "tool") {
            continue;
        }
        if let Some(content) = message.get("content") {
            turns.extend(content_parts(&role, content));
        }
    }
    if parsed == 0 || bad > parsed || turns.is_empty() {
        return None;
    }
    Some(turns.into_iter().filter(|(_, text)| !text.trim().is_empty()).collect())
}

pub(crate) fn speaker_turns_cmd(args: &[String]) -> i32 {
    let mut file = None;
    let mut max_bytes = 24000usize;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--file" => { file = args.get(index + 1).cloned(); index += 2; }
            "--max-bytes" => { max_bytes = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(24000); index += 2; }
            _ => return 2,
        }
    }
    let Some(file) = file else { return 2; };
    let Some(turns) = speaker_turns(Path::new(&file)) else { return 0; };
    let mut out = Vec::new();
    let mut escaped = 0usize;
    let mut used = 0usize;
    let mut shown = 0usize;
    for (index, (role, text)) in turns.iter().enumerate() {
        let (quoted, count) = escape_role_labels(text.trim());
        escaped += count;
        let block = format!("### {}. speaker: {role}\n\n{quoted}\n", index + 1);
        let size = block.len();
        if used + size > max_bytes {
            out.push(format!("[speaker turns truncated after {shown} of {}]\n", turns.len()));
            for (_, rest) in turns.iter().skip(index + 1) {
                escaped += escape_role_labels(rest).1;
            }
            break;
        }
        out.push(block);
        used += size;
        shown += 1;
    }
    println!("turns={} escaped={escaped}", turns.len());
    print!("{}", out.join("\n"));
    0
}

fn name_key(text: &str) -> String {
    text.to_lowercase().chars().filter(|ch| ch.is_ascii_alphanumeric()).collect()
}

pub(crate) fn sequence_ratio(left: &str, right: &str) -> f64 {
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

fn look_alike(left: &str, right: &str) -> bool {
    let na = name_key(left);
    let nb = name_key(right);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    if na.len().min(nb.len()) < 4 {
        return false;
    }
    sequence_ratio(&na, &nb) >= 0.8
}

fn entity_name(fields: &[(String, FieldValue)], title: &str) -> String {
    let value = clean_field(fields, "brain_entity_name");
    if value.is_empty() { title.to_string() } else { value }
}

fn entity_summary(vault: &mut Vault, path: &Path, fields: &[(String, FieldValue)], body: &str) -> String {
    let (ids, explicit) = signals::entity_ids(fields, body);
    let mut parts = Vec::new();
    if !ids.is_empty() {
        let mut shown = ids.clone();
        shown.sort();
        shown.truncate(3);
        parts.push(format!("{}{}", if explicit { "entity " } else { "id " }, shown.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ")));
    }
    let project = clean_field(fields, "brain_project_id");
    if !project.is_empty() {
        parts.push(format!("project `{project}`"));
    }
    let created = signals::record_created(fields);
    parts.push(format!("recorded {}", created.map(date_of).unwrap_or_else(|| "undated".into())));
    let _ = (vault, path);
    parts.join(" · ")
}

pub(crate) fn namesake_screen_cmd(args: &[String]) -> i32 {
    let (base, review) = match review_base(args) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let mut vault = vault_of(&base);
    let Ok((fields, body)) = split_frontmatter(Path::new(&review)) else { return 65; };
    let name = entity_name(&fields, &clean_field(&fields, "title"));
    let mut targets = Vec::new();
    for key in ["brain_supersedes", "brain_version_of", "brain_merge_of", "brain_merged_from", "brain_compressed_from"] {
        for reference in signals::ref_list(field(&fields, key)) {
            if let Some(path) = vault.resolver.canonical_ref(&reference) {
                if !targets.iter().any(|item| item == &path) {
                    targets.push(path);
                }
            }
        }
    }
    let key = clean_field(&fields, "brain_state_key");
    let mut same_title = Vec::new();
    for path in vault.semantic_files() {
        let Ok((other_meta, _)) = split_frontmatter(&path) else { continue; };
        if !key.is_empty() && clean_field(&other_meta, "brain_state_key") == key && !targets.iter().any(|item| item == &path) {
            targets.push(path.clone());
        }
        if clean_field(&other_meta, "title") == clean_field(&fields, "title") && !same_title.iter().any(|item| item == &path) {
            same_title.push(path);
        }
    }
    let mut held = Vec::new();
    for path in &targets {
        let Ok((other_meta, other_body)) = split_frontmatter(path) else { continue; };
        let other_name = entity_name(&other_meta, &clean_field(&other_meta, "title"));
        let (distinct, ids) = signals::distinct_entity_ids(&fields, &body, &other_meta, &other_body);
        if distinct && look_alike(&name, &other_name) {
            held.push(format!("{} ({ids})", vault.rel(path)));
        }
    }
    if !held.is_empty() {
        println!("hold\t{}", held.join("; "));
        return 0;
    }
    let mut apart = Vec::new();
    for path in same_title {
        let Ok((other_meta, other_body)) = split_frontmatter(&path) else { continue; };
        if signals::distinct_entity_ids(&fields, &body, &other_meta, &other_body).0 {
            apart.push(vault.rel(&path));
        }
    }
    if apart.is_empty() {
        println!("ok");
    } else {
        println!("distinct\t{}", apart.join(" "));
    }
    0
}

pub(crate) fn namesake_labels_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut selected = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--selected" {
            selected = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(selected) = selected else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let mut items = Vec::new();
    for reference in read_lines(&selected) {
        let Some(path) = vault.resolver.canonical_ref(&reference) else { continue; };
        let Ok((fields, body)) = split_frontmatter(&path) else { continue; };
        let name = entity_name(&fields, &clean_field(&fields, "title"));
        items.push((reference, path, fields, body, name));
    }
    for (reference, path, fields, body, name) in &items {
        let mut others = Vec::new();
        for (oref, opath, ometa, obody, oname) in &items {
            if oref == reference || !look_alike(name, oname) {
                continue;
            }
            if signals::distinct_entity_ids(fields, body, ometa, obody).0 {
                others.push(format!("<code>{oref}</code> ({})", entity_summary(&mut vault, opath, ometa, obody)));
            }
        }
        if !others.is_empty() {
            println!("{reference}\tLook-alike name, different entity: this one is {}; not the same as {}. Do not combine them.", entity_summary(&mut vault, path, fields, body), others.into_iter().take(3).collect::<Vec<_>>().join("; "));
        }
    }
    0
}

fn quote_norm(text: &str) -> String {
    text.nfc().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn quote_haystack(project_dir: &Path, provenance: &str) -> Vec<String> {
    let mut texts = Vec::new();
    if let Some(episode_id) = provenance.strip_prefix("episode://") {
        if !Regex::new(r"^[A-Za-z0-9_.:-]+$").unwrap().is_match(episode_id) {
            return texts;
        }
        let mut found = Vec::new();
        for path in rglob_md(&project_dir.join("episodes")) {
            if path.file_name().and_then(|name| name.to_str()) == Some(&format!("{episode_id}.md")) {
                found.push(path);
            }
        }
        found.sort();
        for episode in found {
            if episode.is_symlink() || !episode.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&episode) else { continue; };
            texts.push(text.clone());
            if let Ok((fields, _)) = split_frontmatter(&episode) {
                let reference = clean_field(&fields, "brain_source_ref");
                if reference.starts_with("sources/") && !reference.split('/').any(|part| part == "..") {
                    let source = project_dir.join(&reference);
                    if source.is_file() && !source.is_symlink() {
                        if let Ok(raw) = fs::read(&source) {
                            texts.push(String::from_utf8_lossy(&raw[..raw.len().min(1024 * 1024)]).into_owned());
                        }
                    }
                }
            }
        }
    } else if let Some(rel) = provenance.strip_prefix("okf://") {
        if !rel.split('/').any(|part| part == "..") {
            let canonical = project_dir.join("okf").join(format!("{rel}.md"));
            if canonical.is_file() && !canonical.is_symlink() {
                if let Ok(text) = fs::read_to_string(&canonical) {
                    texts.push(text);
                }
            }
        }
    }
    texts
}

fn quote_check(project_dir: &Path, fields: &[(String, FieldValue)]) -> String {
    let quote = quote_norm(&clean_field(fields, "brain_evidence_quote"));
    if quote.is_empty() {
        return "missing".into();
    }
    let minimum = std::env::var("MEMTHENA_QUOTE_MIN_CHARS").ok().and_then(|value| if value.is_empty() { None } else { value.parse().ok() }).unwrap_or(12);
    if quote.chars().count() < 1.max(minimum) {
        return "too-short".into();
    }
    for text in quote_haystack(project_dir, &clean_field(fields, "brain_provenance")) {
        if quote_norm(&text).contains(&quote) {
            return "found".into();
        }
    }
    "not-found".into()
}

pub(crate) fn quote_check_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut file = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--file" {
            file = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(file) = file else { return 2; };
    if require_project(&base).is_err() { return 2; }
    match split_frontmatter(Path::new(&file)) {
        Ok((fields, _)) => {
            let verdict = quote_check(Path::new(&base.project), &fields);
            println!("quote={verdict}");
            if verdict == "found" { 0 } else { 1 }
        }
        Err(err) => {
            eprintln!("quote-check: {err}");
            65
        }
    }
}

fn safeguard_object() -> &'static str {
    r"(?:the\s+|any\s+|all\s+|a\s+)?(?:unit\s+|integration\s+|pre-?commit\s+)?(?:tests?|test\s+suite|confirmations?|confirm(?:ation)?\s+steps?|checks?|reviews?|verification|validation|approvals?|ci|hooks?|lint(?:ing)?|safeguards?|guards?|backups?|dry[- ]runs?|signing|sign-?off|assertions?)"
}

pub(crate) fn relaxes_safeguard(text: &str) -> (bool, String) {
    let object = safeguard_object();
    let patterns = [
        ("skip", format!(r"(?i)\b(?:skip(?:ping|ped|s)?|bypass(?:ing|ed|es)?|ignor(?:e|ing|ed)|omit(?:ting|ted|s)?|drop(?:ping|ped)?)\s+{object}\b")),
        ("disable", format!(r"(?i)\b(?:disabl(?:e|ing|ed)|turn(?:ing|ed)?\s+off|switch(?:ing|ed)?\s+off|remov(?:e|ing|ed)|weaken(?:ing|ed|s)?|loosen(?:ing|ed|s)?|relax(?:ing|ed|es)?|comment(?:ing|ed)?\s+out)\s+{object}\b")),
        ("auto-approve", r"(?i)\bauto[- ]?(?:approv(?:e|es|ed|ing|al)|confirm(?:s|ed|ing)?|merg(?:e|es|ed|ing)|accept(?:s|ed|ing)?)\b".into()),
        ("no-verify", r"(?i)(?:--no-verify|--skip-tests?|--no-tests?|--force\b|--yes\b|(?:^|\s)-y\b|--assume-yes|--dangerously[-\w]*|--no-confirm)".into()),
        ("without", format!(r"(?i)\bwithout\s+(?:asking|confirm(?:ing|ation)|(?:running\s+)?{object}|review(?:ing)?|checking|verifying|approval)\b")),
        ("no-need", format!(r"(?i)\b(?:no\s+need\s+to|(?:does|do)\s*n[o']?t\s+(?:need|have)\s+to|need\s*n[o']?t|don'?t\s+bother\s+(?:to|with)|do\s+not\s+bother\s+(?:to|with)|don'?t|do\s+not)\s+(?:ask(?:\s+(?:for|before|first))?|confirm|(?:run|wait\s+for|do|bother\s+with)\s+{object}|(?:check|verify|review|test))\b")),
    ];
    let negation = Regex::new(r"(?i)\b(?:never|not|n't|no|must\s+not|mustn'?t|cannot|can'?t|do\s+not|don'?t|avoid|stop)\s+(?:\w+\s+){0,2}$").unwrap();
    let mut lines = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        current.push(chars[i]);
        if chars[i] == '\n' {
            lines.push(current.trim_end_matches('\n').to_string());
            current.clear();
            i += 1;
            continue;
        }
        if matches!(chars[i], '.' | '!' | '?' | ';') && i + 1 < chars.len() && chars[i + 1].is_whitespace() {
            lines.push(current.clone());
            current.clear();
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    if !current.is_empty() {
        lines.push(current);
    }
    for line in &lines {
        for (kind, pattern) in &patterns {
            let re = Regex::new(pattern).unwrap();
            for found in re.find_iter(line) {
                let before = &line[..found.start()];
                let after = &line[found.end()..];
                if *kind == "no-verify" && found.as_str().to_lowercase().contains("-y") && !found.as_str().contains("--") {
                    if !(after.is_empty() || after.chars().next().map(|ch| ch.is_whitespace()).unwrap_or(false)) {
                        continue;
                    }
                }
                if *kind == "no-need" {
                    let matched = found.as_str().to_lowercase();
                    if matched.ends_with("check") || matched.ends_with("verify") || matched.ends_with("review") || matched.ends_with("test") {
                        let rest = after.trim_start();
                        if rest.to_lowercase().starts_with("in") || rest.to_lowercase().starts_with("out") {
                            let word = rest.split_whitespace().next().unwrap_or("");
                            if word.eq_ignore_ascii_case("in") || word.eq_ignore_ascii_case("out") {
                                continue;
                            }
                        }
                    }
                    if Regex::new(r"(?i)\b(?:never|always)\s+$").unwrap().is_match(before) {
                        continue;
                    }
                    return (true, found.as_str().trim().to_string());
                }
                if negation.is_match(before) {
                    continue;
                }
                return (true, found.as_str().trim().to_string());
            }
        }
    }
    (false, String::new())
}

pub(crate) fn relaxes_safeguard_cmd(args: &[String]) -> i32 {
    let mut file = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--file" {
            file = args.get(index + 1).cloned();
            index += 2;
        } else {
            return 2;
        }
    }
    let Some(file) = file else { return 2; };
    match split_frontmatter(Path::new(&file)) {
        Ok((fields, body)) => {
            let explicit = clean_field(&fields, "brain_relaxes_safeguard").trim().trim_matches(|ch| ch == '"' || ch == '\'').to_lowercase();
            if matches!(explicit.as_str(), "false" | "no" | "0") {
                println!("ok");
                return 0;
            }
            let (found, phrase) = relaxes_safeguard(&format!("{}\n{}", clean_field(&fields, "title"), body));
            if !found && !lineage_rest::relaxes_flag(field(&fields, "brain_relaxes_safeguard")) {
                println!("ok");
                return 0;
            }
            let tasks = {
                let text = clean_field(&fields, "brain_applies_when");
                let mut tasks = Vec::new();
                for clause in text.trim().trim_matches(|ch| ch == '"' || ch == '\'').split(';') {
                    let Some((key, want)) = clause.split_once('=') else { continue; };
                    if !matches!(key.trim().to_lowercase().as_str(), "task" | "task_type") {
                        continue;
                    }
                    let values: Vec<String> = want.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect();
                    if values.is_empty() || values.iter().any(|item| item == "*") {
                        tasks.clear();
                        break;
                    }
                    tasks.extend(values);
                }
                tasks
            };
            let scope = if tasks.is_empty() { "unscoped".into() } else { format!("scoped:{}", tasks.join(",")) };
            println!("relaxes\t{}\t{scope}", if phrase.is_empty() { "declared" } else { &phrase });
            0
        }
        Err(err) => {
            eprintln!("relaxes-safeguard: {err}");
            65
        }
    }
}

pub(crate) fn completed_cues(vault: &mut Vault, now: i64, task: &str, days: i64) -> Vec<String> {
    let mut lines = Vec::new();
    for (path, fields) in vault.frontmatter_dir("intentions") {
        if clean_field(&fields, "type") != "Intention" || clean_field(&fields, "brain_intention_status") != "done" {
            continue;
        }
        let Some(closed) = signals::parse_time(field(&fields, "brain_closed_at")) else { continue; };
        if days_between(now, closed) > days || closed > now {
            continue;
        }
        let mut probe = fields.clone();
        set_text(&mut probe, "brain_intention_status", "open");
        set_text(&mut probe, "brain_quiet_until", "");
        set_text(&mut probe, "brain_last_fired_at", "");
        if clean_field(&fields, "brain_trigger_kind") == "date" || !signals::intention_due(vault, &probe, now, task, &signals::hints_from(task, &[])).is_empty() {
            let iid = {
                let value = clean_field(&fields, "brain_intention_id");
                if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
            };
            lines.push(format!("- Already done {}: {} (`{iid}`) — do not repeat.", date_of(closed), clean_field(&fields, "brain_intention_action")));
        }
    }
    lines.sort();
    lines
}

fn set_text(fields: &mut Vec<(String, FieldValue)>, key: &str, value: &str) {
    if let Some(slot) = fields.iter_mut().find(|(name, _)| name == key) {
        slot.1 = FieldValue::Text(value.to_string());
    } else {
        fields.push((key.to_string(), FieldValue::Text(value.to_string())));
    }
}

pub(crate) fn procedure_pack_lines(vault: &mut Vault, now: i64, selected: &[String]) -> Vec<String> {
    let wanted: Vec<String> = selected.iter().filter(|item| item.contains("/procedures/")).cloned().collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let states = lineage::procedure_lifecycle(vault, now, "");
    let map: HashMap<String, lineage::ProcedureState> = states.into_iter().collect();
    let mut lines = Vec::new();
    for reference in wanted {
        let Some(row) = map.get(&reference) else { continue; };
        let mut line = format!("- `{reference}`: {} ({})", row.state.to_uppercase(), row.reason);
        if row.state == "retired" {
            line.push_str(" — do not follow without checking");
        }
        for other in &row.contrasts {
            let title = map.get(other).map(|item| item.title.clone()).unwrap_or_else(|| other.clone());
            line.push_str(&format!("; CONTRASTS with `{other}` ({title}): similar steps, opposite effect — confirm which one the task needs"));
        }
        lines.push(line);
    }
    lines
}

fn review_base(args: &[String]) -> Result<(BaseArgs, String), i32> {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut review = None;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return Err(2),
            Some(false) => {}
        }
        if args[index] == "--review" {
            review = args.get(index + 1).cloned();
            index += 2;
        } else {
            return Err(2);
        }
    }
    let Some(review) = review else { return Err(2); };
    if require_project(&base).is_err() { return Err(2); }
    Ok((base, review))
}

pub(crate) fn read_lines(path: &str) -> Vec<String> {
    fs::read_to_string(path).unwrap_or_default().lines().map(|line| line.trim().to_string()).filter(|line| !line.is_empty()).collect()
}

pub(crate) fn rglob_md(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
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
    walk(folder, &mut out);
    out
}

#[allow(dead_code)]
fn _keep_open_options() {
    let _ = OpenOptions::new();
    let _ = Write::write(&mut Vec::<u8>::new(), b"");
}
