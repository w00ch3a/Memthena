//! Pack extras and layout commands ported from lib/memory_lineage.py.

use crate::frontmatter::FieldValue;
use crate::lineage::{self, BaseArgs};
use crate::lineage_more::{attempt_lines, completed_cues, disputed_notes, procedure_pack_lines, read_lines};
use crate::lineage_rest::{clean_field, constraint_rows, constraints_due, field, parse_applies_context, parse_now, require_project, ruled_out_matches, split_frontmatter, vault_of};
use crate::signals::{self, Vault};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

pub(crate) fn gate_report(vault: &mut Vault, query: &str, now: i64) -> (HashMap<String, i64>, String, String) {
    let terms = lineage::terms(query);
    let mut counts = HashMap::from([
        ("relevance".to_string(), 0i64),
        ("validity".to_string(), 0),
        ("applicability".to_string(), 0),
        ("risk".to_string(), 0),
    ]);
    let mut matched = 0i64;
    let mut eligible = 0i64;
    for path in vault.semantic_files() {
        let fields = vault.meta(&path).to_vec();
        let sensitivity = {
            let value = clean_field(&fields, "brain_sensitivity");
            if value.is_empty() { "internal".into() } else { value }
        };
        if sensitivity == "internal" && !vault.resolver.visible(&path, true) {
            continue;
        }
        let hay = format!("{} {} {}", vault.title(&path), vault.body(&path), clean_field(&fields, "brain_state_key")).to_lowercase();
        if terms.is_empty() || !terms.iter().any(|term| hay.contains(term)) {
            continue;
        }
        matched += 1;
        let mut gate = String::new();
        if sensitivity != "internal" || clean_field(&fields, "brain_commitment") == "quarantine" || clean_field(&fields, "brain_review_state").contains("quarantine") {
            gate = "risk".into();
        } else if !vault.resolver.visible(&path, true) {
            gate = "applicability".into();
        } else if vault.resolver.root.join("okf").join("retractions").join(format!("{}.md", path.file_stem().and_then(|name| name.to_str()).unwrap_or(""))).is_file() {
            gate = "validity".into();
        } else if !vault.resolver.effective(&path) {
            gate = "validity".into();
        } else if vault.superseded().iter().any(|item| item == &path) {
            gate = "validity".into();
        } else if signals::parse_time(field(&fields, "brain_valid_to")).unwrap_or(now + 86_400_000_000) <= now {
            gate = "validity".into();
        } else if clean_field(&fields, "brain_loading_temperature") == "cold" {
            gate = "applicability".into();
        } else if signals::parse_time(field(&fields, "brain_valid_from")).unwrap_or(now) > now {
            gate = "applicability".into();
        } else {
            eligible += 1;
            continue;
        }
        *counts.get_mut(&gate).unwrap() += 1;
    }
    if matched == 0 {
        counts.insert("relevance".into(), 1);
    }
    let refused: Vec<&str> = ["relevance", "validity", "applicability", "risk"].into_iter().filter(|gate| counts.get(*gate).copied().unwrap_or(0) > 0).collect();
    let primary = if eligible > 0 {
        "none".to_string()
    } else if refused.is_empty() {
        "relevance".to_string()
    } else {
        refused.iter().max_by_key(|gate| counts.get(**gate).copied().unwrap_or(0)).unwrap().to_string()
    };
    let advice = match primary.as_str() {
        "relevance" => "rephrase the query or capture the missing knowledge",
        "validity" => "the matching memory is outdated or unapproved; check corrections, lineage or review",
        "applicability" => "memory exists but is out of scope (principal, cold tier or validity start)",
        "risk" => "matching memory is withheld by sensitivity or quarantine policy",
        _ => "eligible memory exists; widen the limit or check the intent",
    };
    (counts, primary, advice.to_string())
}

