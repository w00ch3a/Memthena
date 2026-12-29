use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const DEFAULT_LLM_URL: &str = "http://localhost:11434/v1";

struct Url {
    scheme: String,
    host: String,
    port: u16,
    path: String,
}

fn offline() -> bool {
    matches!(
        env::var("MEMTHENA_OFFLINE").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

fn allow_list(env_name: &str) -> Vec<String> {
    let raw = if env_name.is_empty() { String::new() } else { env::var(env_name).unwrap_or_default() };
    raw.replace(';', ",")
        .replace(' ', ",")
        .split(',')
        .map(|item| item.trim().trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

fn parse_url(url: &str) -> Result<Url, &'static str> {
    let (scheme, rest) = url.split_once("://").ok_or("malformed URL")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("URL must be http or https");
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err("URL must not carry credentials; use the *_KEY_ENV setting");
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (host, tail) = inner.split_once(']').ok_or("malformed URL")?;
        let port = if let Some(p) = tail.strip_prefix(':') {
            p.parse().map_err(|_| "malformed URL")?
        } else if tail.is_empty() {
            if scheme == "https" { 443 } else { 80 }
        } else {
            return Err("malformed URL");
        };
        (host.to_string(), port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return Err("malformed URL");
        }
        (host.to_string(), port.parse().map_err(|_| "malformed URL")?)
    } else {
        (authority.to_string(), if scheme == "https" { 443 } else { 80 })
    };
    if host.is_empty() {
        return Err("URL has no host");
    }
    Ok(Url { scheme, host, port, path: path.to_string() })
}

fn classify(url: &str, allow_env: &str) -> (String, String) {
    let parsed = match parse_url(url) {
        Ok(parsed) => parsed,
        Err("malformed URL") => return ("refused".into(), "malformed URL".into()),
        Err(detail) => return ("refused".into(), detail.into()),
    };
    if is_loopback_host(&parsed.host) {
        return ("loopback".into(), parsed.host);
    }
    if offline() {
        return ("refused".into(), "MEMTHENA_OFFLINE=1 allows loopback addresses only".into());
    }
    if allow_list(allow_env).iter().any(|item| item == &parsed.host.to_ascii_lowercase()) {
        return ("allowed".into(), parsed.host);
    }
    let name = if allow_env.is_empty() { "the allow list" } else { allow_env };
    ("refused".into(), format!("non-loopback host is not allowed; name it in {name} to use it"))
}

fn describe(url: &str) -> String {
    match parse_url(url) {
        Ok(parsed) => {
            let host = if parsed.host.contains(':') { format!("[{}]", parsed.host) } else { parsed.host.clone() };
            let default = if parsed.scheme == "https" { 443 } else { 80 };
            let port = if parsed.port == default { String::new() } else { format!(":{}", parsed.port) };
            format!("{}://{}{}", parsed.scheme, host, port)
        }
        Err(_) => "malformed".into(),
    }
}

fn settings() -> (String, String, usize) {
    let url = env::var("MEMTHENA_LOCAL_EMBED_URL").unwrap_or_default().trim().to_string();
    let url = if url.is_empty() {
        env::var("MEMTHENA_LOCAL_LLM_URL").unwrap_or_default().trim().to_string()
    } else {
        url
    };
    let url = if url.is_empty() { DEFAULT_LLM_URL.to_string() } else { url };
    let url = url.trim_end_matches('/').to_string();
    let model = env::var("MEMTHENA_LOCAL_EMBED_MODEL").unwrap_or_default().trim().to_string();
    let dims_raw = env::var("MEMTHENA_LOCAL_EMBED_DIMENSIONS").unwrap_or_default();
    let dims_raw = dims_raw.trim();
    let dims = if dims_raw.chars().all(|c| c.is_ascii_digit()) && !dims_raw.is_empty() {
        dims_raw.parse::<usize>().unwrap_or(0)
    } else {
        0
    };
    let dims = if dims > 0 { dims } else { 0 };
    (url, model, dims)
}

fn version_tag() -> String {
    let (_, model, dims) = settings();
    let mut tag = format!("local-{model}");
    if dims > 0 {
        tag.push_str(&format!("-d{dims}"));
    }
    let cleaned: String = tag.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    cleaned.chars().take(120).collect()
}

fn json_escape(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) > 0x7f => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const HTTP_RESPONSE_MAX: u64 = 32 * 1024 * 1024;

fn has_crlf(value: &str) -> bool {
    value.contains('\r') || value.contains('\n')
}

fn http_exchange(url: &Url, body: &str, timeout: u64, bearer: Option<&str>) -> Result<String, String> {
    if has_crlf(&url.path) || bearer.is_some_and(has_crlf) {
        return Err("embedding request contains a line break".into());
    }
    let path = if url.path.is_empty() { "/embeddings".to_string() } else { format!("{}/embeddings", url.path.trim_end_matches('/')) };
    let host_header = if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() };
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(token) = bearer {
        req.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    let raw = if url.scheme == "https" {
        https_exchange(url, &req, timeout)?
    } else {
        http_exchange_plain(url, &req, timeout)?
    };
    let text = String::from_utf8_lossy(&raw);
    let Some((_, rest)) = text.split_once("\r\n\r\n") else {
        return Err("embedding reply has no data[0].embedding".into());
    };
    Ok(rest.to_string())
}

fn http_exchange_plain(url: &Url, req: &str, timeout: u64) -> Result<Vec<u8>, String> {
    let addr = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| "embedding server unavailable".to_string())?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(timeout)).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(timeout))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(timeout))).ok();
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.take(32 * 1024 * 1024).read_to_end(&mut raw).map_err(|e| e.to_string())?;
    Ok(raw)
}

