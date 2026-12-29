mod bpe;
mod bm25;
mod brief;
mod claim;
mod ed25519;
mod embed;
mod extract;
mod embed_unicode;
mod lifecycle;
mod local_embed;
mod lineage;
mod lineage_health;
mod lineage_more;
mod lineage_pack;
mod lineage_rest;
mod lineage_retract;
mod lookup;
mod mcp;
mod evidence;
mod facts;
mod frontmatter;
mod okfcmd;
mod onnx;
mod ort_api;
mod okfval;
mod raw;
mod replication;
mod secret_patterns;
mod review;
mod s1;
mod signals;
mod snapshot;
mod update;
mod vault;
mod okfbackfill;
mod okfmigrate;
mod okfwrite;
mod yamldump;
mod vis_unicode;
mod visread;
mod visibility;

use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use vault::SearchOpts;
use visibility::Caller;

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        eprintln!(
            "usage: memthena-core parse|parse-json|header-json|header-serve|fields|body|visible|visible-serve|search|rows|prep|index|vectors|claim-projection|evidence-rebuild|facts|facts-list|facts-batch|field|valid-batch|vault-rel|vault-same|vault-scan|bm25|audit-verify|bundle-hash|plugin-info|manifest-info|validate-bundle|audit|raw-baseline ..."
        );
        std::process::exit(64);
    }
    let cmd = args.remove(0);
    let code = match cmd.as_str() {
        "parse" => cmd_parse(&args),
        "parse-json" => cmd_parse_json(&args),
        "header-json" => cmd_header_json(&args),
        "header-serve" => cmd_header_serve(),
        "fields" => cmd_fields(&args),
        "fields-serve" => cmd_fields_serve(),
        "body" => cmd_body(&args),
        "visible" => cmd_visible(&args),
        "visible-serve" => cmd_visible_serve(&args),
        "search" => cmd_search(&args),
        "rows" => cmd_rows(&args),
        "prep" => cmd_prep(&args),
        "index" => cmd_index(&args),
        "index-verify" => cmd_index_verify(&args),
        "bodies" => cmd_bodies(&args),
        "vectors" => cmd_vectors(&args),
        "vectors-check" => cmd_vectors_check(&args),
        "claim-projection" => cmd_claim_projection(&args),
        "evidence-rebuild" => cmd_evidence_rebuild(&args),
        "facts" => cmd_facts(&args),
        "facts-list" => cmd_facts_list(&args),
        "field" => cmd_field(&args),
        "valid-batch" => cmd_valid_batch(&args),
        "vault-rel" => cmd_vault_rel(&args),
        "vault-rel-batch" => cmd_vault_rel_batch(&args),
        "vault-serve" => cmd_vault_serve(),
        "vault-real" => cmd_vault_real(&args),
        "vault-same" => cmd_vault_same(&args),
        "vault-scan" => cmd_vault_scan(&args),
        "bm25" => cmd_bm25(&args),
        "facts-batch" => cmd_facts_batch(&args),
        "audit-verify" => cmd_audit_verify(&args),
        "bundle-hash" => cmd_bundle_hash(&args),
        "plugin-info" => cmd_plugin_info(&args),
        "manifest-info" => cmd_manifest_info(&args),
        "raw-baseline" => cmd_raw_baseline(&args),
        "review-policy" => review::run(&args),
        "replication" => replication::run(&args),
        "lookup-service" => lookup::run(&args),
        "mcp" => mcp::run(&args),
        "lbembed" => embed::run(&args),
        "local-embed" => local_embed::run(&args),
        "s1" => s1::run(&args),
        "extract" => extract::run(&args),
        "safe-dump" => cmd_safe_dump(&args),
        "retire" | "move" | "add-verification" => okfwrite::run(&cmd, &args),
        "migrate-concept" | "migrate-bundle" | "migrate-log" => okfmigrate::run(&cmd, &args),
        "okf-backfill" | "describe-new" => okfbackfill::run(&cmd, &args),
        "dependency-snapshot" | "lifecycle-bundle" => lifecycle::run(&cmd, &args),
        "independent-sources" | "validate-anchor" | "state-fingerprint" | "usage" | "coaccess" | "intentions" | "stability" | "triage" | "pack-group-cap" | "rerank" | "value-rerank" | "feedback-attribute" | "pack-judge" | "merge-screen" | "premise-check" | "anchors" | "eval-fairness" | "audit-replay" | "notices" | "doctor" | "maintenance" | "brief" => signals::run(&cmd, &args),
        "label-validate" | "working" | "label-append" | "labels" | "label-filter" | "procedures" | "lineage" | "invalidate" | "recency" | "gates" | "sufficiency" | "summaries" | "state" | "principal-visible-server" | "sources-meta" | "principal-visible" | "constraints" | "intention-patch" | "board" | "observe" | "retract-source-plan" | "retract-source-strip" | "retract-finish" | "pack-extras" | "brief-extras" | "ruled-out" | "disputed" | "recall-extras" | "forgotten" | "health" | "capture-tag" | "attempts" | "attempt-meta" | "reattach" | "belief-check" | "forget-neighbours" | "handover" | "speaker-turns" | "history-states" | "first-seen" | "current-filter" | "flip-flop" | "superseded-match" | "pack-layout" | "namesake-screen" | "namesake-labels" | "quote-check" | "relaxes-safeguard" | "historical-sufficiency" => lineage::run(&cmd, &args),
        "validate-bundle" => cmd_validate_bundle(&args),
        "audit" => cmd_audit(&args),
        "update" => update::run(&args),
        _ => {
            eprintln!("memthena-core: unknown command {cmd}");
            64
        }
    };
    std::process::exit(code);
}

