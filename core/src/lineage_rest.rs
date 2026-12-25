//! Remaining lineage commands ported from lib/memory_lineage.py.

use crate::frontmatter::{self, FieldValue};
use crate::lineage::{self, BaseArgs};
use crate::signals::{self, Vault};
use crate::vault;
use crate::visibility::Caller;
use crate::visread;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "principal-visible-server" => principal_visible_server_cmd(args),
        "sources-meta" => sources_meta_cmd(args),
        "principal-visible" => principal_visible_cmd(args),
        "constraints" => constraints_cmd(args),
        "intention-patch" => intention_patch_cmd(args),
        "board" => board_cmd(args),
        "observe" => observe_cmd(args),
        "retract-source-plan" => crate::lineage_retract::retract_source_plan_cmd(args),
        "retract-source-strip" => crate::lineage_retract::retract_source_strip_cmd(args),
        "retract-finish" => crate::lineage_retract::retract_finish_cmd(args),
        "pack-extras" => crate::lineage_pack::pack_extras_cmd(args),
        "brief-extras" => brief_extras_cmd(args),
        "ruled-out" => ruled_out_cmd(args),
        "disputed" => crate::lineage_more::disputed_cmd(args),
        "recall-extras" => recall_extras_cmd(args),
        "forgotten" => crate::lineage_more::forgotten_cmd(args),
        "health" => crate::lineage_health::health_cmd(args),
        "capture-tag" => crate::lineage_more::capture_tag_cmd(args),
        "attempts" => crate::lineage_more::attempts_cmd(args),
        "attempt-meta" => crate::lineage_more::attempt_meta_cmd(args),
        "reattach" => crate::lineage_more::reattach_cmd(args),
        "belief-check" => crate::lineage_more::belief_check_cmd(args),
        "forget-neighbours" => crate::lineage_more::forget_neighbours_cmd(args),
        "handover" => crate::lineage_more::handover_cmd(args),
        "speaker-turns" => crate::lineage_more::speaker_turns_cmd(args),
        "history-states" => crate::lineage_more::history_states_cmd(args),
        "first-seen" => crate::lineage_more::first_seen_cmd(args),
        "current-filter" => crate::lineage_more::current_filter_cmd(args),
        "flip-flop" => crate::lineage_more::flip_flop_cmd(args),
        "superseded-match" => crate::lineage_more::superseded_match_cmd(args),
        "pack-layout" => crate::lineage_pack::pack_layout_cmd(args),
        "namesake-screen" => crate::lineage_more::namesake_screen_cmd(args),
        "namesake-labels" => crate::lineage_more::namesake_labels_cmd(args),
        "quote-check" => crate::lineage_more::quote_check_cmd(args),
        "relaxes-safeguard" => crate::lineage_more::relaxes_safeguard_cmd(args),
        "historical-sufficiency" => crate::lineage_more::historical_sufficiency_cmd(args),
        _ => 64,
    }
}

pub(crate) fn principal_visible_file(path: &Path, principal: &str) -> bool {
    let strict = env::var("MEMTHENA_STRICT_PRINCIPAL").unwrap_or_default() == "1";
    let owner = env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default();
    let agent = env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default();
    let caller = Caller { principal, strict, owner: &owner, agent: &agent };
    match fs::read(path) {
        Ok(raw) => visread::file_visible(&raw, &caller),
        Err(_) => false,
    }
}

pub(crate) fn supporting_visible(vault: &Vault, path: &Path) -> bool {
    if vault.resolver.principal.is_empty() {
        return true;
    }
    principal_visible_file(path, &vault.resolver.principal)
}

pub(crate) fn split_frontmatter(path: &Path) -> Result<(Vec<(String, FieldValue)>, String), String> {
    let raw = fs::read(path).map_err(|err| err.to_string())?;
    if std::str::from_utf8(&raw).is_err() {
        return Err("not valid UTF-8".into());
    }
    let doc = frontmatter::parse_bytes(&raw).map_err(|err| err.to_string())?;
    let mut fields = doc.fields;
    signals::normalize_yaml_timestamps(&raw, &mut fields);
    Ok((fields, doc.body))
}

pub(crate) fn field<'a>(fields: &'a [(String, FieldValue)], name: &str) -> Option<&'a FieldValue> {
    Vault::field(fields, name)
}

pub(crate) fn clean_field(fields: &[(String, FieldValue)], name: &str) -> String {
    signals::clean(field(fields, name))
}

pub(crate) fn as_list(value: Option<&FieldValue>) -> Vec<FieldValue> {
    match value {
        None | Some(FieldValue::Null) => Vec::new(),
        Some(FieldValue::Text(text)) if text.is_empty() => Vec::new(),
        Some(FieldValue::List(items)) if items.is_empty() => Vec::new(),
        Some(FieldValue::List(items)) => items.clone(),
        Some(other) => vec![other.clone()],
    }
}

