//! OKF write commands that rewrite a record: retire, move, add-verification.

use crate::frontmatter::{self, FieldValue};
use crate::visibility;
use crate::yamldump;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub fn run(command: &str, args: &[String]) -> i32 {
    match command {
        "retire" => retire(args),
        "move" => move_concept(args),
        "add-verification" => add_verification(args),
        _ => 64,
    }
}

fn retire(args: &[String]) -> i32 {
    let mut file = None;
    let mut superseded = String::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--file" => {
                file = args.get(index + 1).cloned();
                index += 2;
            }
            "--superseded-by" => {
                superseded = args.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            _ => return usage(),
        }
    }
    let Some(file) = file else {
        return usage();
    };
    let path = PathBuf::from(&file);
    let mut doc = match load(&path) {
        Ok(doc) => doc,
        Err(err) => return fail(&err),
    };
    set_field(&mut doc.fields, "status", FieldValue::Text("deprecated".into()));
    if !superseded.is_empty() {
        set_field(&mut doc.fields, "superseded_by", FieldValue::Text(superseded.clone()));
    }
    if let Err(err) = dump_document(&path, &doc.fields, &doc.body) {
        return fail(&err);
    }
    println!(
        "retired={} superseded_by={}",
        path.display(),
        if superseded.is_empty() { "none" } else { superseded.as_str() }
    );
    0
}

fn move_concept(args: &[String]) -> i32 {
    let mut bundle = None;
    let mut source = None;
    let mut dest = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--bundle" => {
                bundle = args.get(index + 1).cloned();
                index += 2;
            }
            "--source" => {
                source = args.get(index + 1).cloned();
                index += 2;
            }
            "--dest" => {
                dest = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return usage(),
        }
    }
    let (Some(bundle), Some(source), Some(dest)) = (bundle, source, dest) else {
        return usage();
    };
    let root = abspath(&bundle);
    let src = abspath(&source);
    let dst = abspath(&dest);
    if !inside_bundle(&src, &root) || !inside_bundle(&dst, &root) {
        return fail("move source and dest must be inside bundle root");
    }
    if let Err(err) = refuse_symlink(&src).and_then(|_| refuse_symlink(&dst)) {
        return fail(&err);
    }
    if dst.exists() || dst.symlink_metadata().is_ok() {
        return fail(&format!("move destination already exists: {}", dst.display()));
    }
    let raw = match fs::read(&src) {
        Ok(raw) => raw,
        Err(err) => return fail(&io_error(&src, err)),
    };
    let text = match String::from_utf8(raw.clone()) {
        Ok(text) => text,
        Err(_) => return fail("not valid UTF-8"),
    };
    let doc = match frontmatter::parse_bytes(&raw) {
        Ok(doc) => doc,
        Err(err) => return fail(&err.to_string()),
    };
    if let Some(parent) = dst.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return fail(&err.to_string());
        }
    }
    if let Err(err) = dump_document(&dst, &doc.fields, &doc.body) {
        return fail(&err);
    }
    let new_rel = format!("/{}", dst.strip_prefix(&root).unwrap_or(&dst).to_string_lossy().replace('\\', "/"));
    let title = match field(&doc.fields, "title") {
        Some(FieldValue::Text(text)) => text.clone(),
        Some(other) => other.as_text(),
        None => src.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    let concept_type = match field(&doc.fields, "type") {
        Some(value) => value.clone(),
        None => FieldValue::Text("Reference".into()),
    };
    let mut stub = vec![
        ("type".into(), concept_type),
        ("title".into(), FieldValue::Text(title.clone())),
        ("status".into(), FieldValue::Text("deprecated".into())),
        ("superseded_by".into(), FieldValue::Text(new_rel.clone())),
    ];
    for key in ["brain_project_id", "brain_schema_version"] {
        if let Some(value) = field(&doc.fields, key) {
            stub.push((key.into(), value.clone()));
        }
    }
    for key in [
        "brain_owner_only",
        "brain_principal",
        "brain_audience",
        "brain_share_scope",
        "brain_share_owner",
        "brain_share_agent",
        "brain_sensitivity",
        "sensitivity",
        "brain_origin",
    ] {
        if let Some(value) = field(&doc.fields, key) {
            stub.push((key.into(), value.clone()));
        }
    }
    let owner_only = field(&stub, "brain_owner_only").map(owner_only_flag).unwrap_or(false);
    if visibility::secret_bearing(text.as_bytes()) && !owner_only {
        set_field(&mut stub, "brain_owner_only", FieldValue::Bool(true));
    }
    let stub_body = format!("Moved to [{title}]({new_rel}).\n");
    if let Err(err) = dump_document(&src, &stub, &stub_body) {
        return fail(&err);
    }
    println!("moved source={} dest={} superseded_by={new_rel}", src.display(), dst.display());
    0
}