fn cmd_parse(args: &[String]) -> i32 {
    let paths = read_paths(args);
    for path in paths {
        match fs::read(&path) {
            Ok(raw) => match frontmatter::parse_bytes(&raw) {
                Ok(doc) => {
                    print!("{path}\tok");
                    for (key, value) in doc.fields {
                        print!("\t{key}={}", value.as_text().replace('\t', " "));
                    }
                    println!();
                }
                Err(err) => println!("{path}\terr\t{err}"),
            },
            Err(_) => println!("{path}\terr\tunreadable"),
        }
    }
    0
}

fn cmd_fields(args: &[String]) -> i32 {
    let (with_path, rest) = match args.first().map(String::as_str) {
        Some("--with-path") => (true, &args[1..]),
        _ => (false, args),
    };
    let paths = read_paths(rest);
    let many = with_path || paths.len() != 1;
    for path in paths {
        let Ok(raw) = fs::read(&path) else {
            if many {
                println!("{path}\terr");
            } else {
                return 1;
            }
            continue;
        };
        match frontmatter::field_lines(&raw) {
            Ok(lines) => {
                for (key, value) in lines {
                    let line = if many {
                        format!("{path}\t{key}\t{value}")
                    } else {
                        format!("{key}\t{value}")
                    };
                    if writeln!(io::stdout(), "{line}").is_err() {
                        return 0;
                    }
                }
            }
            Err(_) => {
                if many {
                    println!("{path}\terr");
                } else {
                    return 1;
                }
            }
        }
    }
    0
}

fn cmd_fields_serve() -> i32 {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(path) = line else {
            return 1;
        };
        if path.is_empty() {
            continue;
        }
        let reply = match fs::read(&path) {
            Ok(raw) => match frontmatter::field_lines(&raw) {
                Ok(lines) => {
                    let mut body = format!("ok\t{}\n", lines.len());
                    for (key, value) in lines {
                        body.push_str(&key);
                        body.push('\t');
                        body.push_str(&value);
                        body.push('\n');
                    }
                    body
                }
                Err(_) => "err\n".to_string(),
            },
            Err(_) => "err\n".to_string(),
        };
        if stdout.write_all(reply.as_bytes()).is_err() || stdout.flush().is_err() {
            return 0;
        }
    }
    0
}

fn emit_parse_json(raw: &[u8]) {
    let line = match frontmatter::parse_bytes(raw) {
        Ok(doc) => frontmatter::document_json(&doc),
        Err(err) => frontmatter::error_json(&err),
    };
    let _ = writeln!(io::stdout(), "{line}");
}

fn header_json(raw: &[u8]) -> String {
    let (ambiguous, sources) = visread::sources_header(raw);
    let derived = visread::derived_meta(raw);
    let mut out = String::from("{\"ambiguous\":");
    out.push_str(if ambiguous { "true" } else { "false" });
    out.push_str(",\"fields\":");
    out.push_str(&frontmatter::fields_json(&sources));
    out.push_str(",\"derived\":");
    out.push_str(&frontmatter::fields_json(&derived));
    out.push('}');
    out
}

fn emit_header_json(raw: &[u8]) {
    let _ = writeln!(io::stdout(), "{}", header_json(raw));
}

fn cmd_header_json(args: &[String]) -> i32 {
    for path in args {
        match fs::read(path) {
            Ok(raw) => emit_header_json(&raw),
            Err(_) => {
                let _ = writeln!(io::stdout(), "{{\"ambiguous\":true,\"fields\":{{}},\"derived\":{{}}}}");
            }
        }
    }
    0
}

fn cmd_header_serve() -> i32 {
    let mut stdin = io::stdin().lock();
    loop {
        let mut line = String::new();
        match stdin.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return 1,
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if line.is_empty() {
            continue;
        }
        if let Some(path) = line.strip_prefix("path\t") {
            match fs::read(path) {
                Ok(raw) => emit_header_json(&raw),
                Err(_) => {
                    if writeln!(io::stdout(), "{{\"ambiguous\":true,\"fields\":{{}},\"derived\":{{}}}}").is_err() {
                        return 0;
                    }
                }
            }
        } else if let Some(len_text) = line.strip_prefix("text\t") {
            let Ok(len) = len_text.parse::<usize>() else {
                return 64;
            };
            let mut raw = vec![0u8; len];
            if stdin.read_exact(&mut raw).is_err() {
                return 1;
            }
            emit_header_json(&raw);
        } else {
            return 64;
        }
    }
    0
}