pub(crate) fn date_of(micros: i64) -> String {
    signals::iso(Some(micros)).chars().take(10).collect()
}

pub(crate) fn days_between(later: i64, earlier: i64) -> i64 {
    (later - earlier).div_euclid(86_400_000_000)
}

pub(crate) fn parse_now(base: &BaseArgs) -> Result<i64, i32> {
    match signals::now_from(&base.now) {
        Ok(now) => Ok(now),
        Err(message) => {
            eprintln!("{message}");
            Err(1)
        }
    }
}

pub(crate) fn require_project(base: &BaseArgs) -> Result<(), i32> {
    if base.project.is_empty() {
        Err(2)
    } else {
        Ok(())
    }
}

pub(crate) fn vault_of(base: &BaseArgs) -> Vault {
    Vault::new(&base.project, &base.principal)
}

fn principal_visible_cmd(args: &[String]) -> i32 {
    let mut principal = "-".to_string();
    let mut path = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" => {
                print!("usage: memory_lineage.py principal-visible [-h] [--principal PRINCIPAL] --path\n                                           PATH\n\noptions:\n  -h, --help            show this help message and exit\n  --principal PRINCIPAL\n  --path PATH\n");
                return 0;
            }
            "--principal" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                principal = value.clone();
                index += 2;
            }
            "--path" => {
                let Some(value) = args.get(index + 1) else { return 2; };
                path = Some(value.clone());
                index += 2;
            }
            _ => return 2,
        }
    }
    let Some(path) = path else { return 2; };
    if principal == "-" {
        principal.clear();
    }
    let answer = if principal_visible_file(Path::new(&path), &principal) { "1" } else { "0" };
    println!("{answer}");
    0
}

fn sources_meta_cmd(args: &[String]) -> i32 {
    let mut project = None;
    let mut list = None;
    let mut index_home = String::new();
    let mut view_version = String::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--project-dir" => {
                project = args.get(index + 1).cloned();
                index += 2;
            }
            "--list" => {
                list = args.get(index + 1).cloned();
                index += 2;
            }
            "--index-home" => {
                index_home = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--view-version" => {
                view_version = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            _ => return 2,
        }
    }
    let (Some(project), Some(list)) = (project, list) else { return 2; };
    let project_path = PathBuf::from(&project);
    let home = if index_home.is_empty() { project_path.clone() } else { PathBuf::from(&index_home) };
    let Ok(raw) = fs::read(&list) else { return 1; };
    let mut out = Vec::new();
    for line in raw.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        let path = PathBuf::from(os_decode(line));
        let Some(rel) = vault::vault_rel(&project_path, &path) else { return 1; };
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let digest = name.split_once('-').map(|(left, _)| left).unwrap_or(&name).to_string();
        let mut view = format!("indexes/evidence-text/{digest}-{view_version}.txt");
        if !home.join(&view).is_file() {
            view.clear();
        }
        let mut principal = String::new();
        let mut observed = String::new();
        let mut title = String::new();
        let ambiguous = if path.is_symlink() {
            true
        } else {
            match fs::read(&path) {
                Ok(bytes) => {
                    if std::str::from_utf8(&bytes).is_err() {
                        true
                    } else {
                        let (amb, doc) = visread::sources_header(&bytes);
                        if amb {
                            true
                        } else {
                            principal = sources_meta_field(doc.get("brain_principal"));
                            let audience = sources_meta_field(doc.get("brain_audience"));
                            let share = sources_meta_field(doc.get("brain_share_scope"));
                            if !audience.is_empty() || share == "this-owner" || share == "this-agent" {
                                principal = "*".into();
                            }
                            observed = sources_meta_field(doc.get("brain_observed_at"));
                            title = sources_meta_field(doc.get("title"));
                            false
                        }
                    }
                }
                Err(_) => true,
            }
        };
        if ambiguous {
            principal = "*".into();
            observed.clear();
            title.clear();
        }
        let fields = [rel, principal, observed, title, view, digest.to_string()];
        let cleaned: Vec<String> = fields.iter().map(|item| item.replace(['\t', '\r', '\n'], " ")).collect();
        out.extend_from_slice(cleaned.join("\t").as_bytes());
        out.push(b'\n');
    }
    let _ = io::stdout().write_all(&out);
    0
}

fn sources_meta_field(value: Option<&FieldValue>) -> String {
    match value {
        None => String::new(),
        Some(FieldValue::Bool(flag)) => if *flag { "true".into() } else { "false".into() },
        Some(FieldValue::List(items)) => items.iter().map(python_str).collect::<Vec<_>>().join(","),
        Some(other) => python_str(other).trim().to_string(),
    }
}