fn add_verification(args: &[String]) -> i32 {
    let mut file = None;
    let mut by = None;
    let mut at = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--file" => {
                file = args.get(index + 1).cloned();
                index += 2;
            }
            "--by" => {
                by = args.get(index + 1).cloned();
                index += 2;
            }
            "--at" => {
                at = args.get(index + 1).cloned();
                index += 2;
            }
            _ => return usage(),
        }
    }
    let (Some(file), Some(by), Some(at)) = (file, by, at) else {
        return usage();
    };
    let path = PathBuf::from(&file);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => return fail(&io_error(&path, err)),
    };
    let doc = match frontmatter::parse_text(&text, text.as_bytes().to_vec()) {
        Ok(doc) => doc,
        Err(err) => return fail(&err.to_string()),
    };
    let lines: Vec<&str> = split_keep(&text);
    if lines.is_empty() || lines[0].trim_end_matches(['\r', '\n']) != "---" {
        return fail("missing frontmatter");
    }
    let Some(end) = lines.iter().enumerate().skip(1).find(|(_, line)| line.trim_end_matches(['\r', '\n']) == "---").map(|(i, _)| i) else {
        return fail("unterminated frontmatter");
    };
    let mut kept = Vec::new();
    match field(&doc.fields, "verified") {
        Some(FieldValue::List(items)) => {
            for item in items {
                if let Some(event) = event_text(item) {
                    kept.push(event);
                }
            }
        }
        Some(item) => {
            if let Some(event) = event_text(item) {
                kept.push(event);
            }
        }
        None => {}
    }
    kept.push(format!("{{by: {}, at: {}}}", json_string(&by), json_string(&at)));
    let verified_line = format!("verified: [{}]\n", kept.join(", "));
    let mut header = String::new();
    let mut index = 1;
    let mut inserted = false;
    while index < end {
        let line = lines[index];
        if line.starts_with("verified:") {
            index += 1;
            while index < end && starts_cont(lines[index]) && !lines[index].starts_with("---") {
                index += 1;
            }
            header.push_str(&verified_line);
            inserted = true;
            continue;
        }
        header.push_str(line);
        index += 1;
    }
    if !inserted {
        header.push_str(&verified_line);
    }
    let mut out = String::new();
    out.push_str(lines[0]);
    out.push_str(&header);
    for line in &lines[end..] {
        out.push_str(line);
    }
    let check = match frontmatter::parse_text(&out, out.as_bytes().to_vec()) {
        Ok(doc) => doc,
        Err(_) => return fail("verification rewrite changed other fields"),
    };
    if field(&check.fields, "verified").is_none() || without_verified(&check.fields) != without_verified(&doc.fields) {
        return fail("verification rewrite changed other fields");
    }
    if let Err(err) = atomic_write(&path, out.as_bytes()) {
        return fail(&err);
    }
    println!("{at}");
    0
}

struct Loaded {
    fields: Vec<(String, FieldValue)>,
    body: String,
}

fn load(path: &Path) -> Result<Loaded, String> {
    let raw = fs::read(path).map_err(|err| io_error(path, err))?;
    let doc = frontmatter::parse_bytes(&raw).map_err(|err| err.to_string())?;
    Ok(Loaded { fields: doc.fields, body: doc.body })
}