fn cmd_parse_json(args: &[String]) -> i32 {
    if !args.is_empty() {
        for path in args {
            match fs::read(path) {
                Ok(raw) => emit_parse_json(&raw),
                Err(_) => {
                    let _ = writeln!(io::stdout(), "{{\"ok\":false,\"error\":\"unreadable\"}}");
                }
            }
        }
        return 0;
    }
    let mut stdin = io::stdin().lock();
    let mut stdout_ok = true;
    loop {
        let mut line = String::new();
        match stdin.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return 1,
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if line.is_empty() {
            continue;
        }
        if let Some(path) = line.strip_prefix("path\t") {
            match fs::read(path) {
                Ok(raw) => emit_parse_json(&raw),
                Err(_) => {
                    stdout_ok = writeln!(io::stdout(), "{{\"ok\":false,\"error\":\"unreadable\"}}").is_ok();
                }
            }
        } else if let Some(len_text) = line.strip_prefix("text\t") {
            let Ok(len) = len_text.parse::<usize>() else {
                return 64;
            };
            let mut raw = vec![0u8; len];
            if stdin.read_exact(&mut raw).is_err() {
                return 1;
            }
            emit_parse_json(&raw);
        } else {
            return 64;
        }
        if !stdout_ok {
            return 0;
        }
    }
    0
}

fn cmd_body(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("memthena-core body: FILE is required");
        return 64;
    };
    let Ok(raw) = fs::read(path) else {
        return 1;
    };
    match frontmatter::body_text(&raw) {
        Ok(body) => {
            print!("{body}");
            0
        }
        Err(_) => 1,
    }
}

fn cmd_visible(args: &[String]) -> i32 {
    let mut principal = String::new();
    let mut strict = env_flag("MEMTHENA_STRICT_PRINCIPAL");
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--principal" => {
                principal = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--strict" => {
                strict = true;
                i += 1;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }
    let owner = env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default();
    let agent = env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default();
    let caller = Caller {
        principal: &principal,
        strict,
        owner: &owner,
        agent: &agent,
    };
    let paths: Vec<PathBuf> = read_paths(&rest).into_iter().map(PathBuf::from).collect();
    for (path, visible) in vault::visible_batch(&paths, &caller) {
        println!("{path}\t{}", if visible { 1 } else { 0 });
    }
    0
}

fn visible_one(principal: &str, strict: bool, owner: &str, agent: &str, path: &str) -> bool {
    let caller = Caller {
        principal,
        strict,
        owner,
        agent,
    };
    let paths = [PathBuf::from(path)];
    vault::visible_batch(&paths, &caller)
        .into_iter()
        .next()
        .map(|(_, visible)| visible)
        .unwrap_or(false)
}

fn cmd_visible_serve(args: &[String]) -> i32 {
    let mut fifo_dir = String::new();
    let mut owner_pid = 0i32;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fifo-dir" => {
                fifo_dir = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--owner-pid" => {
                owner_pid = args.get(i + 1).and_then(|value| value.parse().ok()).unwrap_or(0);
                i += 2;
            }
            _ => return 64,
        }
    }
    let code = if fifo_dir.is_empty() {
        visible_serve_stdio()
    } else {
        visible_serve_fifo(&fifo_dir, owner_pid)
    };
    if let Some(name) = Path::new(&fifo_dir).file_name().and_then(|name| name.to_str()) {
        if name.starts_with("memthena-pv.") {
            let _ = fs::remove_dir_all(&fifo_dir);
        }
    }
    code
}

fn owner_alive(pid: i32) -> bool {
    if pid <= 0 {
        return true;
    }
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn visible_serve_fifo(fifo_dir: &str, owner_pid: i32) -> i32 {
    let input = match OpenOptions::new().read(true).write(true).open(Path::new(fifo_dir).join("in")) {
        Ok(file) => file,
        Err(_) => return 1,
    };
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(input).lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut stdout = io::stdout();
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Ok(line)) => {
                if visible_serve_reply(&line, &mut stdout) != 0 {
                    return 0;
                }
            }
            Ok(Err(_)) => return 1,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !owner_alive(owner_pid) {
                    return 0;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return 0,
        }
    }
}

fn visible_serve_stdio() -> i32 {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            return 1;
        };
        if visible_serve_reply(&line, &mut stdout) != 0 {
            return 0;
        }
    }
    0
}

fn visible_serve_reply(line: &str, stdout: &mut impl Write) -> i32 {
    if line.is_empty() {
        return 0;
    }
    let parts: Vec<&str> = line.split('\t').collect();
    let (nonce, principal, strict, owner, agent, path) = match parts.as_slice() {
        [nonce, principal, strict, owner, agent, path] => {
            (Some(*nonce), *principal, *strict, *owner, *agent, *path)
        }
        [principal, strict, owner, agent, path] => {
            (None, *principal, *strict, *owner, *agent, *path)
        }
        _ => {
            if stdout.write_all(b"0\n").is_err() || stdout.flush().is_err() {
                return 1;
            }
            return 0;
        }
    };
    let principal = if principal == "-" { "" } else { principal };
    let owner = if owner == "-" { "" } else { owner };
    let agent = if agent == "-" { "" } else { agent };
    let visible = visible_one(principal, strict == "1", owner, agent, path);
    let bit = if visible { "1" } else { "0" };
    let reply = match nonce {
        Some(nonce) => format!("{nonce}\t{bit}\n"),
        None => format!("{bit}\n"),
    };
    if stdout.write_all(reply.as_bytes()).is_err() || stdout.flush().is_err() {
        return 1;
    }
    0
}