fn https_exchange(url: &Url, req: &str, timeout: u64) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let (head, body) = req
        .split_once("\r\n\r\n")
        .ok_or_else(|| "embedding request is malformed".to_string())?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let path = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| "embedding request is malformed".to_string())?;
    let host = if url.host.contains(':') && !url.host.starts_with('[') {
        format!("[{}]", url.host)
    } else {
        url.host.clone()
    };
    let target = format!("https://{host}:{}{path}", url.port);
    let mut header_text = String::new();
    for line in lines {
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if name == "host" || name == "content-length" || name == "connection" {
            continue;
        }
        header_text.push_str(line);
        header_text.push('\n');
    }
    let dir = env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = format!("memthena-embed-{}-{nanos}", std::process::id());
    let header_path = dir.join(format!("{stem}.hdr"));
    let body_path = dir.join(format!("{stem}.body"));
    let write_private = |path: &Path, bytes: &[u8]| -> Result<(), String> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        Ok(())
    };
    let cleanup = |header_path: &Path, body_path: &Path| {
        let _ = fs::remove_file(header_path);
        let _ = fs::remove_file(body_path);
    };
    if let Err(err) = write_private(&header_path, header_text.as_bytes()) {
        cleanup(&header_path, &body_path);
        return Err(err);
    }
    if let Err(err) = write_private(&body_path, body.as_bytes()) {
        cleanup(&header_path, &body_path);
        return Err(err);
    }
    let child = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--include",
            "--http1.1",
            "--proto",
            "=https",
            "--noproxy",
            "*",
            "--max-time",
            &timeout.to_string(),
            "--header",
            &format!("@{}", header_path.display()),
            "--data-binary",
            &format!("@{}", body_path.display()),
            "--",
            &target,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(err) => {
            cleanup(&header_path, &body_path);
            return Err(err.to_string());
        }
    };
    let mut stdout = child.stdout.take().expect("curl stdout is piped");
    let mut raw = Vec::new();
    let read = (&mut stdout).take(HTTP_RESPONSE_MAX + 1).read_to_end(&mut raw);
    if read.is_err() || raw.len() as u64 > HTTP_RESPONSE_MAX {
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
        cleanup(&header_path, &body_path);
        return Err("embedding server unavailable".into());
    }
    drop(stdout);
    let status = child.wait();
    cleanup(&header_path, &body_path);
    let status = status.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("embedding server unavailable".into());
    }
    Ok(raw)
}

fn embedding_from_json(body: &str) -> Result<Vec<f64>, String> {
    let Some(data) = body.find("\"data\"") else {
        return Err("embedding reply has no data[0].embedding".into());
    };
    let Some(embed) = body[data..].find("\"embedding\"") else {
        return Err("embedding reply has no data[0].embedding".into());
    };
    let rest = &body[data + embed..];
    let Some(start) = rest.find('[') else {
        return Err("embedding reply has no data[0].embedding".into());
    };
    let Some(end) = rest[start..].find(']') else {
        return Err("embedding reply is not a list of finite numbers".into());
    };
    let inner = &rest[start + 1..start + end];
    if inner.trim().is_empty() {
        return Err("embedding reply is not a list of finite numbers".into());
    }
    let mut out = Vec::new();
    for part in inner.split(',') {
        let part = part.trim();
        if part == "true" || part == "false" || part == "null" {
            return Err("embedding reply is not a list of finite numbers".into());
        }
        let value: f64 = part.parse().map_err(|_| "embedding reply is not a list of finite numbers".to_string())?;
        if !value.is_finite() {
            return Err("embedding reply is not a list of finite numbers".into());
        }
        out.push(value);
    }
    if out.is_empty() {
        return Err("embedding reply is not a list of finite numbers".into());
    }
    Ok(out)
}