fn python_str(value: &FieldValue) -> String {
    match value {
        FieldValue::Null => "None".into(),
        FieldValue::Bool(true) => "True".into(),
        FieldValue::Bool(false) => "False".into(),
        FieldValue::Int(n) => n.to_string(),
        FieldValue::Real(text) | FieldValue::Text(text) => text.clone(),
        other => other.as_text(),
    }
}

fn os_decode(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

fn principal_visible_server_cmd(args: &[String]) -> i32 {
    let mut fifo_dir = String::new();
    let mut owner_pid = 0i32;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--fifo-dir" => {
                fifo_dir = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--owner-pid" => {
                owner_pid = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(0);
                index += 2;
            }
            _ => return 2,
        }
    }
    let mut in_file = None;
    if !fifo_dir.is_empty() {
        in_file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_RDWR).open(Path::new(&fifo_dir).join("in")).ok();
    }
    principal_visible_serve(owner_pid, in_file.as_mut());
    if let Some(name) = Path::new(&fifo_dir).file_name().and_then(|item| item.to_str()) {
        if name.starts_with("memthena-pv.") {
            let _ = fs::remove_dir_all(&fifo_dir);
        }
    }
    0
}

fn principal_visible_serve(owner_pid: i32, fifo: Option<&mut fs::File>) {
    let parent = unsafe { libc::getppid() };
    let stdin = io::stdin();
    let fd = if let Some(file) = fifo.as_ref() {
        file.as_raw_fd()
    } else {
        stdin.as_raw_fd()
    };
    let mut pending = Vec::new();
    let mut idle = 0.0f64;
    let mut buf = [0u8; 65536];
    loop {
        match read_ready(fd, &mut buf) {
            Ready::Timeout => {
                idle += 0.25;
                if idle >= 900.0 || !pv_owner_alive(owner_pid, parent) {
                    return;
                }
            }
            Ready::Eof => return,
            Ready::Data(n) => {
                idle = 0.0;
                pending.extend_from_slice(&buf[..n]);
                while let Some(pos) = pending.iter().position(|byte| *byte == b'\n') {
                    let raw: Vec<u8> = pending.drain(..=pos).collect();
                    let line = &raw[..raw.len() - 1];
                    let (nonce, answer) = visible_answer(line);
                    let reply = match nonce {
                        Some(nonce) => format!("{nonce}\t{answer}\n"),
                        None => format!("{answer}\n"),
                    };
                    if io::stdout().write_all(reply.as_bytes()).is_err() || io::stdout().flush().is_err() {
                        return;
                    }
                }
                if !pv_owner_alive(owner_pid, parent) {
                    return;
                }
            }
        }
    }
}

enum Ready {
    Timeout,
    Eof,
    Data(usize),
}

fn read_ready(fd: i32, buf: &mut [u8]) -> Ready {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let rc = unsafe { libc::poll(&mut pfd, 1, 250) };
    if rc == 0 {
        return Ready::Timeout;
    }
    if rc < 0 {
        return Ready::Timeout;
    }
    let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    if n == 0 {
        Ready::Eof
    } else if n < 0 {
        Ready::Timeout
    } else {
        Ready::Data(n as usize)
    }
}

fn visible_answer(raw: &[u8]) -> (Option<String>, &'static str) {
    let mut answer = "0";
    let mut nonce = None;
    let parts: Vec<&[u8]> = raw.split(|byte| *byte == b'\t').collect();
    let fields = if parts.len() == 6 {
        nonce = Some(os_decode(parts[0]));
        &parts[1..]
    } else if parts.len() == 5 {
        &parts[..]
    } else {
        return (nonce, "0");
    };
    if fields.len() != 5 {
        return (nonce, "0");
    }
    let mut principal = os_decode(fields[0]);
    let strict = os_decode(fields[1]);
    let owner = os_decode(fields[2]);
    let agent = os_decode(fields[3]);
    let path = os_decode(fields[4]);
    if principal == "-" {
        principal.clear();
    }
    if owner == "-" {
        env::remove_var("MEMTHENA_OWNER_PRINCIPAL");
    } else {
        env::set_var("MEMTHENA_OWNER_PRINCIPAL", owner);
    }
    if agent == "-" {
        env::remove_var("MEMTHENA_AGENT_IDENTITY");
    } else {
        env::set_var("MEMTHENA_AGENT_IDENTITY", agent);
    }
    env::set_var("MEMTHENA_STRICT_PRINCIPAL", if strict == "1" { "1" } else { "0" });
    if principal_visible_file(Path::new(&path), &principal) {
        answer = "1";
    }
    (nonce, answer)
}