fn cmd_search(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut opts = SearchOpts {
        query: String::new(),
        principal: String::new(),
        strict: env_flag("MEMTHENA_STRICT_PRINCIPAL"),
        include_proposed: false,
        include_cold: false,
        historical: false,
        topic: String::new(),
        as_of: String::new(),
        now: String::new(),
        profile: env::var("MEMTHENA_LEXICAL_PROFILE").unwrap_or_else(|_| "v2".to_string()),
        hints: Vec::new(),
        owner: env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default(),
        agent: env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default(),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--query" => {
                opts.query = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--principal" => {
                opts.principal = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--topic" => {
                opts.topic = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--as-of" => {
                opts.as_of = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--now" => {
                opts.now = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--path" => {
                if let Some(hint) = args.get(i + 1) {
                    opts.hints.push(hint.clone());
                }
                i += 2;
            }
            "--include-proposed" => {
                opts.include_proposed = true;
                i += 1;
            }
            "--include-cold" => {
                opts.include_cold = true;
                i += 1;
            }
            "--historical" => {
                opts.historical = true;
                i += 1;
            }
            "--strict" => {
                opts.strict = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if project.as_os_str().is_empty() || opts.query.is_empty() {
        eprintln!("memthena-core search: --project-dir and --query are required");
        return 64;
    }
    if opts.now.is_empty() {
        opts.now = utc_now();
    }
    for (rel, score, matched) in vault::search(&project, &opts) {
        let matched = if matched.is_empty() { "-" } else { matched.as_str() };
        println!("{rel}\t{score:.6}\t{matched}");
    }
    0
}

fn cmd_rows(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut index = PathBuf::new();
    let mut limit = 20usize;
    let mut search_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--index-dir" => {
                index = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--limit" => {
                limit = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                i += 2;
            }
            other => {
                search_args.push(other.to_string());
                if matches!(other, "--query" | "--principal" | "--topic" | "--as-of" | "--now" | "--path") {
                    if let Some(v) = args.get(i + 1) {
                        search_args.push(v.clone());
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
    }
    if project.as_os_str().is_empty() || index.as_os_str().is_empty() || limit == 0 {
        eprintln!("memthena-core rows: --project-dir, --index-dir and --limit are required");
        return 64;
    }
    let mut opts = parse_search_opts(&search_args);
    if opts.now.is_empty() {
        opts.now = snapshot::utc_now();
    }
    match snapshot::rows(&project, &index, &opts, limit) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(err) => {
            eprintln!("memthena-core rows: {err}");
            1
        }
    }
}

fn cmd_prep(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut out = PathBuf::new();
    let mut memo = PathBuf::new();
    let mut fields_dir = PathBuf::new();
    let mut fields_strip = String::new();
    let mut eligible_dir = PathBuf::new();
    let mut memo_prefix = String::new();
    let mut vectors = PathBuf::new();
    let mut manifest = PathBuf::new();
    let mut search_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                search_args.push(args[i].clone());
                if let Some(v) = args.get(i + 1) {
                    search_args.push(v.clone());
                }
                i += 2;
            }
            "--out-dir" => {
                out = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--pv-memo-dir" => {
                memo = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--fields-dir" => {
                fields_dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--fields-strip" => {
                fields_strip = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--eligible-dir" => {
                eligible_dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--memo-prefix" => {
                memo_prefix = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--vectors" => {
                vectors = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--manifest" => {
                manifest = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            other => {
                search_args.push(other.to_string());
                if matches!(other, "--query" | "--principal" | "--topic" | "--as-of" | "--now" | "--path") {
                    if let Some(v) = args.get(i + 1) {
                        search_args.push(v.clone());
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
    }
    let opts = parse_search_opts(&search_args);
    let memo_dir = if memo.as_os_str().is_empty() {
        None
    } else {
        Some(memo.as_path())
    };
    let fields = if fields_dir.as_os_str().is_empty() {
        None
    } else {
        Some((fields_dir.as_path(), fields_strip.as_str()))
    };
    let eligible_memo = if eligible_dir.as_os_str().is_empty() {
        None
    } else {
        Some((eligible_dir.as_path(), memo_prefix.as_str()))
    };
    match vault::write_prep(&project, &out, &opts, memo_dir, fields, eligible_memo) {
        Ok(()) => {
            if !vectors.as_os_str().is_empty() && !manifest.as_os_str().is_empty() {
                let signature = out.join("signature.tsv");
                let state = if !vectors.is_file() {
                    "missing\n"
                } else {
                    match vectors_are_current(&vectors, &manifest, &signature) {
                        Ok(true) => "current\n",
                        Ok(false) | Err(_) => "stale\n",
                    }
                };
                if fs::write(out.join("vectors.state"), state).is_err() {
                    eprintln!("memthena-core prep: vectors.state");
                    return 1;
                }
            }
            0
        }
        Err(err) => {
            eprintln!("memthena-core prep: {err}");
            1
        }
    }
}

fn parse_search_opts(args: &[String]) -> SearchOpts {
    let mut opts = SearchOpts {
        query: String::new(),
        principal: String::new(),
        strict: env_flag("MEMTHENA_STRICT_PRINCIPAL"),
        include_proposed: false,
        include_cold: false,
        historical: false,
        topic: String::new(),
        as_of: String::new(),
        now: String::new(),
        profile: env::var("MEMTHENA_LEXICAL_PROFILE").unwrap_or_else(|_| "v2".to_string()),
        hints: Vec::new(),
        owner: env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default(),
        agent: env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default(),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--query" => {
                opts.query = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--principal" => {
                opts.principal = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--topic" => {
                opts.topic = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--as-of" => {
                opts.as_of = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--now" => {
                opts.now = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--path" => {
                if let Some(hint) = args.get(i + 1) {
                    opts.hints.push(hint.clone());
                }
                i += 2;
            }
            "--include-proposed" => {
                opts.include_proposed = true;
                i += 1;
            }
            "--include-cold" => {
                opts.include_cold = true;
                i += 1;
            }
            "--historical" => {
                opts.historical = true;
                i += 1;
            }
            "--strict" => {
                opts.strict = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if opts.now.is_empty() {
        opts.now = utc_now();
    }
    opts
}

fn cmd_index(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut out = PathBuf::new();
    let mut project_id = String::new();
    let mut schema = "3".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--out-dir" => {
                out = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--project-id" => {
                project_id = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--schema" => {
                schema = args.get(i + 1).cloned().unwrap_or_else(|| "3".to_string());
                i += 2;
            }
            _ => i += 1,
        }
    }
    match vault::build_index(&project, &out, &project_id, &schema) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("memthena-core index: {err}");
            1
        }
    }
}