fn embed(text: &str) -> Result<Vec<f64>, String> {
    let (url, model, dims) = settings();
    if model.is_empty() {
        return Err("MEMTHENA_LOCAL_EMBED_MODEL is not set (bring-your-own embedder has no default model)".into());
    }
    let (verdict, detail) = classify(&url, "MEMTHENA_LOCAL_LLM_ALLOW_HOSTS");
    if verdict == "refused" {
        return Err(format!("refused {}: {detail}", describe(&url)));
    }
    let mut payload = format!("{{\"model\": {}, \"input\": {}", json_escape(&model), json_escape(text));
    if dims > 0 {
        payload.push_str(&format!(", \"dimensions\": {dims}"));
    }
    payload.push('}');
    let timeout_raw = env::var("MEMTHENA_LOCAL_EMBED_TIMEOUT").unwrap_or_else(|_| "30".into());
    let timeout_raw = timeout_raw.trim();
    let timeout = if timeout_raw.chars().all(|c| c.is_ascii_digit()) && timeout_raw.parse::<u64>().unwrap_or(0) > 0 {
        timeout_raw.parse().unwrap_or(30)
    } else {
        30
    };
    let key_env = env::var("MEMTHENA_LOCAL_LLM_KEY_ENV").unwrap_or_default();
    let key_env = key_env.trim();
    let bearer = if !key_env.is_empty()
        && key_env.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key_env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        env::var(key_env).ok().filter(|v| !v.is_empty())
    } else {
        None
    };
    let parsed = parse_url(&url).map_err(|e| e.to_string())?;
    let body = http_exchange(&parsed, &payload, timeout, bearer.as_deref()).map_err(|reason| {
        format!("embedding server unavailable at {}: {reason}", describe(&url))
    })?;
    let vector = embedding_from_json(&body)?;
    if dims > 0 && vector.len() != dims {
        return Err(format!("server returned {} dimensions, expected {dims}", vector.len()));
    }
    Ok(vector)
}

pub fn run(args: &[String]) -> i32 {
    if args == ["--version-tag"] {
        println!("{}", version_tag());
        return 0;
    }
    if args.len() != 1 {
        eprintln!("usage: local_embedder.py FILE | --version-tag");
        return 64;
    }
    let limit_raw = env::var("MEMTHENA_LOCAL_EMBED_MAX_BYTES").unwrap_or_else(|_| "8000".into());
    let limit_raw = limit_raw.trim();
    let limit = if limit_raw.chars().all(|c| c.is_ascii_digit()) && limit_raw.parse::<usize>().unwrap_or(0) > 0 {
        limit_raw.parse().unwrap_or(8000)
    } else {
        8000
    };
    let bytes = match fs::read(&args[0]) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("local-embedder: cannot read input: {err}");
            return 66;
        }
    };
    let slice = if bytes.len() > limit { &bytes[..limit] } else { &bytes };
    let mut text = decode_ignore(slice);
    if text.trim().is_empty() {
        text = " ".into();
    }
    match embed(&text) {
        Ok(vector) => {
            let (_, model, _) = settings();
            let nums = vector.iter().map(|v| format!("{v:.6}")).collect::<Vec<_>>().join(" ");
            print!("model: local:{model}\ndimensions: {}\nvector: {nums}\n", vector.len());
            0
        }
        Err(err) => {
            eprintln!("local-embedder: {err}");
            69
        }
    }
}

fn decode_ignore(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        match std::str::from_utf8(&bytes[i..]) {
            Ok(rest) => {
                out.push_str(rest);
                break;
            }
            Err(err) => {
                let valid = err.valid_up_to();
                out.push_str(std::str::from_utf8(&bytes[i..i + valid]).unwrap());
                i += valid;
                if err.error_len().is_none() {
                    break;
                }
                i += err.error_len().unwrap();
            }
        }
    }
    out
}