pub(crate) fn pack_extras_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut disputed = false;
    let mut task = String::new();
    let mut selected = String::new();
    let mut turn = 0i64;
    let mut every = 8i64;
    let mut session = String::new();
    let mut state_index = false;
    let mut evidence = false;
    let mut applies_context = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--disputed" => { disputed = true; index += 1; }
            "--task" => { task = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--selected" => { selected = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--turn" => { turn = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(0); index += 2; }
            "--every" => { every = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(8); index += 2; }
            "--session" => { session = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--state-index" => { state_index = true; index += 1; }
            "--evidence" => { evidence = true; index += 1; }
            "--applies-context" => { applies_context = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    let mut out = Vec::new();
    if turn != 0 {
        let applies = if applies_context.is_empty() { None } else { Some(parse_applies_context(&applies_context)) };
        let rows = if constraints_due(turn, every) { constraint_rows(&mut vault, now, applies.as_ref()) } else { Vec::new() };
        if !rows.is_empty() {
            out.push(format!("## Standing Constraints — still in force at turn {turn}\n"));
            for row in rows {
                out.push(format!("- {}: {}: {} [{}]", row.kind.to_uppercase(), row.title, row.text, row.reference));
            }
            out.push(String::new());
        }
    }
    let items = lineage::open_working(&vault.resolver.root, &session);
    if !items.is_empty() {
        out.push("## Working Memory — open, short-horizon (not durable knowledge)\n".into());
        for item in items.into_iter().take(12) {
            out.push(format!("- [{}] {} (`{}`)", item.get("kind").cloned().unwrap_or_default(), item.get("text").cloned().unwrap_or_default(), item.get("item_id").cloned().unwrap_or_default()));
        }
        out.push(String::new());
    }
    let ruled = ruled_out_matches(&mut vault, &task, 5);
    if !ruled.is_empty() {
        out.push("## Already Ruled Out — tried before; do not retry without new evidence\n".into());
        out.extend(ruled);
        out.push(String::new());
    }
    let done = completed_cues(&mut vault, now, &task, 7);
    if !done.is_empty() {
        out.push("## Completed Intentions — cue matched but already done\n".into());
        out.extend(done);
        out.push(String::new());
    }
    let selected_refs = if selected.is_empty() { Vec::new() } else { read_lines(&selected) };
    let stored = lineage::active_labels(&vault);
    if !selected_refs.is_empty() && !stored.is_empty() {
        let derived = lineage::derived_labels(&mut vault);
        let mut lines = Vec::new();
        for reference in &selected_refs {
            let names: Vec<String> = lineage::labels_for(&stored, &derived, reference).into_iter().filter(|name| !name.starts_with("state:")).collect();
            if stored.contains_key(reference) && !names.is_empty() {
                lines.push(format!("- `{reference}`: {}", names.join(", ")));
            }
        }
        if !lines.is_empty() {
            out.push("## Lineage Labels — see `memthena lineage show` for where the decision changed\n".into());
            out.extend(lines);
            out.push(String::new());
        }
    }
    let disputed_lines = if !selected_refs.is_empty() && disputed { disputed_notes(&mut vault, Some(&selected_refs)) } else { Vec::new() };
    if !disputed_lines.is_empty() {
        out.push("## Disputed Values — the current value stands\n".into());
        out.extend(disputed_lines);
        out.push(String::new());
    }
    let attempts = attempt_lines(&mut vault, &task, &selected_refs, evidence, 4);
    if !attempts.is_empty() {
        out.push("## Tried and Reverted — real diffs kept as evidence\n".into());
        out.extend(attempts);
        out.push(String::new());
    }
    let procedures = procedure_pack_lines(&mut vault, now, &selected_refs);
    if !procedures.is_empty() {
        out.push("## Procedure Status — derived from runs since the last change\n".into());
        out.extend(procedures);
        out.push(String::new());
    }
    if state_index {
        let rows = lineage::state_rows(&mut vault, now);
        if !rows.is_empty() {
            out.push("## State Index — thin; open details with `memthena state open PROJECT KEY`\n".into());
            for row in rows.into_iter().take(40) {
                out.push(format!("- {}: {} [{}]", row.key, row.summary, row.reference));
            }
            out.push(String::new());
        }
    }
    if selected_refs.is_empty() {
        let (counts, primary, advice) = gate_report(&mut vault, &task, now);
        out.push(format!("## Recall Gates — nothing selected (primary gate: {primary})\n"));
        for gate in ["relevance", "validity", "applicability", "risk"] {
            let count = counts.get(gate).copied().unwrap_or(0);
            if count > 0 {
                out.push(format!("- {gate}: {count} refused"));
            }
        }
        out.push(format!("- Next step: {advice}"));
        out.push(String::new());
    }
    if !out.is_empty() {
        println!("{}", out.join("\n"));
    }
    0
}

struct LayoutInfo {
    meta: Vec<(String, FieldValue)>,
    body: String,
    title: String,
    kind: String,
    date: String,
    steps: Vec<String>,
}

fn cell(text: &str, limit: usize) -> String {
    let text = Regex::new(r"\s+").unwrap().replace_all(text, " ").trim().replace('|', "\\|");
    if text.chars().count() > limit {
        format!("{}…", text.chars().take(limit - 1).collect::<String>().trim_end())
    } else if text.is_empty() {
        "—".into()
    } else {
        text
    }
}

fn source_names(fields: &[(String, FieldValue)]) -> String {
    let mut names = Vec::new();
    if let Some(FieldValue::List(items)) = field(fields, "sources") {
        for item in items {
            let name = match item {
                FieldValue::Map(map) => {
                    let resource = signals::clean(map.iter().find(|(key, _)| key == "resource").map(|(_, value)| value));
                    if !resource.is_empty() { resource } else {
                        let refer = signals::clean(map.iter().find(|(key, _)| key == "ref").map(|(_, value)| value));
                        if !refer.is_empty() { refer } else { signals::clean(map.iter().find(|(key, _)| key == "url").map(|(_, value)| value)) }
                    }
                }
                other => signals::clean(Some(other)),
            };
            if !name.is_empty() && !names.iter().any(|item| item == &name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() { "—".into() } else { names.join(", ") }
}

fn layout_date(vault: &mut Vault, path: &Path) -> String {
    let fields = vault.meta(path).to_vec();
    for key in ["brain_observed_at", "brain_valid_from", "brain_first_seen_at"] {
        let value = clean_field(&fields, key);
        if !value.is_empty() {
            return value.chars().take(10).collect();
        }
    }
    signals::record_created(&fields).map(|when| crate::lineage_rest::date_of(when)).unwrap_or_default()
}

fn choose_layout(task: &str, intent: &str, has_conflicts: bool, has_steps: bool) -> (String, String) {
    if has_conflicts {
        return ("side-by-side".into(), "open conflicts touch this task".into());
    }
    let timeline = Regex::new(r"(?i)\b(when|what changed|changed|changes|history|timeline|since|over time|used to|previously|before .{0,20}after|evolv\w*)\b").unwrap();
    let steps = Regex::new(r"(?i)\b(how (?:do|to|can|should|does)|steps?|procedure|runbook|instructions?|walk ?through|set ?up|install)\b").unwrap();
    let current = Regex::new(r"(?i)\b(what(?:'s| is| are)|which|current(?:ly)?|now|latest|today|at the moment)\b").unwrap();
    if intent == "historical" || timeline.is_match(task) {
        return ("timeline".into(), "the task asks when or what changed".into());
    }
    if (intent == "procedure" || steps.is_match(task)) && has_steps {
        return ("steps".into(), "the task asks how to do something".into());
    }
    if matches!(intent, "current_state" | "factual" | "exact_identifier") || current.is_match(task) {
        return ("current-first".into(), "the task asks for a current value".into());
    }
    ("ranked".into(), "no layout cue in the task".into())
}

fn step_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*(?:\d+[.)]|[-*+])\s+\S").unwrap())
}

pub(crate) fn pack_layout_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut selected = None;
    let mut results = String::new();
    let mut conflicts = String::new();
    let mut dropped = String::new();
    let mut task = String::new();
    let mut intent = "legacy".to_string();
    let mut layout = "auto".to_string();
    let mut section_out = String::new();
    let mut footnote_out = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--selected" => { selected = args.get(index + 1).cloned(); index += 2; }
            "--results" => { results = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--conflicts" => { conflicts = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--dropped" => { dropped = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--task" => { task = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--intent" => { intent = args.get(index + 1).cloned().unwrap_or_else(|| "legacy".into()); index += 2; }
            "--layout" => { layout = args.get(index + 1).cloned().unwrap_or_else(|| "auto".into()); index += 2; }
            "--section-out" => { section_out = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--footnote-out" => { footnote_out = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            _ => return 2,
        }
    }
    let Some(selected) = selected else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let mut vault = vault_of(&base);
    let refs = read_lines(&selected);
    let mut states = HashMap::new();
    let mut ranked: Vec<(String, f64)> = Vec::new();
    if !results.is_empty() && Path::new(&results).is_file() {
        for line in fs::read_to_string(&results).unwrap_or_default().lines().skip(1) {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() > 3 {
                states.insert(cols[0].to_string(), cols[3].to_string());
                if let Ok(score) = cols[1].parse::<f64>() {
                    ranked.push((cols[0].to_string(), score));
                }
            }
        }
    }
    let best = ranked.iter().map(|item| item.1).fold(0.0, f64::max);
    let mut top: HashSet<String> = ranked.iter().filter(|item| best > 0.0 && item.1 >= best * 0.5).map(|item| item.0.clone()).collect();
    if top.is_empty() {
        if let Some(first) = refs.first() {
            top.insert(first.clone());
        }
    }
    let mut pairs = Vec::new();
    if !conflicts.is_empty() && Path::new(&conflicts).is_file() {
        for line in fs::read_to_string(&conflicts).unwrap_or_default().lines() {
            let (a, b) = line.split_once('\t').unwrap_or((line, ""));
            if !a.is_empty() && !b.is_empty() && refs.iter().any(|item| item == a) && refs.iter().any(|item| item == b) && (top.contains(a) || top.contains(b)) {
                let mut pair = [a.to_string(), b.to_string()];
                pair.sort();
                if !pairs.iter().any(|item: &(String, String)| item.0 == pair[0] && item.1 == pair[1]) {
                    pairs.push((pair[0].clone(), pair[1].clone()));
                }
            }
        }
    }
    let mut dropped_refs = Vec::new();
    if !dropped.is_empty() && Path::new(&dropped).is_file() {
        for line in fs::read_to_string(&dropped).unwrap_or_default().lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() > 1 && cols[0] == "drop" {
                dropped_refs.push(cols[1].to_string());
            }
        }
    }
    let mut info: HashMap<String, LayoutInfo> = HashMap::new();
    for reference in refs.iter().chain(dropped_refs.iter()) {
        let Some(path) = vault.resolver.canonical_ref(reference) else { continue; };
        let Ok((meta, body)) = split_frontmatter(&path) else { continue; };
        let steps: Vec<String> = body.lines().filter(|line| step_line().is_match(line)).map(|line| line.trim().to_string()).collect();
        let title = {
            let value = clean_field(&meta, "title");
            if value.is_empty() { reference.clone() } else { value }
        };
        info.insert(reference.clone(), LayoutInfo {
            kind: clean_field(&meta, "type"),
            date: layout_date(&mut vault, &path),
            title,
            steps,
            meta,
            body,
        });
    }
    let has_steps = refs.iter().any(|reference| info.get(reference).map(|item| item.kind == "Procedure" || item.steps.len() >= 2).unwrap_or(false));
    let mut reason = "requested".to_string();
    if layout == "auto" {
        let chosen = choose_layout(&task, &intent, !pairs.is_empty(), has_steps);
        layout = chosen.0;
        reason = chosen.1;
    }
    if layout == "side-by-side" && pairs.is_empty() {
        layout = "ranked".into();
        reason = "no open conflict to compare".into();
    }
    let mut order = refs.clone();
    let mut lead = Vec::new();
    let mut foot = Vec::new();
    if layout == "timeline" {
        let dated: Vec<String> = refs.iter().filter(|reference| info.get(*reference).map(|item| !item.date.is_empty()).unwrap_or(false)).cloned().collect();
        let undated: Vec<String> = refs.iter().filter(|reference| !dated.iter().any(|item| item == *reference)).cloned().collect();
        let mut dated_sorted = dated;
        dated_sorted.sort_by(|left, right| {
            let ld = info.get(left).map(|item| item.date.clone()).unwrap_or_default();
            let rd = info.get(right).map(|item| item.date.clone()).unwrap_or_default();
            ld.cmp(&rd).then(refs.iter().position(|item| item == left).cmp(&refs.iter().position(|item| item == right)))
        });
        order = dated_sorted;
        order.extend(undated);
        lead.push("## Timeline — oldest first\n".into());
        for reference in &order {
            if let Some(item) = info.get(reference) {
                lead.push(format!("- {} — {}: {} (`{reference}`)", if item.date.is_empty() { "undated" } else { &item.date }, cell(&item.title, 100), cell(&signals::first_sentence(&item.body, 180), 160)));
            }
        }
    } else if layout == "current-first" {
        order.sort_by(|left, right| {
            let rank = |reference: &str| {
                let state = states.get(reference).cloned().unwrap_or_default();
                let keyed = info.get(reference).map(|item| !clean_field(&item.meta, "brain_state_key").is_empty()).unwrap_or(false);
                if state == "current" || (keyed && !state.ends_with("conflicted")) { 0 } else { 1 }
            };
            rank(left).cmp(&rank(right)).then(refs.iter().position(|item| item == left).cmp(&refs.iter().position(|item| item == right)))
        });
        if let Some(first) = order.first() {
            if let Some(item) = info.get(first) {
                lead.push("## Current value\n".into());
                lead.push(format!("{} (`{first}`, recorded {})", cell(&signals::first_sentence(&item.body, 180), 240), if item.date.is_empty() { "undated" } else { &item.date }));
            }
        }
        let mut replaced: Vec<String> = dropped_refs.iter().filter(|reference| info.contains_key(*reference)).cloned().collect();
        if let Some(first) = order.first() {
            if let Some(item) = info.get(first).cloned_fields() {
                for raw in signals::ref_list(field(&item.0, "brain_supersedes")).into_iter().chain(signals::ref_list(field(&item.0, "brain_version_of"))) {
                    let Some(path) = vault.resolver.canonical_ref(&raw) else { continue; };
                    if !path.is_file() { continue; }
                    let reference = vault.rel(&path);
                    if replaced.iter().any(|item| item == &reference) || refs.iter().any(|item| item == &reference) {
                        continue;
                    }
                    let Ok((meta, body)) = split_frontmatter(&path) else { continue; };
                    info.insert(reference.clone(), LayoutInfo {
                        date: layout_date(&mut vault, &path),
                        title: clean_field(&meta, "title"),
                        kind: clean_field(&meta, "type"),
                        steps: Vec::new(),
                        meta,
                        body,
                    });
                    replaced.push(reference);
                }
            }
        }
        if !replaced.is_empty() {
            foot.push("## Earlier versions (footnote) — replaced, not current\n".into());
            for reference in replaced {
                if let Some(item) = info.get(&reference) {
                    foot.push(format!("- {} (`{reference}`, recorded {})", cell(&signals::first_sentence(&item.body, 180), 160), if item.date.is_empty() { "undated" } else { &item.date }));
                }
            }
        }
    } else if layout == "steps" {
        let procs: Vec<String> = refs.iter().filter(|reference| info.get(*reference).map(|item| item.kind == "Procedure" || item.steps.len() >= 2).unwrap_or(false)).cloned().collect();
        order = procs.clone();
        order.extend(refs.iter().filter(|reference| !procs.iter().any(|item| item == *reference)).cloned());
        if let Some(first_ref) = procs.first() {
            if let Some(first) = info.get(first_ref) {
                lead.push(format!("## Steps first — {} (`{first_ref}`)\n", cell(&first.title, 100)));
                let mut shown = 0usize;
                for line in first.steps.iter().take(12) {
                    if shown + line.len() > 1200 {
                        break;
                    }
                    lead.push(line.clone());
                    shown += line.len();
                }
            }
        }
    } else if layout == "side-by-side" {
        lead.push("## Side by side — open conflicts; do not pick one silently\n".into());
        for (a, b) in &pairs {
            let (Some(left), Some(right)) = (info.get(a), info.get(b)) else { continue; };
            lead.push(format!("| | `{a}` | `{b}` |"));
            lead.push("|---|---|---|".into());
            lead.push(format!("| Says | {} | {} |", cell(&signals::first_sentence(&left.body, 180), 160), cell(&signals::first_sentence(&right.body, 180), 160)));
            lead.push(format!("| Recorded | {} | {} |", if left.date.is_empty() { "—" } else { &left.date }, if right.date.is_empty() { "—" } else { &right.date }));
            lead.push(format!("| Authority | {} | {} |", cell(&clean_field(&left.meta, "brain_source_authority"), 40), cell(&clean_field(&right.meta, "brain_source_authority"), 40)));
            lead.push(format!("| Source | {} | {} |", cell(&source_names(&left.meta), 80), cell(&source_names(&right.meta), 80)));
            lead.push(String::new());
        }
    }
    println!("{layout}\t{reason}");
    for reference in order {
        println!("{reference}");
    }
    if !section_out.is_empty() {
        let text = if lead.is_empty() { String::new() } else { format!("{}\n\n", lead.join("\n").trim_end()) };
        let _ = fs::write(&section_out, text);
    }
    if !footnote_out.is_empty() {
        let text = if foot.is_empty() { String::new() } else { format!("{}\n\n", foot.join("\n").trim_end()) };
        let _ = fs::write(&footnote_out, text);
    }
    0
}

trait CloneFields {
    fn cloned_fields(&self) -> Option<(Vec<(String, FieldValue)>, String)>;
}

impl CloneFields for Option<&LayoutInfo> {
    fn cloned_fields(&self) -> Option<(Vec<(String, FieldValue)>, String)> {
        self.map(|item| (item.meta.clone(), item.body.clone()))
    }
}
