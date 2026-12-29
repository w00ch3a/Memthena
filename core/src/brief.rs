//! Size-capped project brief, including the lineage helpers it needs.

use crate::facts;
use crate::frontmatter::{self, FieldValue};
use crate::signals::{
    self, iso, json_string, lead_sentences, lifecycle_notices, map_field, notice_line, now_from, one_line, parse_time,
    parse_time_text, record_created, ref_list, verification_times, Notice, Vault,
};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

const DAY_MICROS: i64 = 86_400 * 1_000_000;
const HANDOVER_LIMIT: usize = 8;

pub fn run(args: &[String]) -> i32 {
    let mut project = None;
    let mut principal = String::new();
    let mut now_text = String::new();
    let mut project_id = None;
    let mut max_bytes = 4000i64;
    let mut recent_days = 14i64;
    let mut json = false;
    let mut no_compact = false;
    let mut since = String::new();
    let mut session = String::new();
    let mut applies_context: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => {
                print!("usage: memory_signals.py brief [-h] --project-dir PROJECT_DIR\n                      [--principal PRINCIPAL] [--now NOW] --project-id PROJECT_ID\n                      [--max-bytes MAX_BYTES] [--recent-days RECENT_DAYS] [--json]\n                      [--no-compact] [--since SINCE] [--session SESSION]\n                      [--applies-context APPLIES_CONTEXT]\n");
                return 0;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--no-compact" => {
                no_compact = true;
                index += 1;
            }
            "--project-dir" | "--principal" | "--now" | "--project-id" | "--max-bytes" | "--recent-days" | "--since" | "--session" | "--applies-context" => {
                let Some(value) = args.get(index + 1) else {
                    return 2;
                };
                match arg {
                    "--project-dir" => project = Some(value.clone()),
                    "--principal" => principal = value.clone(),
                    "--now" => now_text = value.clone(),
                    "--project-id" => project_id = Some(value.clone()),
                    "--max-bytes" => {
                        let Ok(parsed) = value.parse::<i64>() else { return 2; };
                        max_bytes = parsed;
                    }
                    "--recent-days" => {
                        let Ok(parsed) = value.parse::<i64>() else { return 2; };
                        recent_days = parsed;
                    }
                    "--since" => since = value.clone(),
                    "--session" => session = value.clone(),
                    "--applies-context" => applies_context = Some(value.clone()),
                    _ => {}
                }
                index += 2;
            }
            other => {
                if let Some(value) = other.strip_prefix("--project-dir=") {
                    project = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--principal=") {
                    principal = value.to_string();
                } else if let Some(value) = other.strip_prefix("--now=") {
                    now_text = value.to_string();
                } else if let Some(value) = other.strip_prefix("--project-id=") {
                    project_id = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--max-bytes=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    max_bytes = parsed;
                } else if let Some(value) = other.strip_prefix("--recent-days=") {
                    let Ok(parsed) = value.parse::<i64>() else { return 2; };
                    recent_days = parsed;
                } else if let Some(value) = other.strip_prefix("--since=") {
                    since = value.to_string();
                } else if let Some(value) = other.strip_prefix("--session=") {
                    session = value.to_string();
                } else if let Some(value) = other.strip_prefix("--applies-context=") {
                    applies_context = Some(value.to_string());
                } else {
                    return 2;
                }
                index += 1;
            }
        }
    }
    let Some(project) = project else { return 2; };
    let Some(project_id) = project_id else { return 2; };
    let now = match now_from(&now_text) {
        Ok(now) => now,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let max_bytes = max_bytes.max(256) as usize;
    let mut vault = Vault::new(&project, &principal);
    let applies = applies_context.as_ref().map(|value| parse_applies_context(value));
    let mut payload = brief_payload(&mut vault, now, recent_days, applies.as_ref());
    payload.working = open_working(&vault.resolver.root, &session)
        .into_iter()
        .take(6)
        .map(|item| format!("- [{}] {} ({})", item_get(&item, "kind"), item_get(&item, "text"), item_get(&item, "item_id")))
        .collect();
    payload.handover = None;
    payload.others = Vec::new();
    if !since.is_empty() {
        if let Some(since_at) = parse_time_text(&since) {
            payload.handover = Some((since_at, handover_changes(&mut vault, since_at, now, HANDOVER_LIMIT)));
        }
    }
    payload.others = handover_collisions(&mut vault, &session, 6);
    let forgotten = forgotten_report(&mut vault, now, 30, 0);
    if forgotten.0 != 0 || forgotten.1 != 0 {
        payload.forgotten = Some(forgotten);
    }
    let (mut text, mut omitted) = render_brief(&project_id, &payload, max_bytes, recent_days, now);
    let mut compacted = false;
    if omitted != 0 && !no_compact {
        let mut compact = payload.clone();
        compact.compacted = true;
        for item in &mut compact.durable {
            item.summary.clear();
        }
        for item in &mut compact.notices {
            item.text = one_line(&item.text).chars().take(80).collect();
        }
        for item in &mut compact.retractions {
            item.reason.clear();
        }
        let (text2, omitted2) = render_brief(&project_id, &compact, max_bytes, recent_days, now);
        if omitted2 < omitted {
            text = text2;
            omitted = omitted2;
            compacted = true;
        }
    }
    if json {
        let mut out = String::from("{\"status\":\"ok\",\"derived\":true,\"project_id\":");
        json_string(&project_id, &mut out);
        out.push_str(&format!(
            ",\"max_bytes\":{max_bytes},\"bytes\":{},\"omitted\":{omitted},\"durable_count\":{},\"recent_count\":{},\"stale_omitted\":{},\"scope_hidden\":{},\"compacted\":{},\"brief\":",
            text.len(),
            payload.durable.len(),
            payload.recent.len() + payload.retractions.len(),
            payload.stale_omitted,
            payload.scope_hidden,
            if compacted { "true" } else { "false" }
        ));
        json_string(&text, &mut out);
        out.push('}');
        println!("{out}");
    } else {
        print!("{text}");
    }
    0
}