fn cmd_index_verify(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut out = PathBuf::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--out-dir" => {
                out = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            _ => i += 1,
        }
    }
    match vault::verify_index(&project, &out) {
        Ok(verdict) => {
            println!("{verdict}");
            if verdict == "ok" { 0 } else { 1 }
        }
        Err(err) => {
            eprintln!("memthena-core index-verify: {err}");
            1
        }
    }
}

fn cmd_bodies(args: &[String]) -> i32 {
    let list = match args.first().map(String::as_str) {
        Some("--list") => args.get(1).cloned().unwrap_or_default(),
        _ => {
            eprintln!("memthena-core bodies: --list FILE is required");
            return 64;
        }
    };
    let Ok(text) = fs::read_to_string(&list) else {
        return 1;
    };
    let mut out = io::stdout();
    for path in text.lines() {
        if path.is_empty() {
            continue;
        }
        let Ok(raw) = fs::read(path) else {
            return 1;
        };
        let Ok(body) = frontmatter::body_text(&raw) else {
            return 1;
        };
        // `body` prints the text and a newline. Keep that byte sequence.
        let mut bytes = body.into_bytes();
        bytes.push(b'\n');
        if writeln!(out, "{path}\t{}", bytes.len()).is_err() || out.write_all(&bytes).is_err() {
            return 1;
        }
    }
    0
}

fn cmd_vectors(args: &[String]) -> i32 {
    let mut index = PathBuf::new();
    let mut chunks = PathBuf::new();
    let mut query = String::new();
    let mut model = String::new();
    let mut dimensions = 0usize;
    let mut lambda = 0.0f64;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--index" => {
                index = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--chunks" => {
                chunks = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--query-vector" => {
                query = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--model" => {
                model = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--dimensions" => {
                dimensions = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                i += 2;
            }
            "--chunk-mean" => {
                lambda = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(0.0);
                i += 2;
            }
            _ => i += 1,
        }
    }
    let q = parse_vec(&query);
    if q.len() != dimensions || dimensions == 0 {
        eprintln!("memthena-core vectors: query vector length mismatch");
        return 65;
    }
    let mut best: HashMap<String, f64> = HashMap::new();
    let mut sum: HashMap<String, f64> = HashMap::new();
    let mut count: HashMap<String, f64> = HashMap::new();
    let mut order = Vec::new();
    score_vector_file(&index, &model, dimensions, &q, &mut best, &mut sum, &mut count, &mut order);
    if chunks.exists() {
        score_vector_file(&chunks, &model, dimensions, &q, &mut best, &mut sum, &mut count, &mut order);
    }
    for rel in order {
        let b = best[&rel];
        let n = count[&rel];
        let mean = if n > 0.0 { sum[&rel] / n } else { b };
        let score = (1.0 - lambda) * b + lambda * mean;
        // Same 12 decimals as the shell awk scorer, so hybrid ranks stay identical.
        println!("{rel}\t{score:.12}");
    }
    0
}

fn score_vector_file(
    path: &PathBuf,
    model: &str,
    dimensions: usize,
    query: &[f64],
    best: &mut HashMap<String, f64>,
    sum: &mut HashMap<String, f64>,
    count: &mut HashMap<String, f64>,
    order: &mut Vec<String>,
) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for (n, line) in text.lines().enumerate() {
        if n == 0 {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || cols[2] != model || cols[3].parse::<usize>().ok() != Some(dimensions) {
            continue;
        }
        let vector = parse_vec(cols[4]);
        if vector.len() != dimensions {
            continue;
        }
        let score = cosine(query, &vector);
        let rel = cols[0].to_string();
        if !best.contains_key(&rel) {
            order.push(rel.clone());
            best.insert(rel.clone(), score);
        } else if score > best[&rel] {
            best.insert(rel.clone(), score);
        }
        *sum.entry(rel.clone()).or_insert(0.0) += score;
        *count.entry(rel).or_insert(0.0) += 1.0;
    }
}