fn pv_owner_alive(owner_pid: i32, parent_pid: i32) -> bool {
    if unsafe { libc::getppid() } != parent_pid {
        return false;
    }
    if owner_pid > 0 {
        let rc = unsafe { libc::kill(owner_pid, 0) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return false;
            }
        }
        if let Ok(stat) = fs::read_to_string(format!("/proc/{owner_pid}/stat")) {
            if let Some((_, rest)) = stat.rsplit_once(')') {
                if rest.split_whitespace().next() == Some("Z") {
                    return false;
                }
            }
        }
    }
    true
}

pub(crate) fn parse_applies_context(value: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for clause in value.split(';') {
        let (key, sep, val) = match clause.split_once('=') {
            Some((key, val)) => (key, true, val),
            None => (clause, false, ""),
        };
        let mapped = match key.trim().to_lowercase().as_str() {
            "project" => "project",
            "host" => "host",
            "task" | "task_type" => "task",
            _ => "",
        };
        if sep && !mapped.is_empty() && !val.trim().is_empty() {
            out.insert(mapped.to_string(), val.trim().to_string());
        }
    }
    out
}

pub(crate) fn applies_when_ok(value: Option<&FieldValue>, context: Option<&HashMap<String, String>>, relaxes: Option<&FieldValue>) -> bool {
    let Some(context) = context else { return true; };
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
        let (key, sep, want) = match clause.split_once('=') {
            Some((key, want)) => (key, true, want),
            None => (clause, false, ""),
        };
        let mapped = match key.trim().to_lowercase().as_str() {
            "project" => "project",
            "host" => "host",
            "task" | "task_type" => "task",
            _ => "",
        };
        if !sep || mapped.is_empty() || want.trim().is_empty() {
            bad = true;
            continue;
        }
        let mut have = context.get(mapped).cloned().unwrap_or_default().trim().to_string();
        if mapped == "host" && matches!(have.to_lowercase().as_str(), "generic" | "mcp" | "unknown") {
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
        eprintln!("memthena: warning: malformed brain_applies_when {text:?} (shown anyway)");
    }
    true
}

pub(crate) fn relaxes_flag(value: Option<&FieldValue>) -> bool {
    matches!(signals::clean(value).trim().trim_matches(|ch| ch == '"' || ch == '\'').to_lowercase().as_str(), "true" | "yes" | "1")
}