#[derive(Clone)]
struct Durable {
    reference: String,
    title: String,
    summary: String,
    trust: String,
    state_key: String,
}

#[derive(Clone)]
struct Recent {
    reference: String,
    title: String,
    changed_at: String,
}

#[derive(Clone)]
struct Retraction {
    reference: String,
    changed_at: String,
    title: String,
    reason: String,
}

#[derive(Clone)]
struct Payload {
    durable: Vec<Durable>,
    recent: Vec<Recent>,
    retractions: Vec<Retraction>,
    stale_omitted: usize,
    due_intentions: Vec<String>,
    notices: Vec<Notice>,
    scope_hidden: usize,
    working: Vec<String>,
    handover: Option<(i64, Vec<String>)>,
    others: Vec<String>,
    forgotten: Option<(usize, usize)>,
    compacted: bool,
}

fn brief_payload(vault: &mut Vault, now: i64, recent_days: i64, applies: Option<&HashMap<String, String>>) -> Payload {
    let mut durable = Vec::new();
    let mut recent = Vec::new();
    let mut stale = 0usize;
    let mut scope_hidden = 0usize;
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, false) {
            continue;
        }
        let metadata = vault.meta(&path).to_vec();
        if let Some(context) = applies {
            if !applies_when_ok(Vault::field(&metadata, "brain_applies_when"), Some(context), Vault::field(&metadata, "brain_relaxes_safeguard")) {
                scope_hidden += 1;
                continue;
            }
        }
        let freshness = freshness_on(&metadata, now);
        if freshness == "stale" || freshness == "invalid" || freshness == "malformed" {
            stale += 1;
            continue;
        }
        let rel = vault.rel(&path);
        let entry = Durable {
            reference: rel,
            title: vault.title(&path),
            summary: lead_sentences(&vault.body(&path), 180),
            trust: trust_tier(&metadata),
            state_key: signals::clean(Vault::field(&metadata, "brain_state_key")),
        };
        durable.push(entry.clone());
        let mut times = Vec::new();
        if let Some(created) = record_created(&metadata) {
            times.push(created);
        }
        times.extend(verification_times(&metadata));
        if let Some(changed) = times.into_iter().max() {
            if changed <= now && days_between(now, changed) < recent_days {
                recent.push(Recent { reference: entry.reference.clone(), title: entry.title.clone(), changed_at: iso(Some(changed)) });
            }
        }
    }
    let mut retractions = Vec::new();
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
        paths.sort();
        for path in paths {
            let Ok(raw) = fs::read(&path) else { continue; };
            let Ok(doc) = frontmatter::parse_bytes(&raw) else { continue; };
            let mut fields = doc.fields;
            signals::normalize_yaml_timestamps(&raw, &mut fields);
            let generated = Vault::field(&fields, "generated");
            let when = parse_time(map_field(generated, "at"));
            if let Some(when) = when {
                if when <= now && days_between(now, when) < recent_days {
                    let reference = signals::clean(Vault::field(&fields, "brain_retracts"));
                    let target = if reference.is_empty() { None } else { vault.resolver.canonical_ref(&reference) };
                    let visible = target.as_ref().map(|item| vault.resolver.visible(item, true)).unwrap_or(false);
                    retractions.push(Retraction {
                        reference,
                        changed_at: iso(Some(when)),
                        title: if visible { vault.title(target.as_ref().unwrap()) } else { String::new() },
                        reason: if visible { one_line(&lead_sentences(&doc.body, 160)) } else { String::new() },
                    });
                }
            }
        }
    }
    durable.sort_by(|left, right| {
        trust_order(&left.trust)
            .cmp(&trust_order(&right.trust))
            .then((if left.state_key.is_empty() { 1 } else { 0 }).cmp(&(if right.state_key.is_empty() { 1 } else { 0 })))
            .then(left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then(left.reference.cmp(&right.reference))
    });
    recent.sort_by(|left, right| right.changed_at.cmp(&left.changed_at).then(right.reference.cmp(&left.reference)));
    retractions.sort_by(|left, right| right.changed_at.cmp(&left.changed_at).then(right.reference.cmp(&left.reference)));
    let mut due = Vec::new();
    for (_, metadata) in vault.frontmatter_dir("intentions") {
        if signals::clean(Vault::field(&metadata, "type")) != "Intention" {
            continue;
        }
        let status = {
            let value = signals::clean(Vault::field(&metadata, "brain_intention_status"));
            if value.is_empty() { "open".to_string() } else { value }
        };
        if status != "open" {
            continue;
        }
        let scoped = ref_list(Vault::field(&metadata, "brain_principal"));
        if !scoped.is_empty() && !scoped.iter().any(|item| item == &vault.principal) {
            continue;
        }
        if signals::clean(Vault::field(&metadata, "brain_trigger_kind")) == "date" && !signals::intention_due(vault, &metadata, now, "", &[]).is_empty() {
            let action = signals::clean(Vault::field(&metadata, "brain_intention_action"));
            due.push(if action.is_empty() { signals::clean(Vault::field(&metadata, "title")) } else { action });
        }
    }
    due.sort();
    let notices = lifecycle_notices(vault, now, "", 6);
    let noticed: HashSet<String> = notices.iter().filter(|item| item.kind == "correction").map(|item| item.reference.clone()).collect();
    durable.retain(|item| !noticed.contains(&item.reference));
    Payload {
        durable,
        recent,
        retractions,
        stale_omitted: stale,
        due_intentions: due,
        notices,
        scope_hidden,
        working: Vec::new(),
        handover: None,
        others: Vec::new(),
        forgotten: None,
        compacted: false,
    }
}