pub fn dump_document(path: &Path, fields: &[(String, FieldValue)], body: &str) -> Result<(), String> {
    let mut text = String::from("---\n");
    text.push_str(&yamldump::safe_dump(fields));
    text.push_str("---\n");
    text.push_str(body);
    atomic_write(path, text.as_bytes())
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_symlink(path)?;
    let mode = fs::metadata(path).ok().map(|meta| meta.permissions().mode() & 0o777);
    let parent = path.parent().unwrap_or(Path::new("."));
    let tmp = parent.join(format!(".{}.{:x}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("okf"), std::process::id()));
    // mkstemp parity: a new file is 0600. Restore the previous mode only when
    // the destination already existed. Set the mode explicitly so umask cannot
    // leave a moved owner-only record world-readable.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|err| err.to_string())?;
    file.write_all(bytes).map_err(|err| err.to_string())?;
    drop(file);
    let final_mode = mode.unwrap_or(0o600);
    if let Err(err) = fs::set_permissions(&tmp, fs::Permissions::from_mode(final_mode)) {
        let _ = fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        err.to_string()
    })
}

fn refuse_symlink(path: &Path) -> Result<(), String> {
    if path.symlink_metadata().map(|meta| meta.file_type().is_symlink()).unwrap_or(false) {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        return Err(format!("refusing to read or write through symlink: {name}"));
    }
    Ok(())
}

fn set_field(fields: &mut Vec<(String, FieldValue)>, key: &str, value: FieldValue) {
    if let Some(slot) = fields.iter_mut().find(|(name, _)| name == key) {
        slot.1 = value;
    } else {
        fields.push((key.to_string(), value));
    }
}

fn field<'a>(fields: &'a [(String, FieldValue)], key: &str) -> Option<&'a FieldValue> {
    fields.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

fn owner_only_flag(value: &FieldValue) -> bool {
    let text = match value {
        FieldValue::Text(text) => text.clone(),
        FieldValue::Bool(true) => "true".into(),
        FieldValue::Bool(false) => "false".into(),
        other => other.as_text(),
    };
    text.trim().trim_matches(|c| c == '"' || c == '\'').trim().eq_ignore_ascii_case("true")
}

fn event_text(value: &FieldValue) -> Option<String> {
    let FieldValue::Map(fields) = value else {
        return None;
    };
    let by = match field(fields, "by") {
        Some(FieldValue::Text(text)) => text.clone(),
        _ => return None,
    };
    let at = field(fields, "at").map(scalar_text).unwrap_or_default();
    Some(format!("{{by: {}, at: {}}}", json_string(&by), json_string(&at)))
}

fn scalar_text(value: &FieldValue) -> String {
    match value {
        FieldValue::Null => String::new(),
        FieldValue::Bool(true) => "true".into(),
        FieldValue::Bool(false) => "false".into(),
        FieldValue::Int(n) => n.to_string(),
        FieldValue::Real(text) | FieldValue::Text(text) => text.clone(),
        FieldValue::List(_) | FieldValue::Map(_) => json_compact(value),
    }
}

fn json_compact(value: &FieldValue) -> String {
    match value {
        FieldValue::Null => "null".into(),
        FieldValue::Bool(true) => "true".into(),
        FieldValue::Bool(false) => "false".into(),
        FieldValue::Int(n) => n.to_string(),
        FieldValue::Real(text) | FieldValue::Text(text) => json_string(text),
        FieldValue::List(items) => format!("[{}]", items.iter().map(json_compact).collect::<Vec<_>>().join(",")),
        FieldValue::Map(fields) => format!(
            "{{{}}}",
            fields.iter().map(|(key, item)| format!("{}:{}", json_string(key), json_compact(item))).collect::<Vec<_>>().join(",")
        ),
    }
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || !c.is_ascii() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn without_verified(fields: &[(String, FieldValue)]) -> Vec<(String, String)> {
    fields
        .iter()
        .filter(|(key, _)| key != "verified")
        .map(|(key, value)| (key.clone(), format!("{value:?}")))
        .collect()
}

fn split_keep(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if ch == '\n' {
            lines.push(&text[start..=index]);
            start = index + 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn starts_cont(line: &str) -> bool {
    matches!(line.chars().next(), Some(' ' | '\t' | '-'))
}

fn abspath(path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path)
    }
}

fn inside_bundle(candidate: &Path, root: &Path) -> bool {
    let Ok(root_real) = fs::canonicalize(root) else {
        return false;
    };
    let cand_real = realpath_missing(candidate);
    cand_real == root_real || cand_real.starts_with(root_real.join(""))
}

fn realpath_missing(path: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(path) {
        return real;
    }
    let mut current = path.to_path_buf();
    let mut tail = Vec::new();
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(real) = fs::canonicalize(parent) {
            let mut out = real;
            for name in tail.into_iter().rev() {
                out.push(name);
            }
            return out;
        }
        current = parent.to_path_buf();
    }
    path.to_path_buf()
}

fn io_error(path: &Path, err: std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        format!("[Errno 2] No such file or directory: '{}'", path.display())
    } else {
        err.to_string()
    }
}

fn fail(message: &str) -> i32 {
    eprintln!("okf:error {message}");
    65
}

fn usage() -> i32 {
    eprintln!("okf:error invalid arguments");
    64
}

