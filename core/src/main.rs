mod bm25;
mod frontmatter;
mod snapshot;
mod vault;
mod visibility;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use vault::SearchOpts;
use visibility::Caller;

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        eprintln!(
            "usage: memthena-core parse|parse-json|fields|body|visible|search|rows|prep|index|vectors ..."
        );
        std::process::exit(64);
    }
    let cmd = args.remove(0);
    let code = match cmd.as_str() {
        "parse" => cmd_parse(&args),
        "parse-json" => cmd_parse_json(&args),
        "fields" => cmd_fields(&args),
        "body" => cmd_body(&args),
        "visible" => cmd_visible(&args),
        "search" => cmd_search(&args),
        "rows" => cmd_rows(&args),
        "prep" => cmd_prep(&args),
        "index" => cmd_index(&args),
        "vectors" => cmd_vectors(&args),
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

fn emit_parse_json(raw: &[u8]) {
    let line = match frontmatter::parse_bytes(raw) {
        Ok(doc) => frontmatter::document_json(&doc),
        Err(err) => frontmatter::error_json(&err),
    };
    let _ = writeln!(io::stdout(), "{line}");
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
    match vault::write_prep(&project, &out, &opts, memo_dir) {
        Ok(()) => 0,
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
        println!("{rel}\t{score:.6}");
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