fn render_brief(project_id: &str, payload: &Payload, max_bytes: usize, recent_days: i64, now: i64) -> (String, usize) {
    let header = [
        format!("MEMTHENA PROJECT BRIEF ({project_id}, derived {}, cap {max_bytes} bytes)", date_of(now)),
        "Approved memory only; current source, user direction and live proof outrank it, except where memory records a later correction or retraction of that same source. Search or build a pack before relying on details.".to_string(),
    ];
    let mut lines: Vec<String> = header.to_vec();
    let mut used = utf8_len(&lines.join("\n")) + 1;
    let mut omitted = 0usize;
    let add = |line: &str, lines: &mut Vec<String>, used: &mut usize| -> bool {
        let size = utf8_len(line) + 1;
        if *used + size > max_bytes {
            return false;
        }
        lines.push(line.to_string());
        *used += size;
        true
    };
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    if !payload.due_intentions.is_empty() {
        sections.push(("Due intentions:".into(), payload.due_intentions.iter().map(|item| format!("- {item}")).collect()));
    }
    if let Some((since, changes)) = &payload.handover {
        let items = if changes.is_empty() { vec!["- no approved changes".into()] } else { changes.clone() };
        sections.push((format!("Since your last session ({}):", date_of(*since)), items));
    }
    if !payload.others.is_empty() {
        sections.push(("Other agents' open work here:".into(), payload.others.clone()));
    }
    if !payload.working.is_empty() {
        sections.push(("Open working items (short-horizon, not durable):".into(), payload.working.clone()));
    }
    if !payload.notices.is_empty() {
        sections.push((
            "Corrections and retractions (newer than the documents they correct; a local copy of a corrected or retracted document is the outdated version):".into(),
            payload.notices.iter().map(|item| format!("- {}", notice_line(item))).collect(),
        ));
    }
    let durable_lines: Vec<String> = if payload.durable.is_empty() {
        vec!["- none approved yet".into()]
    } else {
        payload
            .durable
            .iter()
            .map(|item| {
                if item.summary.is_empty() {
                    format!("- {} [{}; {}]", item.title, item.trust, item.reference)
                } else {
                    format!("- {}: {} [{}; {}]", item.title, item.summary, item.trust, item.reference)
                }
            })
            .collect()
    };
    sections.push(("Durable facts:".into(), durable_lines));
    let mut changes: Vec<String> = payload.recent.iter().map(|item| format!("- {} {} ({})", &item.changed_at[..item.changed_at.len().min(10)], item.title, item.reference)).collect();
    for item in &payload.retractions {
        let label = if item.title.is_empty() { item.reference.clone() } else { format!("{} ({})", item.title, item.reference) };
        let mut line = format!("- {} retracted {label}", &item.changed_at[..item.changed_at.len().min(10)]);
        if !item.reason.is_empty() {
            line.push_str(&format!(": {}", item.reason));
        }
        changes.push(line);
    }
    if changes.is_empty() {
        changes.push("- none".into());
    }
    sections.push((format!("Recent changes (last {recent_days} days):"), changes));
    let durable_cap = used + ((max_bytes - used) * 6 / 10);
    for (heading, items) in sections {
        if !add(&heading, &mut lines, &mut used) {
            omitted += items.len();
            continue;
        }
        for (index, item) in items.iter().enumerate() {
            let limit_reached = heading == "Durable facts:" && used + utf8_len(item) + 1 > durable_cap;
            if limit_reached || !add(item, &mut lines, &mut used) {
                omitted += items.len() - index;
                break;
            }
        }
    }
    if payload.stale_omitted != 0 {
        add(&format!("({} stale record(s) omitted pending re-verification.)", payload.stale_omitted), &mut lines, &mut used);
    }
    if payload.scope_hidden != 0 {
        add(&format!("({} record(s) scoped to another project, host or task omitted.)", payload.scope_hidden), &mut lines, &mut used);
    }
    if let Some((never, stale)) = payload.forgotten {
        add(&format!("({never} saved record(s) never recalled and {stale} request(s) with no update in 30+ days; run `memthena forgotten`.)"), &mut lines, &mut used);
    }
    if payload.compacted {
        add("(Compacted to one line per entry to fit the cap; open details with `memthena browse show` or search.)", &mut lines, &mut used);
    }
    if omitted != 0 {
        add(&format!("({omitted} more item(s) omitted by the size cap.)"), &mut lines, &mut used);
    }
    let mut text = format!("{}\n", lines.join("\n"));
    while utf8_len(&text) > max_bytes && lines.len() > 1 {
        lines.pop();
        text = format!("{}\n", lines.join("\n"));
    }
    (text, omitted)
}