fn safeguard_task_scope(text: &str) -> Vec<String> {
    let mut tasks = Vec::new();
    for clause in text.trim().trim_matches(|ch| ch == '"' || ch == '\'').split(';') {
        let Some((key, want)) = clause.split_once('=') else { continue; };
        let mapped = match key.trim().to_lowercase().as_str() {
            "task" | "task_type" => "task",
            _ => "",
        };
        if mapped != "task" {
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
    let have = context.get("task").cloned().unwrap_or_default().trim().to_lowercase();
    if have.is_empty() || !tasks.iter().any(|item| item.to_lowercase() == have) {
        return false;
    }
    for clause in text.trim().trim_matches(|ch| ch == '"' || ch == '\'').split(';') {
        let Some((key, want)) = clause.split_once('=') else { continue; };
        let mapped = match key.trim().to_lowercase().as_str() {
            "project" => "project",
            "host" => "host",
            "task" | "task_type" => "task",
            _ => "",
        };
        if mapped.is_empty() || mapped == "task" {
            continue;
        }
        let wanted: HashSet<String> = want.split(',').map(|item| item.trim().to_lowercase()).filter(|item| !item.is_empty()).collect();
        let mut value = context.get(mapped).cloned().unwrap_or_default().trim().to_lowercase();
        if mapped == "host" && matches!(value.as_str(), "generic" | "mcp" | "unknown") {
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

pub(crate) struct ConstraintRow {
    pub(crate) kind: String,
    pub(crate) reference: String,
    pub(crate) title: String,
    pub(crate) text: String,
}

pub(crate) fn constraint_rows(vault: &mut Vault, now: i64, applies: Option<&HashMap<String, String>>) -> Vec<ConstraintRow> {
    let stored = lineage::active_labels(vault);
    let mut rows = Vec::new();
    for path in vault.semantic_files() {
        if !vault.eligible(&path, now, false) {
            continue;
        }
        let fields = vault.meta(&path).to_vec();
        if !applies_when_ok(field(&fields, "brain_applies_when"), applies, field(&fields, "brain_relaxes_safeguard")) {
            continue;
        }
        let rel = vault.rel(&path);
        let mut kind = clean_field(&fields, "brain_constraint");
        if let Some(labels) = stored.get(&rel) {
            for label in labels.keys() {
                if let Some(rest) = label.strip_prefix("constraint:") {
                    kind = rest.to_string();
                }
            }
        }
        if matches!(kind.as_str(), "prohibition" | "non-amplification" | "commitment") {
            rows.push(ConstraintRow {
                kind,
                reference: rel,
                title: vault.title(&path),
                text: lineage::one(&signals::lead_sentences(&vault.body(&path), 200), 200),
            });
        }
    }
    for item in lineage::open_working(&vault.resolver.root, "") {
        if item.get("kind").map(String::as_str) == Some("constraint") {
            rows.push(ConstraintRow {
                kind: "prohibition".into(),
                reference: format!("working/{}", item.get("item_id").cloned().unwrap_or_default()),
                title: "Working constraint".into(),
                text: item.get("text").cloned().unwrap_or_default(),
            });
        }
    }
    rows.sort_by(|left, right| {
        let order = |kind: &str| match kind {
            "prohibition" => 0,
            "non-amplification" => 1,
            "commitment" => 2,
            _ => 9,
        };
        order(&left.kind).cmp(&order(&right.kind)).then(left.reference.cmp(&right.reference))
    });
    rows
}

pub(crate) fn constraints_due(turn: i64, every: i64) -> bool {
    turn > 0 && every > 0 && turn >= every && turn % every == 0
}

fn constraints_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut turn = 0i64;
    let mut every = 8i64;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--turn" => {
                turn = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(0);
                index += 2;
            }
            "--every" => {
                every = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(8);
                index += 2;
            }
            _ => return 2,
        }
    }
    if require_project(&base).is_err() {
        return 2;
    }
    let now = match parse_now(&base) {
        Ok(now) => now,
        Err(code) => return code,
    };
    let mut vault = vault_of(&base);
    let rows = constraint_rows(&mut vault, now, None);
    let due = if turn != 0 { constraints_due(turn, every) } else { true };
    println!("kind\tref\ttitle\ttext\t(due={})", if due { "true" } else { "false" });
    if due {
        for row in rows {
            println!("{}\t{}\t{}\t{}", row.kind, row.reference, row.title, row.text);
        }
    }
    0
}

fn intention_phase(fields: &[(String, FieldValue)], due: &str, now: i64, revisions: usize) -> String {
    let status = {
        let value = clean_field(fields, "brain_intention_status");
        if value.is_empty() { "open".into() } else { value }
    };
    if status == "done" || status == "cancelled" {
        return format!("decided-{status}");
    }
    if let Some(quiet) = signals::parse_time(field(fields, "brain_quiet_until")) {
        if quiet > now {
            return "quiet".into();
        }
    }
    if clean_field(fields, "brain_intention_once").to_lowercase() == "true" && !clean_field(fields, "brain_last_fired_at").is_empty() {
        return "quiet".into();
    }
    if !clean_field(fields, "brain_last_surfaced_at").is_empty() {
        return "proposed".into();
    }
    if !due.is_empty() {
        return "filtered-due".into();
    }
    if revisions > 0 { "revised".into() } else { "formed".into() }
}

pub(crate) fn patches(root: &Path, intention_id: &str) -> Vec<Vec<String>> {
    let path = root.join("intentions").join(format!("{intention_id}.patches.tsv"));
    if !path.is_file() || path.is_symlink() {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(&path) else { return Vec::new(); };
    text.lines().skip(1).filter(|line| !line.trim().is_empty()).map(|line| line.split('\t').map(str::to_string).collect()).collect()
}

fn intention_patch_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut intention_id = None;
    let mut patch = None;
    let mut old = String::new();
    let mut new = String::new();
    let mut reason = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--intention-id" => {
                intention_id = args.get(index + 1).cloned();
                index += 2;
            }
            "--patch" => {
                patch = args.get(index + 1).cloned();
                index += 2;
            }
            "--old" => {
                old = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--new" => {
                new = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--reason" => {
                reason = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            _ => return 2,
        }
    }
    let (Some(intention_id), Some(patch)) = (intention_id, patch) else { return 2; };
    if require_project(&base).is_err() {
        return 2;
    }
    if !matches!(patch.as_str(), "reschedule" | "override" | "cancel" | "quiet" | "decide") {
        return 2;
    }
    let now = match parse_now(&base) {
        Ok(now) => now,
        Err(code) => return code,
    };
    let root = PathBuf::from(vault::vault_real_python(Path::new(&base.project)));
    let dir = root.join("intentions");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(format!("{intention_id}.patches.tsv"));
    let new_file = !path.exists();
    let mut file = match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => file,
        Err(_) => return 1,
    };
    if new_file {
        let _ = writeln!(file, "recorded_at\tpatch\told\tnew\treason");
    }
    let _ = writeln!(file, "{}\t{}\t{}\t{}\t{}", signals::iso(Some(now)), patch, lineage::one(&old, 200), lineage::one(&new, 200), lineage::one(&reason, 200));
    println!("intention_patch={patch} intention_id={intention_id}");
    0
}