fn cmd_vectors_check(args: &[String]) -> i32 {
    let mut vectors = PathBuf::new();
    let mut manifest = PathBuf::new();
    let mut signature = PathBuf::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--vectors" => {
                vectors = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--manifest" => {
                manifest = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--signature" => {
                signature = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            _ => i += 1,
        }
    }
    match vectors_are_current(&vectors, &manifest, &signature) {
        Ok(true) => {
            println!("current");
            0
        }
        Ok(false) => {
            println!("stale");
            0
        }
        Err(_) => 1,
    }
}

fn vectors_are_current(vectors: &Path, manifest: &Path, signature: &Path) -> Result<bool, String> {
    let sig = read_sig(signature)?;
    let man = read_sig(manifest)?;
    if sig != man {
        return Ok(false);
    }
    let text = fs::read_to_string(vectors).map_err(|e| e.to_string())?;
    let mut lines = text.lines();
    if lines.next() != Some("path\thash\tmodel\tdimensions\tvector") {
        return Ok(false);
    }
    let mut rows = 0usize;
    let mut first_model = String::new();
    let mut first_dimensions = String::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 5 || cols.iter().any(|col| col.is_empty()) || line.contains('\\') {
            return Ok(false);
        }
        if !valid_dimensions(cols[3]) || !valid_vector(cols[3], cols[4]) {
            return Ok(false);
        }
        if rows == 0 {
            first_model = cols[2].to_string();
            first_dimensions = cols[3].to_string();
        } else if cols[2] != first_model || cols[3] != first_dimensions {
            return Ok(false);
        }
        match sig.get(cols[0]) {
            Some(hash) if hash == cols[1] => {}
            _ => return Ok(false),
        }
        rows += 1;
    }
    Ok(rows == sig.len())
}

fn read_sig(path: &Path) -> Result<HashMap<String, String>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let key = parts.next().unwrap_or("");
        let Some(value) = parts.next() else {
            continue;
        };
        if key.is_empty() || key == "path" || value.is_empty() {
            continue;
        }
        out.insert(key.to_string(), value.to_string());
    }
    Ok(out)
}

fn valid_dimensions(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_ascii_digit() && c != '0' => chars.all(|c| c.is_ascii_digit()),
        _ => false,
    }
}

fn valid_vector(dimensions: &str, vector: &str) -> bool {
    let Ok(want) = dimensions.parse::<usize>() else {
        return false;
    };
    let values: Vec<&str> = vector.split_whitespace().collect();
    values.len() == want && values.iter().all(|value| valid_number(value))
}

fn valid_number(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut i = 0;
    if bytes[0] == b'-' {
        i = 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac {
            return false;
        }
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp {
            return false;
        }
    }
    i == bytes.len()
}

fn parse_vec(text: &str) -> Vec<f64> {
    text.split_whitespace().filter_map(|p| p.parse().ok()).collect()
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for i in 0..a.len() {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    if na <= 0.0 || nb <= 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

fn cmd_claim_projection(args: &[String]) -> i32 {
    if args.len() != 2 {
        eprintln!("usage: memthena-core claim-projection VIEW OUTPUT");
        return 64;
    }
    match claim::project_file(Path::new(&args[0]), Path::new(&args[1])) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("memthena-core claim-projection: {err}");
            1
        }
    }
}

fn cmd_evidence_rebuild(args: &[String]) -> i32 {
    if args.len() != 8 {
        eprintln!(
            "usage: memthena-core evidence-rebuild PROJECT IX EMBEDDER VERSION VIEW CLAIMS HEADER OUT"
        );
        return 64;
    }
    match evidence::rebuild(
        Path::new(&args[0]),
        Path::new(&args[1]),
        &args[2],
        &args[3],
        &args[4],
        &args[5],
        &args[6],
        Path::new(&args[7]),
    ) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("memthena-core evidence-rebuild: {err}");
            1
        }
    }
}

fn cmd_facts(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("memthena-core facts: FILE is required");
        return 64;
    };
    match facts::facts_text(Path::new(path)) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(err) => {
            eprintln!("okf:error {err}");
            65
        }
    }
}

fn cmd_facts_list(args: &[String]) -> i32 {
    let Some(list) = args.first() else {
        eprintln!("memthena-core facts-list: PATHS_FILE is required");
        return 64;
    };
    let Ok(text) = fs::read_to_string(list) else {
        eprintln!("okf:error invalid paths file");
        return 65;
    };
    let mut rows = Vec::new();
    for raw_path in text.lines() {
        if raw_path.is_empty() {
            continue;
        }
        match facts::facts_text(Path::new(raw_path)) {
            Ok(facts) if !facts.contains('\n') && !raw_path.contains('\t') => {
                rows.push(format!("{raw_path}\t{facts}"));
            }
            Ok(_) => {
                eprintln!("okf:error facts value is not a single line");
                return 65;
            }
            Err(err) => {
                eprintln!("okf:error {err}");
                return 65;
            }
        }
    }
    for row in rows {
        println!("{row}");
    }
    0
}