fn utf8_len(text: &str) -> usize {
    text.len()
}

fn date_of(micros: i64) -> String {
    iso(Some(micros)).chars().take(10).collect()
}

fn days_between(now: i64, then: i64) -> i64 {
    (now - then).div_euclid(DAY_MICROS)
}

fn trust_order(trust: &str) -> i32 {
    match trust {
        "human-reviewed" => 0,
        "machine-confirmed" => 1,
        "unverified" => 2,
        _ => 3,
    }
}

fn freshness_on(fields: &[(String, FieldValue)], now: i64) -> String {
    let Some(value) = Vault::field(fields, "stale_after") else {
        return "unspecified".into();
    };
    if matches!(value, FieldValue::Null) {
        return "unspecified".into();
    }
    let text = facts::python_scalar(Some(value));
    if text.trim().is_empty() {
        return "unspecified".into();
    }
    let Some(deadline) = parse_time(Some(value)).or_else(|| parse_time_text(&text)) else {
        return "malformed".into();
    };
    let midnight = now.div_euclid(DAY_MICROS) * DAY_MICROS;
    if midnight >= deadline {
        "stale".into()
    } else {
        "fresh".into()
    }
}

fn trust_tier(fields: &[(String, FieldValue)]) -> String {
    let edited = parse_time(map_field(Vault::field(fields, "generated"), "at"));
    let events = match Vault::field(fields, "verified") {
        Some(FieldValue::List(items)) => items.clone(),
        Some(other) => vec![other.clone()],
        None => Vec::new(),
    };
    let mut current_human = false;
    let mut current_any = false;
    for event in events {
        let FieldValue::Map(map) = event else { continue; };
        let by = map.iter().find(|(key, _)| key == "by").map(|(_, value)| facts::python_scalar(Some(value))).unwrap_or_default();
        let at = map.iter().find(|(key, _)| key == "at").map(|(_, value)| value);
        if !valid_actor(&by) {
            continue;
        }
        let Some(when) = parse_time(at) else { continue; };
        if let Some(edited) = edited {
            if when < edited {
                continue;
            }
        }
        current_any = true;
        if by.starts_with("human:") {
            current_human = true;
        }
    }
    if !current_any {
        "unverified".into()
    } else if current_human {
        "human-reviewed".into()
    } else {
        "machine-confirmed".into()
    }
}