fn board_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut task = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--task" {
            task = args.get(index + 1).cloned().unwrap_or_default();
            index += 2;
        } else {
            return 2;
        }
    }
    if require_project(&base).is_err() {
        return 2;
    }
    let now = match parse_now(&base) {
        Ok(now) => now,
        Err(code) => return code,
    };
    let mut vault = vault_of(&base);
    let mut rows = Vec::new();
    for (path, fields) in vault.frontmatter_dir("intentions") {
        if clean_field(&fields, "type") != "Intention" {
            continue;
        }
        let scope = signals::ref_list(field(&fields, "brain_principal"));
        if !scope.is_empty() && !scope.iter().any(|item| item == &vault.resolver.principal) {
            continue;
        }
        let iid = {
            let value = clean_field(&fields, "brain_intention_id");
            if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
        };
        let status = {
            let value = clean_field(&fields, "brain_intention_status");
            if value.is_empty() { "open".into() } else { value }
        };
        let due = if status == "open" { signals::intention_due(&mut vault, &fields, now, &task, &[]) } else { String::new() };
        let revs = patches(&vault.resolver.root, &iid).len();
        rows.push((
            intention_phase(&fields, &due, now, revs),
            iid,
            format!("{}:{}", clean_field(&fields, "brain_trigger_kind"), clean_field(&fields, "brain_trigger_value")),
            revs,
            clean_field(&fields, "brain_intention_action"),
        ));
    }
    let order = ["filtered-due", "formed", "revised", "quiet", "decided-done", "decided-cancelled"];
    rows.sort_by(|left, right| {
        let rank = |phase: &str| order.iter().position(|item| *item == phase).unwrap_or(9);
        rank(&left.0).cmp(&rank(&right.0)).then(left.1.cmp(&right.1))
    });
    println!("phase\tid\ttrigger\trevisions\taction");
    for row in rows {
        println!("{}\t{}\t{}\t{}\t{}", row.0, row.1, row.2, row.3, row.4);
    }
    0
}

fn observe_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut within = 7.0f64;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--within-days" {
            within = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(7.0);
            index += 2;
        } else {
            return 2;
        }
    }
    if require_project(&base).is_err() {
        return 2;
    }
    let now = match parse_now(&base) {
        Ok(now) => now,
        Err(code) => return code,
    };
    let mut vault = vault_of(&base);
    println!("id\tdue_in_days\tobservation\tdetail");
    for (path, fields) in vault.frontmatter_dir("intentions") {
        let status = {
            let value = clean_field(&fields, "brain_intention_status");
            if value.is_empty() { "open".into() } else { value }
        };
        if clean_field(&fields, "type") != "Intention" || status != "open" {
            continue;
        }
        let scope = signals::ref_list(field(&fields, "brain_principal"));
        if !scope.is_empty() && !scope.iter().any(|item| item == &vault.resolver.principal) {
            continue;
        }
        let iid = {
            let value = clean_field(&fields, "brain_intention_id");
            if value.is_empty() { path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string() } else { value }
        };
        let kind = clean_field(&fields, "brain_trigger_kind");
        let value = clean_field(&fields, "brain_trigger_value");
        let observe_key = {
            let key = clean_field(&fields, "brain_intention_observe");
            if !key.is_empty() { key } else if kind == "state" { value.clone() } else { String::new() }
        };
        let mut days = "-".to_string();
        if kind == "date" {
            let Some(when) = signals::parse_time_text(&value) else { continue; };
            let delta = (when - now) as f64 / 86_400_000_000.0;
            if delta > within {
                continue;
            }
            days = format!("{:.1}", delta.max(0.0));
        }
        if !observe_key.is_empty() {
            let fp = signals::state_fingerprint(&mut vault, &observe_key, now);
            let baseline = clean_field(&fields, "brain_trigger_baseline");
            let obs = if fp == "none" { "state-none" } else if !baseline.is_empty() && fp != baseline { "state-changed" } else { "state-unchanged" };
            let holders: Vec<String> = lineage::state_rows(&mut vault, now).into_iter().filter(|row| row.key == observe_key).map(|row| row.reference).collect();
            println!("{iid}\t{days}\t{obs}\t{observe_key}: {}", if holders.is_empty() { "no current holder".into() } else { holders.join(", ") });
        } else if kind == "date" {
            println!("{iid}\t{days}\tupcoming\t{}", lineage::one(&clean_field(&fields, "brain_intention_action"), 120));
        }
    }
    0
}

fn brief_extras_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        return 2;
    }
    if require_project(&base).is_err() {
        return 2;
    }
    let root = PathBuf::from(vault::vault_real_python(Path::new(&base.project)));
    for item in lineage::open_working(&root, "").into_iter().take(6) {
        println!("- [{}] {} ({})", item.get("kind").cloned().unwrap_or_default(), item.get("text").cloned().unwrap_or_default(), item.get("item_id").cloned().unwrap_or_default());
    }
    0
}