fn cmd_field(args: &[String]) -> i32 {
    if args.len() != 2 {
        eprintln!("memthena-core field: FILE KEY");
        return 64;
    }
    match facts::field_text(Path::new(&args[0]), &args[1]) {
        Ok(Some(text)) => {
            println!("{text}");
            0
        }
        Ok(None) => 0,
        Err(err) => {
            eprintln!("okf:error {err}");
            65
        }
    }
}

fn cmd_valid_batch(args: &[String]) -> i32 {
    let Some(list) = args.first() else {
        eprintln!("memthena-core valid-batch: PATHS_FILE is required");
        return 64;
    };
    let Ok(text) = fs::read_to_string(list) else {
        eprintln!("okf:error invalid paths file");
        return 65;
    };
    for raw_path in text.lines() {
        if raw_path.is_empty() {
            continue;
        }
        let ok = if facts::valid_record(Path::new(raw_path)) { "1" } else { "0" };
        println!("{ok}\t{raw_path}");
    }
    0
}

fn cmd_vault_rel(args: &[String]) -> i32 {
    if args.len() != 2 {
        eprintln!("usage: memthena-core vault-rel ROOT PATH");
        return 64;
    }
    match vault::vault_rel(Path::new(&args[0]), Path::new(&args[1])) {
        Some(rel) => {
            println!("{rel}");
            0
        }
        None => 1,
    }
}

fn cmd_bm25(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut paths_file = PathBuf::new();
    let mut query = String::new();
    let mut hints = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--paths-file" => {
                paths_file = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--query" => {
                query = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--hint-path" => {
                if let Some(hint) = args.get(i + 1) {
                    hints.push(hint.clone());
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    if project.as_os_str().is_empty() || paths_file.as_os_str().is_empty() {
        eprintln!("usage: memthena-core bm25 --project-dir DIR --paths-file FILE --query QUERY");
        return 64;
    }
    let Ok(text) = fs::read_to_string(&paths_file) else {
        return 1;
    };
    let paths: Vec<PathBuf> = text.lines().filter(|line| !line.trim().is_empty()).map(PathBuf::from).collect();
    let profile = env::var("MEMTHENA_LEXICAL_PROFILE").unwrap_or_else(|_| "v2".to_string());
    for (rel, score, matched) in vault::score_paths(&project, &paths, &query, &hints, &profile) {
        let matched = if matched.is_empty() { "-" } else { matched.as_str() };
        println!("{rel}\t{score:.6}\t{matched}");
    }
    0
}

fn cmd_facts_batch(args: &[String]) -> i32 {
    let mut paths_file = String::new();
    let mut project_root = String::new();
    let mut snapshot_root = String::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-root" => {
                project_root = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--snapshot-root" => {
                snapshot_root = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            other if paths_file.is_empty() => {
                paths_file = other.to_string();
                i += 1;
            }
            _ => i += 1,
        }
    }
    if paths_file.is_empty() || project_root.is_empty() || snapshot_root.is_empty() {
        eprintln!("usage: memthena-core facts-batch PATHS_FILE --project-root DIR --snapshot-root DIR");
        return 64;
    }
    match okfcmd::facts_batch(Path::new(&paths_file), Path::new(&project_root), Path::new(&snapshot_root)) {
        Ok(()) => 0,
        Err(err) => okfcmd::emit_error(&err),
    }
}

fn cmd_audit_verify(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("memthena-core audit-verify: FILE is required");
        return 64;
    };
    match okfcmd::audit_verify(Path::new(path)) {
        Ok(code) => code,
        Err(err) => okfcmd::emit_error(&err),
    }
}

fn cmd_bundle_hash(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("memthena-core bundle-hash: BUNDLE is required");
        return 64;
    };
    match okfcmd::bundle_hash(Path::new(path)) {
        Ok(digest) => {
            println!("{digest}");
            0
        }
        Err(err) => okfcmd::emit_error(&err),
    }
}

fn cmd_plugin_info(args: &[String]) -> i32 {
    if args.len() != 2 {
        eprintln!("memthena-core plugin-info: JSON_FILE NAME");
        return 64;
    }
    match okfcmd::plugin_info(Path::new(&args[0]), &args[1]) {
        Ok(code) => code,
        Err(err) => okfcmd::emit_error(&err),
    }
}

fn cmd_manifest_info(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("memthena-core manifest-info: JSON_FILE is required");
        return 64;
    };
    match okfcmd::manifest_info(Path::new(path)) {
        Ok(()) => 0,
        Err(err) => okfcmd::emit_error(&err),
    }
}

fn cmd_validate_bundle(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("memthena-core validate-bundle: BUNDLE is required");
        return 64;
    };
    okfval::validate_bundle(Path::new(path))
}

fn cmd_audit(args: &[String]) -> i32 {
    let mut bundle = None;
    let mut json = false;
    for arg in args {
        if arg == "--json" {
            json = true;
        } else if bundle.is_none() {
            bundle = Some(arg.as_str());
        }
    }
    let Some(path) = bundle else {
        eprintln!("memthena-core audit: BUNDLE is required");
        return 64;
    };
    okfval::audit_bundle(Path::new(path), json)
}