fn valid_actor(value: &str) -> bool {
    actor_re().is_match(value)
}

fn actor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:[A-Za-z][A-Za-z0-9+.-]*:[^\s]+|[A-Za-z0-9_.-]+/[A-Za-z0-9_.:+-]+)$").unwrap())
}

fn applies_key(key: &str) -> &'static str {
    match key.trim().to_lowercase().as_str() {
        "project" => "project",
        "host" => "host",
        "task" | "task_type" => "task",
        _ => "",
    }
}

pub(crate) fn parse_applies_context(value: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for clause in value.split(';') {
        let (key, sep, val) = match clause.split_once('=') {
            Some((key, val)) => (key, true, val),
            None => (clause, false, ""),
        };
        let key = applies_key(key);
        if sep && !key.is_empty() && !val.trim().is_empty() {
            out.insert(key.to_string(), val.trim().to_string());
        }
    }
    out
}

fn relaxes_flag(value: Option<&FieldValue>) -> bool {
    matches!(signals::clean(value).trim().trim_matches(|ch| ch == '"' || ch == '\'').to_lowercase().as_str(), "true" | "yes" | "1")
}

fn applies_when_ok(value: Option<&FieldValue>, context: Option<&HashMap<String, String>>, relaxes: Option<&FieldValue>) -> bool {
    let Some(context) = context else {
        return true;
    };
    let text = signals::clean(value).trim().trim_matches(|ch| ch == '"' || ch == '\'').trim().to_string();
    if relaxes_flag(relaxes) {
        return safeguard_scope_matches(&text, context);
    }
    if text.is_empty() || text == "null" || text == "~" {
        return true;
    }
    let mut bad = false;
    for clause in text.split(';') {
        let clause = clause.trim();
        if clause.is_empty() {
            continue;
        }
        let (key_raw, sep, want) = match clause.split_once('=') {
            Some((key, want)) => (key, true, want),
            None => (clause, false, ""),
        };
        let key = applies_key(key_raw);
        if !sep || key.is_empty() || want.trim().is_empty() {
            bad = true;
            continue;
        }
        let mut have = context.get(key).map(|item| item.trim().to_string()).unwrap_or_default();
        if key == "host" && matches!(have.to_lowercase().as_str(), "generic" | "mcp" | "unknown") {
            have.clear();
        }
        if have.is_empty() {
            continue;
        }
        let wanted: Vec<String> = want.split(',').map(|item| item.trim().to_string()).collect();
        if !wanted.iter().any(|item| item == "*") && !wanted.iter().any(|item| item.to_lowercase() == have.to_lowercase()) {
            return false;
        }
    }
    if bad {
        eprintln!("memthena: warning: malformed brain_applies_when {} (shown anyway)", python_repr(&text));
    }
    true
}

fn safeguard_task_scope(text: &str) -> Vec<String> {
    let mut tasks = Vec::new();
    for clause in text.trim().trim_matches(|ch| ch == '"' || ch == '\'').split(';') {
        let Some((key, want)) = clause.split_once('=') else { continue; };
        if applies_key(key) != "task" {
            continue;
        }
        let values: Vec<String> = want.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect();
        if values.is_empty() || values.iter().any(|item| item == "*") {
            return Vec::new();
        }
        tasks.extend(values);
    }
    tasks
}