const RULED_HEADER: &str = "event_id\trecorded_at\taction\titem_id\tprincipal\tscope\tapproach\treason\tevidence";

pub(crate) fn read_ruled(root: &Path) -> Vec<HashMap<String, String>> {
    let path = root.join("ruled-out").join("items.tsv");
    let names = ["event_id", "recorded_at", "action", "item_id", "principal", "scope", "approach", "reason", "evidence"];
    let mut rows = Vec::new();
    if path.is_file() && !path.is_symlink() {
        if let Ok(text) = fs::read_to_string(&path) {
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
        }
    }
    rows
}

pub(crate) fn open_ruled(vault: &Vault) -> Vec<HashMap<String, String>> {
    let mut items: HashMap<String, HashMap<String, String>> = HashMap::new();
    for row in read_ruled(&vault.resolver.root) {
        match row.get("action").map(String::as_str) {
            Some("add") => {
                items.insert(row.get("item_id").cloned().unwrap_or_default(), row);
            }
            Some("reopen") => {
                items.remove(row.get("item_id").map(String::as_str).unwrap_or(""));
            }
            _ => {}
        }
    }
    let mut visible: Vec<HashMap<String, String>> = items.into_values().filter(|item| {
        let scope = item.get("principal").map(String::as_str).unwrap_or("-");
        scope.is_empty() || scope == "-" || scope == vault.resolver.principal
    }).collect();
    visible.sort_by(|left, right| left.get("recorded_at").cmp(&right.get("recorded_at")).then(left.get("item_id").cmp(&right.get("item_id"))));
    visible
}