fn cmd_raw_baseline(args: &[String]) -> i32 {
    let mut project = String::new();
    let mut query = String::new();
    let mut mode = String::new();
    let mut embedder = String::new();
    let mut cache_dir = String::new();
    let mut limit = 20usize;
    let mut max_docs = 20000usize;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--query" => {
                query = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--mode" => {
                mode = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--embedder" => {
                embedder = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--cache-dir" => {
                cache_dir = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--limit" => {
                limit = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(20);
                i += 2;
            }
            "--max-docs" => {
                max_docs = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(20000);
                i += 2;
            }
            _ => i += 1,
        }
    }
    if project.is_empty() || query.is_empty() || (mode != "bm25" && mode != "embed") {
        eprintln!("usage: memthena-core raw-baseline --project-dir DIR --query QUERY --mode bm25|embed");
        return 64;
    }
    match raw::rank(&raw::RawOpts {
        project: Path::new(&project),
        query: &query,
        mode: &mode,
        embedder: &embedder,
        cache_dir: &cache_dir,
        limit,
        max_docs,
    }) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("memory-signals:error {err}");
            65
        }
    }
}

fn cmd_vault_scan(args: &[String]) -> i32 {
    let mut project = PathBuf::new();
    let mut mode = String::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project-dir" => {
                project = PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--mode" => {
                mode = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--no-cache" => i += 1,
            _ => i += 1,
        }
    }
    if project.as_os_str().is_empty() || mode.is_empty() {
        eprintln!("usage: memthena-core vault-scan --project-dir DIR --mode signature|facts");
        return 64;
    }
    match vault::vault_scan(&project, &mode) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(err) => {
            eprintln!("memthena-core vault-scan: {err}");
            3
        }
    }
}

fn cmd_vault_rel_batch(args: &[String]) -> i32 {
    if args.len() != 2 {
        eprintln!("usage: memthena-core vault-rel-batch ROOT LIST");
        return 64;
    }
    let root = Path::new(&args[0]);
    let list = match fs::read(&args[1]) {
        Ok(bytes) => bytes,
        Err(_) => return 1,
    };
    let mut out = io::stdout();
    for raw in list.split(|b| *b == b'\n') {
        if raw.is_empty() {
            continue;
        }
        let path = {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                Path::new(std::ffi::OsStr::from_bytes(raw)).to_path_buf()
            }
            #[cfg(not(unix))]
            {
                PathBuf::from(String::from_utf8_lossy(raw).into_owned())
            }
        };
        let Some(rel) = vault::vault_rel(root, &path) else {
            return 1;
        };
        if out.write_all(rel.as_bytes()).is_err()
            || out.write_all(b"\t").is_err()
            || out.write_all(raw).is_err()
            || out.write_all(b"\n").is_err()
        {
            return 1;
        }
    }
    0
}

fn cmd_vault_serve() -> i32 {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            return 1;
        };
        let mut parts = line.splitn(2, '\t');
        let cmd = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("");
        let reply = match cmd {
            "real" => format!("ok\t{}", vault::vault_real_python(Path::new(rest))),
            "same" => {
                let mut sides = rest.splitn(2, '\t');
                let left = sides.next().unwrap_or("");
                let right = sides.next().unwrap_or("");
                if vault::vault_same(Path::new(left), Path::new(right)) {
                    "ok\t1".to_string()
                } else {
                    "ok\t0".to_string()
                }
            }
            "rel" => {
                let mut sides = rest.splitn(2, '\t');
                let root = sides.next().unwrap_or("");
                let path = sides.next().unwrap_or("");
                match vault::vault_rel(Path::new(root), Path::new(path)) {
                    Some(rel) => format!("ok\t{rel}"),
                    None => "err".to_string(),
                }
            }
            _ => "err".to_string(),
        };
        if writeln!(stdout, "{reply}").is_err() {
            return 1;
        }
    }
    0
}

fn cmd_vault_real(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("usage: memthena-core vault-real PATH");
        return 64;
    };
    println!("{}", vault::vault_real_python(Path::new(path)));
    0
}

fn cmd_vault_same(args: &[String]) -> i32 {
    if args.len() != 2 {
        eprintln!("usage: memthena-core vault-same LEFT RIGHT");
        return 64;
    }
    if vault::vault_same(Path::new(&args[0]), Path::new(&args[1])) {
        println!("1");
        0
    } else {
        println!("0");
        1
    }
}

fn cmd_safe_dump(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        return 64;
    };
    let Ok(raw) = fs::read(path) else {
        return 1;
    };
    match frontmatter::parse_bytes(&raw) {
        Ok(doc) => {
            print!("{}", yamldump::safe_dump(&doc.fields));
            0
        }
        Err(_) => 65,
    }
}

fn read_paths(args: &[String]) -> Vec<String> {
    if !args.is_empty() {
        return args.to_vec();
    }
    let mut buf = String::new();
    let _ = io::stdin().read_to_string(&mut buf);
    buf.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect()
}

fn env_flag(name: &str) -> bool {
    env::var(name).ok().as_deref() == Some("1")
}

fn utc_now() -> String {
    snapshot::utc_now()
}