fn safeguard_scope_matches(text: &str, context: &HashMap<String, String>) -> bool {
    let tasks = safeguard_task_scope(text);
    if tasks.is_empty() {
        return false;
    }
    let have = context.get("task").map(|item| item.trim().to_lowercase()).unwrap_or_default();
    if have.is_empty() || !tasks.iter().any(|item| item.to_lowercase() == have) {
        return false;
    }
    for clause in text.trim().trim_matches(|ch| ch == '"' || ch == '\'').split(';') {
        let Some((key_raw, want)) = clause.split_once('=') else { continue; };
        let key = applies_key(key_raw);
        if key.is_empty() || key == "task" {
            continue;
        }
        let wanted: HashSet<String> = want.split(',').map(|item| item.trim().to_lowercase()).filter(|item| !item.is_empty()).collect();
        let mut value = context.get(key).map(|item| item.trim().to_lowercase()).unwrap_or_default();
        if key == "host" && matches!(value.as_str(), "generic" | "mcp" | "unknown") {
            value.clear();
        }
        if wanted.contains("*") {
            continue;
        }
        if value.is_empty() || !wanted.contains(&value) {
            return false;
        }
    }
    true
}

fn python_repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

fn read_working(root: &Path) -> Vec<HashMap<String, String>> {
    let path = root.join("working").join("items.tsv");
    let mut rows = Vec::new();
    if !path.is_file() || path.is_symlink() {
        return rows;
    }
    let Ok(text) = fs::read_to_string(&path) else { return rows; };
    let names = ["event_id", "recorded_at", "action", "item_id", "kind", "session", "text"];
    for (number, line) in text.lines().enumerate() {
        let fields: Vec<&str> = line.split('\t').collect();
        if number > 0 && fields.len() == names.len() {
            let mut row = HashMap::new();
            for (name, value) in names.iter().zip(fields) {
                row.insert((*name).to_string(), value.to_string());
            }
            rows.push(row);
        }
    }
    rows
}

fn open_working(root: &Path, session: &str) -> Vec<HashMap<String, String>> {
    let mut items: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut order = Vec::new();
    for row in read_working(root) {
        let id = row.get("item_id").cloned().unwrap_or_default();
        if row.get("action").map(String::as_str) == Some("add") {
            let mut item = row.clone();
            item.insert("status".into(), "open".into());
            if !items.contains_key(&id) {
                order.push(id.clone());
            }
            items.insert(id, item);
        } else if let Some(item) = items.get_mut(&id) {
            item.insert("status".into(), row.get("action").cloned().unwrap_or_default());
        }
    }
    let mut result: Vec<HashMap<String, String>> = order
        .into_iter()
        .filter_map(|id| items.remove(&id))
        .filter(|item| {
            item.get("status").map(String::as_str) == Some("open")
                && (session.is_empty()
                    || matches!(item.get("session").map(String::as_str), Some("") | Some("-"))
                    || item.get("session").map(String::as_str) == Some(session))
        })
        .collect();
    result.sort_by(|left, right| left.get("recorded_at").cmp(&right.get("recorded_at")).then(left.get("item_id").cmp(&right.get("item_id"))));
    result
}

fn item_get<'a>(item: &'a HashMap<String, String>, key: &str) -> &'a str {
    item.get(key).map(String::as_str).unwrap_or("")
}