pub(crate) fn ruled_out_matches(vault: &mut Vault, task: &str, limit: usize) -> Vec<String> {
    let wanted: HashSet<String> = lineage::terms(task).into_iter().collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut scored = Vec::new();
    for item in open_ruled(vault) {
        let terms: HashSet<String> = lineage::terms(&format!("{} {}", item.get("scope").cloned().unwrap_or_default(), item.get("approach").cloned().unwrap_or_default())).into_iter().collect();
        let overlap = wanted.intersection(&terms).count();
        if !terms.is_empty() && overlap >= terms.len().min(2) {
            let evidence = item.get("evidence").cloned().unwrap_or_default();
            let extra = if evidence.is_empty() || evidence == "-" { String::new() } else { format!("; evidence `{evidence}`") };
            scored.push((overlap, item.get("recorded_at").cloned().unwrap_or_default(), format!("- {} — {} ({}; `{}`{})", item.get("approach").cloned().unwrap_or_default(), item.get("reason").cloned().unwrap_or_default(), item.get("recorded_at").cloned().unwrap_or_default().chars().take(10).collect::<String>(), item.get("item_id").cloned().unwrap_or_default(), extra)));
        }
    }
    let stored = lineage::active_labels(vault);
    for (reference, labels) in stored {
        if !labels.keys().any(|name| name == "ruled-out" || name.starts_with("ruled-out:")) {
            continue;
        }
        let Some(path) = vault.resolver.canonical_ref(&reference) else { continue; };
        if !vault.resolver.visible(&path, true) {
            continue;
        }
        let terms: HashSet<String> = lineage::terms(&vault.title(&path)).into_iter().collect();
        let overlap = wanted.intersection(&terms).count();
        if !terms.is_empty() && overlap >= terms.len().min(2) {
            if let Some((_, event)) = labels.iter().find(|(name, _)| name.split(':').next() == Some("ruled-out")) {
                scored.push((overlap, event.get("recorded_at").cloned().unwrap_or_default(), format!("- {} — {} (`{reference}`)", lineage::one(&vault.title(&path), 100), lineage::one(event.get("reason").map(String::as_str).unwrap_or(""), 160))));
            }
        }
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
    scored.into_iter().take(limit).map(|item| item.2).collect()
}

fn ruled_out_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut action = None;
    let mut approach = String::new();
    let mut reason = String::new();
    let mut scope = String::new();
    let mut evidence = String::new();
    let mut item = String::new();
    let mut task = String::new();
    let mut limit = 5usize;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        match args[index].as_str() {
            "--action" => { action = args.get(index + 1).cloned(); index += 2; }
            "--approach" => { approach = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--reason" => { reason = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--scope" => { scope = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--evidence" => { evidence = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--item" => { item = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--task" => { task = args.get(index + 1).cloned().unwrap_or_default(); index += 2; }
            "--limit" => { limit = args.get(index + 1).and_then(|value| value.parse().ok()).unwrap_or(5); index += 2; }
            "--json" => { json = true; index += 1; }
            _ => return 2,
        }
    }
    let Some(action) = action else { return 2; };
    if require_project(&base).is_err() { return 2; }
    let now = match parse_now(&base) { Ok(now) => now, Err(code) => return code };
    let mut vault = vault_of(&base);
    if action == "list" {
        let items = open_ruled(&vault);
        if !task.is_empty() {
            println!("{}", ruled_out_matches(&mut vault, &task, limit).join("\n"));
            return 0;
        }
        if json {
            let mut out = String::from("{\"status\":\"ok\",\"items\":[");
            for (i, row) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                out.push('{');
                for (j, key) in ["event_id", "recorded_at", "action", "item_id", "principal", "scope", "approach", "reason", "evidence"].iter().enumerate() {
                    if j > 0 { out.push(','); }
                    lineage::json_string(key, &mut out);
                    out.push(':');
                    lineage::json_string(row.get(*key).map(String::as_str).unwrap_or(""), &mut out);
                }
                out.push('}');
            }
            out.push_str("]}");
            println!("{out}");
            return 0;
        }
        println!("item_id\trecorded_at\tscope\tapproach\treason\tevidence");
        for row in items {
            println!("{}\t{}\t{}\t{}\t{}\t{}", row.get("item_id").cloned().unwrap_or_default(), row.get("recorded_at").cloned().unwrap_or_default(), row.get("scope").cloned().unwrap_or_default(), row.get("approach").cloned().unwrap_or_default(), row.get("reason").cloned().unwrap_or_default(), row.get("evidence").cloned().unwrap_or_default());
        }
        return 0;
    }
    let stamp = signals::iso(Some(now));
    let item_id;
    let fields;
    if action == "add" {
        if approach.trim().is_empty() || reason.trim().is_empty() {
            eprintln!("ruled-out add needs --approach and --reason");
            return 64;
        }
        item_id = format!("ro_{}", &lineage::sha(&format!("{}|{}|{}", scope, approach, base.principal))[..12]);
        if open_ruled(&vault).iter().any(|row| row.get("item_id") == Some(&item_id)) {
            println!("ruled-out=unchanged item_id={item_id}");
            return 0;
        }
        fields = vec![stamp, "add".into(), item_id.clone(), nonempty_or(lineage::one(&base.principal, 80), "-"), nonempty_or(lineage::one(&scope, 200), "-"), lineage::one(&approach, 240), lineage::one(&reason, 300), nonempty_or(lineage::one(&evidence, 200), "-")];
    } else if action == "reopen" {
        if !open_ruled(&vault).iter().any(|row| row.get("item_id").map(String::as_str) == Some(item.as_str())) {
            eprintln!("ruled-out item is not active: {item}");
            return 65;
        }
        item_id = item;
        fields = vec![stamp, "reopen".into(), item_id.clone(), nonempty_or(lineage::one(&base.principal, 80), "-"), "-".into(), "-".into(), lineage::one(if reason.is_empty() { "reopened" } else { &reason }, 300), "-".into()];
    } else {
        return 2;
    }
    let path = vault.resolver.root.join("ruled-out").join("items.tsv");
    let _ = fs::create_dir_all(path.parent().unwrap());
    let new_file = !path.exists();
    let mut file = match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => file,
        Err(_) => return 1,
    };
    if new_file {
        let _ = writeln!(file, "{RULED_HEADER}");
    }
    let event = format!("{}\t{}", lineage::sha(&fields.join("|")).chars().take(16).collect::<String>(), fields.join("\t"));
    let _ = writeln!(file, "{event}");
    println!("ruled-out={action} item_id={item_id}");
    0
}

fn nonempty_or(value: String, fallback: &str) -> String {
    if value.is_empty() { fallback.to_string() } else { value }
}

fn recall_extras_cmd(args: &[String]) -> i32 {
    let mut base = BaseArgs { project: String::new(), principal: String::new(), now: String::new() };
    let mut task = String::new();
    let mut index = 0;
    while index < args.len() {
        match lineage::take_base(args, &mut index, &mut base) {
            Some(true) => continue,
            None => return 2,
            Some(false) => {}
        }
        if args[index] == "--task" {
            task = args.get(index + 1).cloned().unwrap_or_default();
            index += 2;
        } else {
            return 2;
        }
    }
    if require_project(&base).is_err() { return 2; }
    let root = PathBuf::from(vault::vault_real_python(Path::new(&base.project)));
    if lineage::terms(&task).is_empty()
        || (!read_ruled(&root).iter().any(|row| row.get("action").map(String::as_str) == Some("add"))
            && !lineage::read_ledger(&root).iter().any(|row| {
                let label = row.get("label").map(String::as_str).unwrap_or("");
                label == "ruled-out" || label.starts_with("ruled-out:")
            }))
    {
        return 0;
    }
    let mut vault = vault_of(&base);
    let lines = ruled_out_matches(&mut vault, &task, 4);
    if !lines.is_empty() {
        println!("\n### Already ruled out — do not retry without new evidence\n");
        println!("{}", lines.join("\n"));
    }
    0
}