fn one_cut(text: &str, limit: usize) -> String {
    let value = one_line(text);
    if value.chars().count() <= limit {
        value
    } else {
        let cut: String = value.chars().take(limit.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

fn derived_labels(vault: &mut Vault) -> HashMap<String, Vec<(String, String, String)>> {
    let mut out: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
    for path in vault.semantic_files() {
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let meta = vault.meta(&path).to_vec();
        let rel = vault.rel(&path);
        let stamp = iso(record_created(&meta));
        let key = signals::clean(Vault::field(&meta, "brain_state_key"));
        if !key.is_empty() {
            out.entry(rel.clone()).or_default().push((format!("state:{key}"), String::new(), stamp.clone()));
        }
        for (field, label) in [("brain_supersedes", "superseded-by"), ("brain_version_of", "revised")] {
            for reference in ref_list(Vault::field(&meta, field)) {
                let Some(target) = vault.resolver.canonical_ref(&reference) else { continue; };
                if target == path || !vault.resolver.visible(&target, true) {
                    continue;
                }
                let target_rel = vault.rel(&target);
                out.entry(target_rel).or_default().push((label.to_string(), rel.clone(), stamp.clone()));
                out.entry(rel.clone()).or_default().push((if label == "superseded-by" { "supersedes".into() } else { "revision-of".into() }, vault.rel(&target), stamp.clone()));
            }
        }
    }
    let retractions = vault.resolver.root.join("okf").join("retractions");
    if retractions.is_dir() {
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(&retractions) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        for path in paths {
            let Ok(raw) = fs::read(&path) else { continue; };
            let Ok(doc) = frontmatter::parse_bytes(&raw) else { continue; };
            let mut fields = doc.fields;
            signals::normalize_yaml_timestamps(&raw, &mut fields);
            let Some(target) = vault.resolver.canonical_ref(&signals::clean(Vault::field(&fields, "brain_retracts"))) else { continue; };
            if !vault.resolver.visible(&target, true) {
                continue;
            }
            let generated = Vault::field(&fields, "generated");
            let stamp = iso(parse_time(map_field(generated, "at")));
            let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
            out.entry(vault.rel(&target)).or_default().push(("retracted".into(), format!("okf/retractions/{name}"), stamp));
        }
    }
    out
}

fn handover_changes(vault: &mut Vault, since: i64, now: i64, limit: usize) -> Vec<String> {
    let mut events: Vec<(i64, String)> = Vec::new();
    let mut seen = HashSet::new();
    let derived = derived_labels(vault);
    for (reference, entries) in derived {
        for (label, target, stamp) in entries {
            let Some(when) = parse_time_text(&stamp) else { continue; };
            if !(since < when && when <= now) {
                continue;
            }
            let path = vault.resolver.canonical_ref(&reference);
            let title = if let Some(path) = path.as_ref() { one_cut(&vault.title(path), 70) } else { reference.clone() };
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
        let meta = vault.meta(&path).to_vec();
        let mut times = Vec::new();
        if let Some(created) = record_created(&meta) {
            times.push(created);
        }
        if let Some(reviewed) = parse_time(Vault::field(&meta, "brain_reviewed_at")) {
            times.push(reviewed);
        }
        times.extend(verification_times(&meta));
        if let Some(changed) = times.into_iter().filter(|when| since < *when && *when <= now).max() {
            events.push((changed, format!("- {} new or re-verified: {} (`{rel}`)", date_of(changed), one_cut(&vault.title(&path), 70))));
        }
    }
    events.sort_by(|left, right| right.0.cmp(&left.0).then(right.1.cmp(&left.1)));
    let extra = events.len().saturating_sub(limit);
    let mut lines: Vec<String> = events.into_iter().take(limit).map(|(_, line)| line).collect();
    if extra > 0 {
        lines.push(format!("- … {extra} more; run `memthena lineage show` or search for detail"));
    }
    lines
}

fn path_hint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:[A-Za-z0-9_.@-]+/)+[A-Za-z0-9_.@*-]+|[A-Za-z0-9_-]+\.(?:py|pyi|js|jsx|ts|tsx|mjs|cjs|go|rs|rb|java|kt|swift|c|h|cc|cpp|hpp|cs|php|sh|bash|zsh|md|json|yaml|yml|toml|ini|cfg|sql|html|css|scss|vue|svelte|lock|tf|gradle|xml)").unwrap()
    })
}

fn state_hint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bstate[:=]\s*([A-Za-z0-9_.-]+)").unwrap())
}

fn boundary_ok(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    let bad = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    before.map(|ch| !bad(ch)).unwrap_or(true) && after.map(|ch| !bad(ch)).unwrap_or(true)
}

fn touches(text: &str) -> HashSet<String> {
    let mut found = HashSet::new();
    for item in path_hint_re().find_iter(text) {
        if boundary_ok(text, item.start(), item.end()) {
            found.insert(format!("path:{}", item.as_str().trim_matches(|ch| ch == '.' || ch == '/')));
        }
    }
    // Python uses strip("./") which strips any combination of leading/trailing . and /
    found = found
        .into_iter()
        .map(|item| {
            if let Some(rest) = item.strip_prefix("path:") {
                format!("path:{}", rest.trim_matches(|ch| ch == '.' || ch == '/'))
            } else {
                item
            }
        })
        .collect();
    for caps in state_hint_re().captures_iter(text) {
        if let Some(value) = caps.get(1) {
            found.insert(format!("state:{}", value.as_str()));
        }
    }
    found
}

fn handover_collisions(vault: &mut Vault, session: &str, limit: usize) -> Vec<String> {
    let mut owners: HashMap<String, HashSet<String>> = HashMap::new();
    let mut other = Vec::new();
    for item in open_working(&vault.resolver.root, "") {
        let owner = {
            let value = item_get(&item, "session");
            if value.is_empty() { "-".to_string() } else { value.to_string() }
        };
        for key in touches(item_get(&item, "text")) {
            owners.entry(key).or_default().insert(owner.clone());
        }
        if !session.is_empty() && owner != "-" && owner != session {
            other.push(format!("- [{owner}] {} (`{}`)", item_get(&item, "text"), item_get(&item, "item_id")));
        }
    }
    for (path, meta) in vault.frontmatter_dir("intentions") {
        if signals::clean(Vault::field(&meta, "type")) != "Intention" {
            continue;
        }
        let status = {
            let value = signals::clean(Vault::field(&meta, "brain_intention_status"));
            if value.is_empty() { "open".to_string() } else { value }
        };
        if status != "open" {
            continue;
        }
        let scoped = ref_list(Vault::field(&meta, "brain_principal"));
        if !scoped.is_empty() && !scoped.iter().any(|item| item == &vault.principal) {
            continue;
        }
        let kind = signals::clean(Vault::field(&meta, "brain_trigger_kind"));
        let value = signals::clean(Vault::field(&meta, "brain_trigger_value"));
        let key = match kind.as_str() {
            "path" => Some(format!("path:{}", value.trim_matches(|ch| ch == '.' || ch == '/'))),
            "state" => Some(format!("state:{value}")),
            _ => None,
        };
        if let Some(key) = key {
            let id = {
                let value = signals::clean(Vault::field(&meta, "brain_intention_id"));
                if value.is_empty() {
                    path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string()
                } else {
                    value
                }
            };
            owners.entry(key).or_default().insert(format!("intention:{id}"));
        }
    }
    let mut lines: Vec<String> = other.into_iter().take(limit).collect();
    let mut keys: Vec<String> = owners.keys().cloned().collect();
    keys.sort();
    for key in keys {
        if owners[&key].len() >= 2 {
            let mut names: Vec<String> = owners[&key].iter().cloned().collect();
            names.sort();
            let shown = key.split_once(':').map(|(_, rest)| rest).unwrap_or(&key);
            lines.push(format!("- COLLISION on `{shown}`: {} — coordinate before editing", names.join(", ")));
        }
    }
    lines.truncate(limit + 4);
    lines
}

fn patches(root: &Path, intention_id: &str) -> Vec<Vec<String>> {
    let path = root.join("intentions").join(format!("{intention_id}.patches.tsv"));
    if !path.is_file() || path.is_symlink() {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(&path) else { return Vec::new(); };
    text.lines().skip(1).filter(|line| !line.trim().is_empty()).map(|line| line.split('\t').map(str::to_string).collect()).collect()
}

fn forgotten_report(vault: &mut Vault, now: i64, days: i64, _limit: usize) -> (usize, usize) {
    let (table, receipts) = signals::usage_table(vault);
    let mut never = 0usize;
    if receipts != 0 {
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
            let created = record_created(vault.meta(&path));
            if let Some(created) = created {
                if days_between(now, created) < days {
                    continue;
                }
            }
            never += 1;
        }
    }
    let mut stale = 0usize;
    for (path, meta) in vault.frontmatter_dir("intentions") {
        if signals::clean(Vault::field(&meta, "type")) != "Intention" {
            continue;
        }
        let status = {
            let value = signals::clean(Vault::field(&meta, "brain_intention_status"));
            if value.is_empty() { "open".to_string() } else { value }
        };
        if status != "open" {
            continue;
        }
        let scoped = ref_list(Vault::field(&meta, "brain_principal"));
        if !scoped.is_empty() && !scoped.iter().any(|item| item == &vault.principal) {
            continue;
        }
        let iid = {
            let value = signals::clean(Vault::field(&meta, "brain_intention_id"));
            if value.is_empty() {
                path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string()
            } else {
                value
            }
        };
        let mut times = Vec::new();
        if let Some(created) = parse_time(Vault::field(&meta, "brain_created_at")) {
            times.push(created);
        }
        if let Some(fired) = parse_time(Vault::field(&meta, "brain_last_fired_at")) {
            times.push(fired);
        }
        for row in patches(&vault.resolver.root, &iid) {
            if let Some(first) = row.first() {
                if let Some(when) = parse_time_text(first) {
                    times.push(when);
                }
            }
        }
        if let Some(last) = times.into_iter().max() {
            if days_between(now, last) >= days {
                stale += 1;
            }
        }
    }
    for item in open_working(&vault.resolver.root, "") {
        if let Some(last) = parse_time_text(item_get(&item, "recorded_at")) {
            if days_between(now, last) >= days {
                stale += 1;
            }
        }
    }
    (never, stale)
}
