use crate::bpe::Tokenizer;
use crate::frontmatter;
use crate::onnx::{self, Session};
use crate::s1;
use crate::signals::py_round;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const FINE: [&str; 6] = ["fact", "decision", "preference", "constraint", "procedure", "reference"];
const INSTALL: &str = "run: memthena models install extractor";

struct Extractor {
    session: Session,
    tok: Tokenizer,
    temps_worthy: f64,
    temps_kind: f64,
    threshold: f64,
    tag: String,
    maxlen: usize,
}

struct Cand {
    statement: String,
    quote: String,
    title: String,
    fine: String,
    kind: String,
    p_extract: f64,
    role: String,
    s1_keep: Option<f64>,
    s1_lowered: bool,
    confidence: f64,
    risk: String,
    protected: bool,
}

pub fn run(args: &[String]) -> i32 {
    match dispatch(args) {
        Ok(code) => code,
        Err((code, message)) => {
            eprintln!("memthena-extractor: {message}");
            code
        }
    }
}

fn dispatch(args: &[String]) -> Result<i32, (i32, String)> {
    if args.first().map(String::as_str) == Some("status") {
        let state = if installed().is_some() { "installed" } else { "absent" };
        let runtime = if onnx::python_runtime_ready().is_ok() { "ok" } else { "missing" };
        println!("extractor={state} runtime={runtime}");
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("segment") && args.len() == 2 {
        let text = fs::read_to_string(&args[1]).map_err(|e| (65, e.to_string()))?;
        for seg in segment(&text) {
            println!("{}", seg_json(&seg));
        }
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("score") && args.len() == 2 {
        let text = fs::read_to_string(&args[1]).map_err(|e| (65, e.to_string()))?;
        let ex = load_extractor()?;
        let (cands, _, _) = judge(extract_text(&text, &ex)?);
        for c in cands {
            println!("{}", score_json(&c));
        }
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("decide") && args.len() == 2 {
        println!("{}", decide(Path::new(&args[1])));
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("stale") && args.len() == 3 {
        for rel in stale(Path::new(&args[1]), Path::new(&args[2])) {
            println!("{rel}");
        }
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("contradicts") && args.len() == 3 {
        let why = contradicts(&args[1], &args[2], true);
        println!("{}", if why.is_empty() { "compatible" } else { &why });
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("audience-key") && args.len() == 2 {
        let (meta, body) = meta_body(Path::new(&args[1]));
        println!("{}", audience_json(&audience_key(&meta, &body)));
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("match") && args.len() == 3 {
        println!("{}", match_record(Path::new(&args[1]), Path::new(&args[2])));
        return Ok(0);
    }
    if args.first().map(String::as_str) == Some("s1-confidence") && args.len() >= 2 {
        let p: f64 = args[1].parse().unwrap_or(0.0);
        let keep = args.get(2).and_then(|v| if v == "none" { None } else { v.parse().ok() });
        let (conf, lowered) = s1_confidence(p, keep);
        println!("{conf} {lowered}");
        return Ok(0);
    }
    if args.len() != 2 {
        eprintln!("usage: memthena-core extract REQUEST_FILE OUT_DIR | segment FILE | score FILE | match CANDIDATE PROJECT_DIR | audience-key RECORD | decide CANDIDATE | contradicts NEW OLD | stale RECORD PROJECT_DIR | status");
        return Ok(64);
    }
    run_provider(Path::new(&args[0]), Path::new(&args[1]))
}

fn run_provider(request: &Path, out_dir: &Path) -> Result<i32, (i32, String)> {
    let (episode_id, text) = load_episode(request)?;
    let ex = load_extractor()?;
    let (mut cands, s1_tag, emb_tag) = judge(extract_text(&text, &ex)?);
    let limit = env::var("MEMTHENA_EXTRACT_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(24).max(1);
    cands.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap());
    cands.truncate(limit);
    fs::create_dir_all(out_dir).map_err(|e| (65, e.to_string()))?;
    for c in &cands {
        let mut hasher = Sha256::new();
        hasher.update(episode_id.as_bytes());
        hasher.update([0]);
        hasher.update(c.quote.as_bytes());
        let digest = format!("{:x}", hasher.finalize());
        let name = format!("extract_{}.md", &digest[..12]);
        let tmp = out_dir.join(format!(".tmp.{name}"));
        fs::write(&tmp, render(c, &episode_id, &ex.tag, &s1_tag)).map_err(|e| (65, e.to_string()))?;
        fs::rename(&tmp, out_dir.join(name)).map_err(|e| (65, e.to_string()))?;
    }
    eprintln!("memthena-extractor=ok episode={episode_id} sentences={} candidates={} system_one={s1_tag} embedder={emb_tag}", segment(&text).len(), cands.len());
    Ok(0)
}

fn load_extractor() -> Result<Extractor, (i32, String)> {
    let Some(folder) = installed() else {
        return Err((69, format!("the Memthena extractor model is not installed; {INSTALL}")));
    };
    if let Err(class) = onnx::python_runtime_ready() {
        return Err((69, format!("the Memthena extractor needs onnxruntime, tokenizers and numpy in this Python ({class}); install them, then {INSTALL}")));
    }
    let meta_text = fs::read_to_string(folder.join("meta.json")).map_err(|e| (69, e.to_string()))?;
    if !meta_text.contains("\"fact\"") || !meta_text.contains("\"reference\"") {
        return Err((69, format!("extractor model at {} has an unexpected kind list; {INSTALL}", folder.display())));
    }
    let threads = env::var("MEMTHENA_S1_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let session = Session::open(&folder.join("memthena-extractor.int8.onnx"), threads).map_err(|e| (69, e))?;
    let tok = Tokenizer::load(&folder.join("tokenizer/tokenizer.json")).map_err(|e| (69, e))?;
    let threshold = env::var("MEMTHENA_EXTRACT_THRESHOLD").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| json_num(&meta_text, "threshold").unwrap_or(0.5));
    Ok(Extractor {
        session,
        tok,
        temps_worthy: json_temp(&meta_text, "worthy"),
        temps_kind: json_temp(&meta_text, "kind"),
        threshold,
        tag: json_str(&meta_text, "tag").unwrap_or_else(|| "memthena-extractor-int8".into()),
        maxlen: json_num(&meta_text, "maxlen").unwrap_or(128.0) as usize,
    })
}

fn installed() -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(dir) = env::var("MEMTHENA_EXTRACTOR_DIR") {
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir));
        }
    } else {
        let base = env::var("MEMTHENA_S1_MODELS_DIR").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| {
            let home = env::var("HOME").unwrap_or_default();
            let data = env::var("XDG_DATA_HOME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{home}/.local/share"));
            format!("{data}/llm-brain/models")
        });
        dirs.push(PathBuf::from(base).join("memthena-extractor-int8"));
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                dirs.push(dir.join("../models/memthena-extractor-int8"));
            }
        }
    }
    dirs.into_iter().find(|d| d.join("memthena-extractor.int8.onnx").is_file() && d.join("meta.json").is_file() && d.join("tokenizer/tokenizer.json").is_file())
}

fn extract_text(text: &str, ex: &Extractor) -> Result<Vec<Cand>, (i32, String)> {
    let segs = segment(text);
    if segs.is_empty() {
        return Ok(Vec::new());
    }
    let pairs: Vec<(String, String)> = (0..segs.len()).map(|i| render_pair(&segs, i)).collect();
    let scores = score_pairs(ex, &pairs)?;
    let mut out = Vec::new();
    for (seg, (p, kinds)) in segs.iter().zip(scores) {
        if p < ex.threshold || secret_hint().is_match(&seg.text) || seg.text.chars().count() < 12 {
            continue;
        }
        let fine = FINE.iter().enumerate().max_by(|a, b| kinds[a.0].partial_cmp(&kinds[b.0]).unwrap()).unwrap().1;
        let words: Vec<&str> = seg.text.split_whitespace().collect();
        let mut title = words.iter().take(10).cloned().collect::<Vec<_>>().join(" ");
        title = title.trim_end_matches(['.', ',', ';', ':']).to_string();
        if words.len() > 10 {
            title.push_str("...");
        }
        if title.chars().count() > 120 {
            title = title.chars().take(120).collect();
        }
        let kind = match *fine {
            "procedure" => "procedure",
            "reference" => "reference",
            _ => "claim",
        };
        out.push(Cand {
            statement: seg.text.clone(),
            quote: seg.text.clone(),
            title,
            fine: fine.to_string(),
            kind: kind.into(),
            p_extract: p,
            role: seg.role.clone(),
            s1_keep: None,
            s1_lowered: false,
            confidence: 0.0,
            risk: "low".into(),
            protected: false,
        });
    }
    Ok(out)
}

fn score_pairs(ex: &Extractor, pairs: &[(String, String)]) -> Result<Vec<(f64, Vec<f64>)>, (i32, String)> {
    let mut out = Vec::new();
    for chunk in pairs.chunks(32) {
        let encs: Vec<Vec<i64>> = chunk.iter().map(|(a, b)| ex.tok.encode_pair(a, Some(b), ex.maxlen, false)).collect();
        let width = encs.iter().map(Vec::len).max().unwrap_or(1);
        let mut ids = vec![0i64; encs.len() * width];
        let mut mask = vec![0i64; encs.len() * width];
        for (j, enc) in encs.iter().enumerate() {
            for (k, id) in enc.iter().enumerate() {
                ids[j * width + k] = *id;
                mask[j * width + k] = 1;
            }
        }
        let outputs = ex.session.run(&ids, &mask, encs.len(), width, &[("worthy", 1), ("kind", 6)]).map_err(|e| (69, e))?;
        for (j, _) in encs.iter().enumerate() {
            let worthy = outputs[0][j] as f64;
            let mut z: Vec<f64> = (0..6).map(|n| outputs[1][j * 6 + n] as f64 / ex.temps_kind).collect();
            let m = z.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let e: Vec<f64> = z.iter().map(|v| (v - m).exp()).collect();
            let s: f64 = e.iter().sum();
            z = e.into_iter().map(|v| v / s).collect();
            out.push((sig(worthy / ex.temps_worthy), z));
        }
    }
    Ok(out)
}

fn judge(mut cands: Vec<Cand>) -> (Vec<Cand>, String, String) {
    let onnx = s1::onnx_active();
    let emb = embedder_ready();
    let dup_cos = env::var("MEMTHENA_EXTRACT_DUP_COS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.75);
    let mut vecs: HashMap<usize, Option<Vec<f64>>> = HashMap::new();
    let mut kept: Vec<Cand> = Vec::new();
    for mut c in cands.drain(..) {
        let prot = s1::protected(&c.statement);
        c.protected = prot;
        let mut keep = None;
        if onnx && !prot {
            let text = format!("[TYPE] ReviewItem [TITLE] {} [META] review=proposed sens=internal auth=provider [BODY] {}", c.title, c.statement.chars().take(600).collect::<String>());
            keep = s1::prob_pairs("keep", &[(text, None)]).ok().and_then(|v| v.first().copied());
        }
        c.s1_keep = keep;
        let mut dup_at = None;
        for (i, k) in kept.iter().enumerate() {
            if overlap(&c.statement, &k.statement) >= 0.6 {
                dup_at = Some(i);
                break;
            }
            if emb {
                let cv = embed_cached(&mut vecs, &c.statement);
                let kv = embed_cached(&mut vecs, &k.statement);
                if let (Some(a), Some(b)) = (cv, kv) {
                    if cosine(&a, &b) >= dup_cos {
                        dup_at = Some(i);
                        break;
                    }
                }
            }
            if !prot && !k.protected {
                let left = format!("[TYPE] ReviewItem [TITLE] {} [BODY] {}", c.title, c.statement.chars().take(600).collect::<String>());
                let right = format!("[TITLE] {} [BODY] {}", k.title, k.statement.chars().take(400).collect::<String>());
                let p = s1::prob_pairs("dup", &[(left, Some(right))]).ok().and_then(|v| v.first().copied()).unwrap_or(0.0);
                if p >= 0.9 {
                    dup_at = Some(i);
                    break;
                }
            }
        }
        if let Some(i) = dup_at {
            if kept[i].role != "user" && c.role == "user" {
                kept[i] = c;
            }
            continue;
        }
        kept.push(c);
    }
    for c in &mut kept {
        let (conf, lowered) = s1_confidence(c.p_extract, c.s1_keep);
        c.s1_lowered = lowered;
        c.confidence = py_round(conf.clamp(0.0, 1.0), 2);
        c.risk = if c.protected { "medium".into() } else { "low".into() };
    }
    let s1_tag = if s1::model_ready() { s1::active_tag() } else { "none".into() };
    let emb_tag = if emb { "lbembed-v2-int4".into() } else { "none".into() };
    (kept, s1_tag, emb_tag)
}

fn s1_confidence(p_extract: f64, s1_keep: Option<f64>) -> (f64, bool) {
    let p = p_extract.clamp(0.0, 1.0);
    let Some(keep) = s1_keep else {
        return (py_round(p.min(0.89), 2), false);
    };
    if 1.0 - keep >= 0.90 {
        let cap = py_round(promote_floor() - 0.01, 2);
        return (py_round(p.min(cap), 2), p > cap);
    }
    (py_round(p, 2), false)
}

fn promote_floor() -> f64 {
    let v: f64 = env::var("MEMTHENA_REVIEW_MIN_CONFIDENCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0.80);
    v.clamp(0.5, 1.0)
}

fn decide(path: &Path) -> String {
    let (meta, body) = meta_body(path);
    let floor = promote_floor();
    let given: f64 = meta.get("brain_confidence").or_else(|| meta.get("confidence")).and_then(|s| s.trim_matches('"').parse().ok()).unwrap_or(0.85);
    let given = given.clamp(0.0, 1.0);
    let asked = meta.get("brain_commitment_action").map(|s| s.trim_matches('"').to_string()).unwrap_or_default();
    let mut keep = None;
    if s1::onnx_active() && !s1::protected(&body) {
        let title = meta.get("title").cloned().unwrap_or_default();
        let text = format!("[TYPE] ReviewItem [TITLE] {title} [META] review=proposed sens=internal auth=provider [BODY] {}", body.chars().take(600).collect::<String>());
        keep = s1::prob_pairs("keep", &[(text, None)]).ok().and_then(|v| v.first().copied());
    }
    let cap = py_round(floor - 0.01, 2);
    let (action, reason) = if keep.is_some_and(|k| 1.0 - k >= 0.90) {
        ("reverify", "system-one-not-keep".to_string())
    } else if security().is_match(&body) {
        ("reverify", "security-topic".to_string())
    } else if meta.get("brain_risk").or_else(|| meta.get("risk")).map(|s| s.trim_matches('"')) == Some("high") {
        ("reverify", "high-risk".to_string())
    } else if matches!(asked.as_str(), "ask" | "reverify" | "use-now") {
        ("reverify", format!("provider-{asked}"))
    } else if given < floor {
        ("reverify", "provider-unsure".to_string())
    } else if keep.is_some() {
        ("persist", "system-one-keep".to_string())
    } else {
        ("persist", "provider-confident".to_string())
    };
    let conf = if action == "reverify" { given.min(cap) } else { given.min(0.89) };
    format!("{action}\t{reason}\t{conf:.2}")
}

fn render(c: &Cand, episode_id: &str, tag: &str, s1_tag: &str) -> String {
    let s1_note = if c.s1_keep.is_none() {
        format!("{s1_tag} (no keep opinion)")
    } else if c.s1_lowered {
        format!("{s1_tag} (lowered: not keep)")
    } else {
        s1_tag.to_string()
    };
    let (action, reason) = decision(c);
    format!(
        "---\ntype: ReviewItem\ntitle: {}\nbrain_review_kind: {}\nbrain_confidence: {:.2}\nbrain_risk: {}\nbrain_sensitivity: internal\nbrain_loading_temperature: warm\nbrain_source_authority: provider\nbrain_authority_origin: provider\nbrain_provider_id: memthena-extractor\nbrain_provider_version: {}\nbrain_provenance: {}\nbrain_evidence_quote: {}\nbrain_writer_model: {}\nbrain_extract_kind: {}\nbrain_extract_score: {:.3}\nbrain_system_one: {}\nbrain_commitment_action: {action}\nbrain_commitment_reason: {}\n---\n# {}\n\n{}\n",
        q(&c.title), c.kind, c.confidence, c.risk, q("1"), q(&format!("episode://{episode_id}")), q(&c.quote), q(tag), c.fine, c.p_extract, q(&s1_note), q(reason), c.title, c.statement
    )
}

fn decision(c: &Cand) -> (&'static str, &'static str) {
    if c.s1_lowered || c.s1_keep.is_some_and(|k| 1.0 - k >= 0.90) {
        ("reverify", "system-one-not-keep")
    } else if security().is_match(&c.statement) {
        ("reverify", "security-topic")
    } else {
        ("persist", "extractor-confident")
    }
}

fn load_episode(request: &Path) -> Result<(String, String), (i32, String)> {
    let text = fs::read_to_string(request).map_err(|e| (65, format!("cannot read request: {e}")))?;
    let (_, body) = split_frontmatter(&text);
    let marker = body.find("\n## Episode\n").ok_or((65, "request has no Episode section".into()))?;
    let episode_text = body[marker + "\n## Episode\n".len()..].trim_start_matches('\n').to_string();
    let (meta, episode_body) = split_frontmatter(&episode_text);
    let episode_id = meta.get("brain_episode_id").cloned().unwrap_or_default();
    if !episode_id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')) || episode_id.is_empty() {
        return Err((65, "request episode has no valid brain_episode_id".into()));
    }
    let source_ref = meta.get("brain_source_ref").cloned().unwrap_or_default();
    let project = request.canonicalize().ok().and_then(|p| p.parent().and_then(|p| p.parent()).map(Path::to_path_buf));
    if source_ref.starts_with("sources/") && !source_ref.split('/').any(|p| p == "..") {
        if let Some(project) = project {
            let source = project.join(&source_ref);
            if source.is_file() && !source.is_symlink() {
                if let Ok(bytes) = fs::read(&source) {
                    let slice = &bytes[..bytes.len().min(1024 * 1024)];
                    return Ok((episode_id, String::from_utf8_lossy(slice).into_owned()));
                }
            }
        }
    }
    Ok((episode_id, episode_body))
}

fn split_frontmatter(text: &str) -> (HashMap<String, String>, String) {
    if !text.starts_with("---\n") {
        return (HashMap::new(), text.to_string());
    }
    match frontmatter::parse_text(text, text.as_bytes().to_vec()) {
        Ok(doc) => {
            let mut meta = HashMap::new();
            for (k, _) in &doc.fields {
                meta.insert(k.clone(), doc.text(k));
            }
            (meta, doc.body.trim_start_matches('\n').to_string())
        }
        Err(_) => (HashMap::new(), text.to_string()),
    }
}

fn meta_body(path: &Path) -> (HashMap<String, String>, String) {
    let Ok(text) = fs::read_to_string(path) else { return (HashMap::new(), String::new()) };
    let (meta, body) = split_frontmatter(&text);
    let lines: Vec<&str> = body.lines().filter(|ln| !ln.starts_with("# ")).collect();
    (meta, lines.join("\n").trim().to_string())
}

struct Seg { speaker: String, role: String, text: String, turn: i32 }

fn segment(text: &str) -> Vec<Seg> {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end) = lines.iter().skip(1).position(|l| *l == "---") {
            lines = lines[end + 2..].to_vec();
        }
    }
    let mut out = Vec::new();
    let mut speaker = String::new();
    let mut role = "note".to_string();
    let mut turn = -1;
    let mut in_fence = false;
    let mut buffer: Vec<String> = Vec::new();
    let flush = |buffer: &mut Vec<String>, out: &mut Vec<Seg>, speaker: &str, role: &str, turn: i32| {
        if !buffer.is_empty() {
            for sentence in sentences(&buffer.join(" ")) {
                if sentence.chars().count() >= 2 {
                    out.push(Seg { speaker: speaker.to_string(), role: role.to_string(), text: sentence, turn });
                }
            }
        }
        buffer.clear();
    };
    for raw in lines {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            flush(&mut buffer, &mut out, &speaker, &role, turn);
            in_fence = !in_fence;
            continue;
        }
        if in_fence { continue; }
        let stripped = line.trim();
        if stripped.is_empty() {
            flush(&mut buffer, &mut out, &speaker, &role, turn);
            continue;
        }
        if heading().is_match(stripped) || rule().is_match(stripped) {
            flush(&mut buffer, &mut out, &speaker, &role, turn);
            continue;
        }
        if let Some(caps) = speaker_re().captures(line) {
            let who = caps.name("who").unwrap().as_str();
            if role_of(who).is_some() || who.chars().next().is_some_and(|c| c.is_uppercase()) {
                flush(&mut buffer, &mut out, &speaker, &role, turn);
                speaker = who.to_string();
                role = role_of(who).unwrap_or("user").to_string();
                turn += 1;
                buffer = vec![caps.name("rest").unwrap().as_str().to_string()];
                continue;
            }
        }
        if let Some(caps) = bullet().captures(line) {
            flush(&mut buffer, &mut out, &speaker, &role, turn);
            if speaker.is_empty() {
                turn += 1;
            }
            buffer = vec![caps.get(1).unwrap().as_str().to_string()];
            flush(&mut buffer, &mut out, &speaker, &role, turn);
            continue;
        }
        if speaker.is_empty() && buffer.is_empty() {
            turn += 1;
        }
        buffer.push(stripped.to_string());
    }
    flush(&mut buffer, &mut out, &speaker, &role, turn);
    out
}

fn sentences(text: &str) -> Vec<String> {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (hidden, keep) = protect(&joined);
    let mut parts = Vec::new();
    let mut start = 0;
    for (piece_end, next_start) in boundaries(&hidden) {
        let piece = hidden[start..piece_end].trim();
        if abbrev().is_match(piece) {
            continue;
        }
        if !piece.is_empty() {
            parts.push(piece.to_string());
        }
        start = next_start;
    }
    let tail = hidden[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_string());
    }
    parts.into_iter().map(|p| restore(&p, &keep)).collect()
}

fn protect(text: &str) -> (String, Vec<String>) {
    let mut keep = Vec::new();
    let mut stash = |text: &str, re: &Regex| {
        re.replace_all(text, |caps: &regex::Captures| {
            keep.push(caps[0].to_string());
            format!("\u{0}{}\u{0}", keep.len() - 1)
        }).into_owned()
    };
    let mut text = stash(text, &Regex::new(r"`[^`\n]*`").unwrap());
    text = stash(&text, &Regex::new(r"\bhttps?://\S+").unwrap());
    text = stash(&text, &Regex::new(r"\b\d+\.\d+").unwrap());
    (text, keep)
}

fn restore(text: &str, keep: &[String]) -> String {
    Regex::new(r"\x00(\d+)\x00").unwrap().replace_all(text, |caps: &regex::Captures| {
        keep.get(caps[1].parse::<usize>().unwrap_or(0)).cloned().unwrap_or_default()
    }).into_owned()
}

fn render_pair(segs: &[Seg], i: usize) -> (String, String) {
    let prev = if i > 0 { segs[i - 1].text.chars().take(200).collect::<String>() } else { String::new() };
    let next = if i + 1 < segs.len() { segs[i + 1].text.chars().take(200).collect::<String>() } else { String::new() };
    (format!("[{}] {}", segs[i].role.to_uppercase(), segs[i].text), format!("[PREV] {prev} [NEXT] {next}"))
}

fn match_record(candidate: &Path, project: &Path) -> String {
    let (cmeta, cbody) = meta_body(candidate);
    if cbody.is_empty() { return "none".into(); }
    if ["brain_state_key", "brain_supersedes", "brain_version_of", "brain_conflicts"].iter().any(|k| cmeta.get(*k).is_some_and(|v| !v.is_empty())) {
        return "none".into();
    }
    let merge_cos = env::var("MEMTHENA_MERGE_COS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.85);
    let contra_cos = env::var("MEMTHENA_CONTRADICT_COS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.70);
    let retracted: HashSet<String> = fs::read_dir(project.join("okf/retractions")).ok().map(|rd| rd.flatten().map(|e| e.path().file_stem().unwrap_or_default().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let replaced = superseded_refs(project);
    let cvec = embed_text(&cbody);
    let cprot = s1::protected(&cbody);
    let ckey = audience_key(&cmeta, &cbody);
    let mut contra: Option<(f64, String, String, (bool, f64))> = None;
    let mut best: Option<(f64, String, HashMap<String, String>)> = None;
    for sub in ["claims", "procedures", "references"] {
        let dir = project.join("okf").join(sub);
        let mut names: Vec<_> = fs::read_dir(&dir).ok().map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        names.sort();
        for rec in names {
            if rec.extension().and_then(|s| s.to_str()) != Some("md") { continue; }
            let rel = rec.strip_prefix(project).unwrap_or(&rec).to_string_lossy().replace('\\', "/");
            let stem = rec.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if retracted.contains(&stem) || replaced.contains(&stem) || replaced.contains(&rel) { continue; }
            let (meta, body) = meta_body(&rec);
            if body.is_empty() || meta.get("status").map(|s| s.as_str()).unwrap_or("stable") != "stable" { continue; }
            if meta.get("brain_state_key").is_some_and(|s| !s.is_empty()) { continue; }
            if audience_key(&meta, &body) != ckey { continue; }
            let mut score: f64 = if norm(&body) == norm(&cbody) { 1.0 } else { 0.0 };
            if score < 1.0 {
                if let (Some(a), Some(b)) = (&cvec, embed_text(&body)) {
                    score = score.max(cosine(a, &b));
                }
            }
            if score < 1.0 {
                let why = contradicts(&cbody, &body, score >= contra_cos);
                if !why.is_empty() {
                    let rank = (meta.get("brain_commitment_action").map(|s| s.trim_matches('"')) != Some("reverify"), score);
                    if contra.as_ref().map(|c| rank > c.3).unwrap_or(true) {
                        contra = Some((score, rel.clone(), why, rank));
                    }
                    continue;
                }
            }
            if score < merge_cos && !cprot && !s1::protected(&body) {
                let title = cmeta.get("title").cloned().unwrap_or_default();
                let left = format!("[TYPE] ReviewItem [TITLE] {title} [BODY] {}", cbody.chars().take(600).collect::<String>());
                let right = format!("[TITLE] {} [BODY] {}", meta.get("title").cloned().unwrap_or_default(), body.chars().take(400).collect::<String>());
                if let Ok(ps) = s1::prob_pairs("dup", &[(left, Some(right))]) {
                    if ps.first().copied().unwrap_or(0.0) >= 0.90 {
                        score = score.max(merge_cos);
                    }
                }
            }
            if score >= merge_cos && best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, rel, meta));
            }
        }
    }
    if let Some(contra) = contra {
        if best.as_ref().map(|b| b.0 < 1.0).unwrap_or(true) {
            return format!("contra\t{}\t{:.3}\t{}", contra.1, contra.0, contra.2);
        }
    }
    let Some((score, rel, meta)) = best else { return "none".into() };
    let origins = record_origins(project, &meta);
    let cprov = cmeta.get("brain_provenance").cloned().unwrap_or_default();
    let chash = episode_hash(project, &cprov);
    let hashes: HashSet<String> = origins.iter().map(|o| episode_hash(project, o)).filter(|h| !h.is_empty()).collect();
    let independent = !cprov.is_empty() && !origins.iter().any(|o| o == &cprov) && !( !chash.is_empty() && hashes.contains(&chash));
    let tentative = meta.get("brain_commitment_action").map(|s| s.as_str()) == Some("reverify");
    format!("dup\t{rel}\t{score:.3}\t{}\t{}", independent as i32, tentative as i32)
}

fn stale(new_record: &Path, project: &Path) -> Vec<String> {
    let (nmeta, nbody) = meta_body(new_record);
    if nbody.is_empty() { return Vec::new(); }
    let nkey = audience_key(&nmeta, &nbody);
    let contra_cos = env::var("MEMTHENA_CONTRADICT_COS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.70);
    let nvec = embed_text(&nbody);
    let mut out = Vec::new();
    for sub in ["claims", "procedures", "references"] {
        let dir = project.join("okf").join(sub);
        let mut names: Vec<_> = fs::read_dir(&dir).ok().map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        names.sort();
        for rec in names {
            if rec.canonicalize().ok() == new_record.canonicalize().ok() { continue; }
            let (meta, body) = meta_body(&rec);
            if body.is_empty() || meta.get("brain_commitment_action").map(|s| s.trim_matches('"')) != Some("reverify") || meta.get("brain_state_key").is_some_and(|s| !s.is_empty()) {
                continue;
            }
            if audience_key(&meta, &body) != nkey { continue; }
            let near = match (&nvec, embed_text(&body)) {
                (Some(a), Some(b)) => cosine(a, &b) >= contra_cos,
                _ => false,
            };
            if !contradicts(&nbody, &body, near).is_empty() {
                out.push(rec.strip_prefix(project).unwrap_or(&rec).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

fn audience_key(meta: &HashMap<String, String>, body: &str) -> (bool, Vec<String>, Vec<String>, String, String, String) {
    let mut share = scalar(meta.get("brain_share_scope"));
    if share == "all-agents" { share.clear(); }
    let owner = scalar(meta.get("brain_owner_only")).eq_ignore_ascii_case("true")
        || matches!(scalar(meta.get("brain_sensitivity").or_else(|| meta.get("sensitivity"))).to_lowercase().as_str(), "private" | "restricted")
        || matches!(share.as_str(), "this-owner" | "this-agent")
        || crate::visibility::secret_bearing(body.as_bytes())
        || owner_topic().is_match(&format!("{}\n{body}", meta.get("title").cloned().unwrap_or_default()));
    let mut principal: Vec<String> = ids(meta.get("brain_principal"));
    if owner {
        let drop = env::var("MEMTHENA_OWNER_PRINCIPAL").unwrap_or_default();
        principal.retain(|p| p != &drop);
    }
    principal.sort();
    (owner, principal, ids(meta.get("brain_audience")), share, scalar(meta.get("brain_share_owner")), scalar(meta.get("brain_share_agent")))
}

fn contradicts(new: &str, old: &str, near: bool) -> String {
    if compat().is_match(new) { return String::new(); }
    let why = structural(new, old);
    if !why.is_empty() || !near { return why; }
    let (cn, vn, negn) = tokens(new);
    let (co, vo, nego) = tokens(old);
    let sn: HashSet<_> = cn.iter().cloned().collect();
    let so: HashSet<_> = co.iter().cloned().collect();
    let shared: HashSet<_> = sn.intersection(&so).cloned().collect();
    if sn.is_empty() || so.is_empty() { return String::new(); }
    let overlap = shared.len() as f64 / sn.len().min(so.len()) as f64;
    let dn: HashSet<_> = sn.difference(&so).cloned().collect();
    let d_o: HashSet<_> = so.difference(&sn).cloned().collect();
    if (negn % 2) != (nego % 2) && dn.is_empty() && d_o.is_empty() && shared.len() >= 2 {
        return "negation".into();
    }
    if stop_cues().is_match(new) && !stop_cues().is_match(old) && shared.len() >= 3 && overlap >= 0.75 {
        let clause = new.split(|c| matches!(c, ',' | ';' | ':' | '.' | '(' | ')')).find(|c| stop_cues().is_match(c)).unwrap_or("");
        let stopped: HashSet<_> = tokens(clause).0.into_iter().collect();
        let stopped_shared = stopped.intersection(&shared).count();
        if stopped_shared >= 2 && stopped_shared > stopped.intersection(&dn).count() {
            return "stopped".into();
        }
    }
    if (negn % 2) == (nego % 2) && !dn.is_empty() && !d_o.is_empty() && dn.len() <= 3 && d_o.len() <= 3 && shared.len() >= 3 && overlap >= 0.6 {
        let days_only = dn.union(&d_o).all(|w| day_names().contains(&stem(w).as_str()));
        if dn.is_subset(&vn) && d_o.is_subset(&vo) && !(negn % 2 == 1 && days_only) {
            return "value".into();
        }
    }
    if (negn % 2) == (nego % 2) && !dn.is_empty() && !d_o.is_empty() && dn.len() <= 2 && d_o.len() <= 2 && shared.len() >= 3 && overlap >= 0.6 {
        let cleaned = not_change().replace_all(new, " ");
        if change_cues().is_match(&cleaned) && cn.get(..2) == co.get(..2) {
            return "value".into();
        }
    }
    String::new()
}

fn structural(new: &str, old: &str) -> String {
    if compat().is_match(new) { return String::new(); }
    for (holders_n, role_n, obj_n) in roles(new) {
        for (holders_o, role_o, obj_o) in roles(old) {
            if role_n == role_o && obj_n == obj_o && holders_n.len() == 1 && holders_o.len() == 1 && holders_n != holders_o {
                return "holder".into();
            }
        }
    }
    let moves = seats(new, true);
    if !moves.is_empty() {
        let mut seats_old = seats(old, false);
        seats_old.extend(seats(old, true));
        for (who, team) in &moves {
            for (who_o, team_o) in &seats_old {
                if who == who_o && team != team_o && !team.is_subset(team_o) && !team_o.is_subset(team) {
                    return "moved".into();
                }
            }
        }
    }
    let (dn, rn) = day_set(new);
    let (d_o, ro) = day_set(old);
    let negn = tokens(new).2 % 2;
    let nego = tokens(old).2 % 2;
    if !dn.is_empty() && !d_o.is_empty() && dn != d_o && negn == nego && negn == 0 {
        let shared: HashSet<_> = rn.intersection(&ro).cloned().collect();
        if shared.len() >= 2 && shared.len() as f64 / rn.len().min(ro.len()) as f64 >= 0.75 {
            return "days".into();
        }
    }
    String::new()
}

fn tokens(text: &str) -> (Vec<String>, HashSet<String>, i32) {
    let text = Regex::new(r"n't\b").unwrap().replace_all(text, " not");
    let mut content = Vec::new();
    let mut values = HashSet::new();
    let mut neg = 0;
    let mut first = true;
    for raw in token_re().find_iter(&text) {
        let raw = raw.as_str();
        let low = raw.to_lowercase();
        if neg_words().contains(low.as_str()) {
            neg += 1;
            first = false;
            continue;
        }
        if stopwords().contains(low.as_str()) {
            first = false;
            continue;
        }
        content.push(low.clone());
        let stem = stem(&low);
        if raw.chars().any(|c| c.is_ascii_digit()) || days().contains(stem.as_str()) || days().contains(low.as_str()) || raw.chars().any(|c| "-_./".contains(c)) || (raw.chars().next().is_some_and(|c| c.is_uppercase()) && !first) {
            values.insert(low);
        }
        first = false;
    }
    (content, values, neg)
}

fn roles(text: &str) -> Vec<(Vec<String>, String, HashSet<String>)> {
    let mut out = Vec::new();
    for clause in clauses(text) {
        let Some(caps) = role_re().captures(&clause) else { continue };
        let Some(who) = people(caps.name("who").unwrap().as_str()) else { continue };
        let verb = caps.name("verb").unwrap().as_str().to_lowercase();
        let role = role_name(&verb);
        let obj = words(&obj_tail().replace(caps.name("obj").unwrap().as_str(), ""), None);
        if !obj.is_empty() {
            out.push((who, role, obj));
        }
    }
    out
}

fn seats(text: &str, moving: bool) -> Vec<(String, HashSet<String>)> {
    let mut out = Vec::new();
    let re = if moving { move_re() } else { seat_re() };
    for clause in clauses(text) {
        let Some(caps) = re.captures(&clause) else { continue };
        let Some(who) = people(caps.name("who").unwrap().as_str()) else { continue };
        let team = words(&obj_tail().replace(caps.name("team").unwrap().as_str(), ""), Some(team_filler()));
        if who.len() == 1 && !team.is_empty() {
            out.push((who[0].clone(), team));
        }
    }
    out
}

fn day_set(text: &str) -> (HashSet<String>, HashSet<String>) {
    let mut days = HashSet::new();
    let mut rest = HashSet::new();
    for w in tokens(&clauses(text).join(" ")).0 {
        let stem = stem(&w);
        if day_names().contains(stem.as_str()) {
            days.insert(stem);
        } else {
            rest.insert(w);
        }
    }
    (days, rest)
}

fn clauses(text: &str) -> Vec<String> {
    Regex::new(r"[.;:!?]\s+|\s+-\s+|^\s*|\s*\n\s*").unwrap().split(text).filter_map(|part| {
        let part = discourse().replace(part.trim(), "").trim_matches([' ', ',']).to_string();
        if part.is_empty() { None } else { Some(part) }
    }).collect()
}

fn words(text: &str, drop: Option<&HashSet<&str>>) -> HashSet<String> {
    token_re().find_iter(text).map(|m| m.as_str().to_lowercase()).filter(|w| !stopwords().contains(w.as_str()) && !neg_words().contains(w.as_str()) && drop.map(|d| !d.contains(w.as_str())).unwrap_or(true)).collect()
}

fn people(who: &str) -> Option<Vec<String>> {
    let names: Vec<String> = Regex::new(r"\s*(?:,|\band\b|&)\s*").unwrap().split(who).map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).collect();
    if names.is_empty() || names.iter().any(|n| not_people().contains(n.split_whitespace().next().unwrap_or(""))) {
        None
    } else {
        Some(names)
    }
}

fn superseded_refs(project: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    let okf = project.join("okf");
    if !okf.is_dir() { return out; }
    for rec in walk_md(&okf) {
        let (meta, _) = meta_body(&rec);
        for part in meta.get("brain_supersedes").cloned().unwrap_or_default().split(|c| matches!(c, ',' | '[' | ']')) {
            let r = part.trim().trim_matches(|c| c == '"' || c == '\'');
            if !r.is_empty() {
                out.insert(r.to_string());
                out.insert(Path::new(r).file_stem().unwrap_or_default().to_string_lossy().into_owned());
            }
        }
        if meta.get("status").map(|s| s.trim_matches('"')) == Some("deprecated") && meta.get("superseded_by").is_some_and(|s| !s.trim_matches('"').is_empty()) {
            out.insert(rec.strip_prefix(project).unwrap_or(&rec).to_string_lossy().replace('\\', "/"));
            out.insert(rec.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        }
    }
    out
}

fn record_origins(project: &Path, meta: &HashMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    let prov = meta.get("brain_provenance").cloned().unwrap_or_default();
    if let Some(id) = prov.strip_prefix("review://") {
        let (rmeta, _) = meta_body(&project.join("review").join(format!("{id}.md")));
        if let Some(p) = rmeta.get("brain_provenance") {
            out.push(p.clone());
        }
    } else if !prov.is_empty() {
        out.push(prov);
    }
    for part in meta.get("brain_corroborating_sources").cloned().unwrap_or_default().split(',') {
        if !part.trim().is_empty() {
            out.push(part.trim().to_string());
        }
    }
    out
}

fn episode_hash(project: &Path, episode_ref: &str) -> String {
    let Some(want) = episode_ref.strip_prefix("episode://") else { return String::new() };
    for ep in walk_md(&project.join("episodes")) {
        let text = fs::read_to_string(&ep).unwrap_or_default();
        let head: String = text.chars().take(4000).collect();
        let (meta, _) = split_frontmatter(&head);
        if meta.get("brain_episode_id").map(|s| s.as_str()) == Some(want) {
            return meta.get("brain_source_hash_sha256").or_else(|| meta.get("brain_source_hash")).cloned().unwrap_or_default();
        }
    }
    String::new()
}

fn walk_md(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            out.extend(walk_md(&path));
        } else if path.extension().and_then(|s| s.to_str()) == Some("md") {
            out.push(path);
        }
    }
    out
}

fn embedder_ready() -> bool {
    model_bin().is_file()
}
fn model_bin() -> PathBuf {
    if let Ok(path) = env::var("LBEMBED_MODEL") {
        if !path.is_empty() { return PathBuf::from(path); }
    }
    env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("../models/lbembed-v2-int4.bin"))).unwrap_or_else(|| PathBuf::from("models/lbembed-v2-int4.bin"))
}
fn embed_text(text: &str) -> Option<Vec<f64>> {
    if !embedder_ready() { return None; }
    let exe = env::current_exe().ok()?;
    let mut child = Command::new(exe).args(["lbembed", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    child.stdin.as_mut()?.write_all(text.as_bytes()).ok()?;
    let output = child.wait_with_output().ok()?;
    if !output.status.success() { return None; }
    Some(String::from_utf8_lossy(&output.stdout).split_whitespace().filter_map(|p| p.parse().ok()).collect())
}
fn embed_cached(cache: &mut HashMap<usize, Option<Vec<f64>>>, text: &str) -> Option<Vec<f64>> {
    let key = text.as_ptr() as usize;
    cache.entry(key).or_insert_with(|| embed_text(text)).clone()
}
fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let na = a.iter().map(|x| x * x).sum::<f64>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f64>().sqrt();
    if na == 0.0 || nb == 0.0 { 0.0 } else { a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>() / (na * nb) }
}
fn overlap(a: &str, b: &str) -> f64 {
    let x: HashSet<_> = word3().find_iter(&a.to_lowercase()).map(|m| m.as_str().to_string()).collect();
    let y: HashSet<_> = word3().find_iter(&b.to_lowercase()).map(|m| m.as_str().to_string()).collect();
    if x.is_empty() || y.is_empty() { 0.0 } else { x.intersection(&y).count() as f64 / x.len().min(y.len()) as f64 }
}
fn norm(text: &str) -> String {
    Regex::new(r"[a-z0-9]+").unwrap().find_iter(&text.to_lowercase()).map(|m| m.as_str()).collect::<Vec<_>>().join(" ")
}
fn scalar(value: Option<&String>) -> String {
    value.map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string()).unwrap_or_default()
}
fn ids(value: Option<&String>) -> Vec<String> {
    let text = value.cloned().unwrap_or_default().replace(['[', ']', '"', '\''], "");
    let mut out: Vec<String> = text.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}
fn q(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
fn sig(x: f64) -> f64 { 1.0 / (1.0 + (-x.clamp(-60.0, 60.0)).exp()) }
fn stem(word: &str) -> String { word.strip_suffix('s').unwrap_or(word).to_string() }
fn role_of(who: &str) -> Option<&'static str> {
    match who.to_lowercase().as_str() {
        "user" | "human" => Some("user"),
        "assistant" | "ai" | "model" | "agent" => Some("assistant"),
        "system" => Some("system"),
        "tool" => Some("tool"),
        _ => None,
    }
}
fn role_name(verb: &str) -> String {
    for (name, pat) in [("own", r"owns|own|is the owner of|are the owners of"), ("lead", r"leads|lead|is the lead (?:on|for|of)|heads"), ("manage", r"manages|manage"), ("maintain", r"maintains|maintain"), ("responsible", r"is responsible for|are responsible for|is accountable for|is in charge of|are in charge of"), ("oncall", r"is on[- ]call for|are on[- ]call for|is on[- ]call")] {
        if Regex::new(&format!("^(?:{pat})$")).unwrap().is_match(verb) { return name.into(); }
    }
    String::new()
}
fn json_num(text: &str, key: &str) -> Option<f64> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)?;
    let rest = text[at + pat.len()..].trim_start_matches([' ', ':']);
    rest.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).next()?.parse().ok()
}
fn json_str(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)?;
    let rest = text[at + pat.len()..].trim_start_matches([' ', ':']);
    let rest = rest.strip_prefix('"')?;
    Some(rest.split('"').next()?.to_string())
}
fn json_temp(text: &str, key: &str) -> f64 {
    let Some(at) = text.find("\"temps\"") else { return 1.0 };
    json_num(&text[at..], key).unwrap_or(1.0)
}
fn seg_json(seg: &Seg) -> String {
    format!("{{\"speaker\": {}, \"role\": {}, \"text\": {}, \"turn\": {}}}", q(&seg.speaker), q(&seg.role), q(&seg.text), seg.turn)
}
fn score_json(c: &Cand) -> String {
    format!("{{\"fine\": {}, \"kind\": {}, \"confidence\": {}, \"p_extract\": {}, \"s1_keep\": {}, \"s1_lowered\": {}, \"role\": {}, \"text\": {}}}", q(&c.fine), q(&c.kind), c.confidence, c.p_extract, c.s1_keep.map(|v| v.to_string()).unwrap_or_else(|| "null".into()), c.s1_lowered, q(&c.role), q(&c.statement))
}
fn audience_json(key: &(bool, Vec<String>, Vec<String>, String, String, String)) -> String {
    format!("[{}, {}, {}, {}, {}, {}]", if key.0 { "true" } else { "false" }, json_list(&key.1), json_list(&key.2), q(&key.3), q(&key.4), q(&key.5))
}
fn json_list(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|s| q(s)).collect::<Vec<_>>().join(", "))
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}
fn speaker_re() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"^\s*(?:[-*]\s+)?(?:\*\*|__)?\[?(?P<who>user|assistant|system|tool|human|ai|model|agent|[A-Z][A-Za-z0-9_.-]{0,30})\]?(?:\*\*|__)?\s*:(?:\*\*|__)?\s+(?P<rest>.*)$") }
fn heading() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"^#{1,6}\s") }
fn rule() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"^[-*_=]{3,}$") }
fn bullet() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"^\s*(?:[-*+]|\d+[.)])\s+(.*)$") }
fn abbrev() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)(?:\b(?:e\.g|i\.e|etc|vs|approx|incl|no|fig|cf|al|Mr|Mrs|Ms|Dr|St|Jr|Sr)\.)$") }
fn boundaries(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i].1, '.' | '!' | '?') {
            let mut j = i + 1;
            while j < chars.len() && matches!(chars[j].1, '"' | '\'' | ')' | ']') {
                j += 1;
            }
            let ws = j;
            while j < chars.len() && chars[j].1.is_whitespace() {
                j += 1;
            }
            if j > ws && j < chars.len() {
                let mut k = j;
                if matches!(chars[k].1, '"' | '\'' | '(' | '[' | '`' | '*') {
                    k += 1;
                }
                if k < chars.len() && (chars[k].1.is_ascii_uppercase() || chars[k].1.is_ascii_digit()) {
                    let piece_end = chars[i].0 + chars[i].1.len_utf8();
                    let next = if j < chars.len() { chars[j].0 } else { text.len() };
                    out.push((piece_end, next));
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}
fn secret_hint() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)-----BEGIN [A-Z ]*PRIVATE KEY-----|(?:^|[^A-Za-z0-9_])(?:sk-|AKIA|gh[pousr]_|xox[baprs]-)[A-Za-z0-9_-]{8,}|(?:api[_-]?key|secret|password|passwd|token)\s*[:=]") }
fn security() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)security|authenticat|credential|secret|password|private key|\bssh\b") }
fn word3() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"[a-z0-9]{3,}") }
fn owner_topic() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)health|clinical|medical|medication|privacy|private life|legal|lawyer|finance|financial|payment|tax\b|bank") }
fn compat() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)\balso\b|\btoo\b|\bas well\b|\badditionally\b|\bboth\b|\bin addition\b") }
fn stop_cues() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)\bno longer\b|\bany ?more\b|\binstead of\b|\bstopped\b|\breplaced\b|\bdropped\b") }
fn change_cues() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)\bnow\b|\bmoved\b|\bswitched\b|\bchanged\b|\bmigrated\b|\bno longer\b|\bany ?more\b|\binstead\b") }
fn not_change() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)\bfrom now on\b|\bfor now\b|\bright now\b|\bjust now\b|\bby now\b|\bnow and then\b") }
fn token_re() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"[A-Za-z0-9][A-Za-z0-9._/-]*[A-Za-z0-9]|[A-Za-z0-9]") }
fn discourse() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)^(?:(?:also|so|and|but|ok|okay|noted|understood|got it|right|fyi|btw|heads up|update|note|reminder|quick note|for the record|just so you know|as of today|today)\b[\s,:.!-]*)+") }
fn obj_tail() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"(?i)\b(?:now|too|also|as well|these days|going forward|from now on|again|for now|for the moment)\b.*$") }
fn role_re() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); RE.get_or_init(|| Regex::new(&format!(r"^(?P<who>{name}(?:\s*(?:,|\band\b|&)\s*{name})*)\s+(?:now\s+|still\s+|currently\s+|officially\s+)?(?P<verb>(?:owns|own|is the owner of|are the owners of)|(?:leads|lead|is the lead (?:on|for|of)|heads)|(?:manages|manage)|(?:maintains|maintain)|(?:is responsible for|are responsible for|is accountable for|is in charge of|are in charge of)|(?:is on[- ]call for|are on[- ]call for|is on[- ]call))\b\s*(?P<obj>[^.;!?]*)", name = r"[A-Z][a-z]+(?:['-][A-Za-z]+)?(?:\s+[A-Z][a-z]+)?")).unwrap()) }
fn move_re() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"^(?P<who>[A-Z][a-z]+(?:['-][A-Za-z]+)?(?:\s+[A-Z][a-z]+)?)\s+(?:has\s+|have\s+|just\s+|recently\s+|now\s+|officially\s+)*(?P<verb>moved|switched|transferred|rotated|went|is moving|was moved|is joining|joined|has joined)(?:\s+over)?(?:\s+(?:to|into|onto|across to))?\s+(?P<team>[^.;!?]*)") }
fn seat_re() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); re(&RE, r"^(?P<who>[A-Z][a-z]+(?:['-][A-Za-z]+)?(?:\s+[A-Z][a-z]+)?)\s+(?:now\s+|still\s+|currently\s+)*(?:(?:works|worked|sits|sat|belongs)\s+(?:on|in|with|for|to)|(?:is|was)\s+(?:on|in|with|part of|a member of)|joined|moved\s+(?:to|into))\s+(?P<team>[^.;!?]*)") }
fn neg_words() -> HashSet<&'static str> { ["not", "no", "never", "none", "nobody", "nothing", "neither", "nor", "without"].into_iter().collect() }
fn stopwords() -> HashSet<&'static str> { ["the","a","an","to","of","on","in","for","and","or","is","are","was","were","be","been","it","its","we","our","us","with","at","by","as","that","this","these","those","just","only","will","still","has","have","had","do","does","did","there","their","they","now","longer","any","more","anymore","instead","so","then","from","into","after","before"].into_iter().collect() }
fn days() -> HashSet<&'static str> { ["monday","tuesday","wednesday","thursday","friday","saturday","sunday","january","february","march","april","may","june","july","august","september","october","november","december","weekday","weekend","daily","weekly","monthly","nightly","am","pm"].into_iter().collect() }
fn day_names() -> HashSet<&'static str> { ["monday","tuesday","wednesday","thursday","friday","saturday","sunday","weekday","weekend","january","february","march","april","may","june","july","august","september","october","november","december"].into_iter().collect() }
fn team_filler() -> &'static HashSet<&'static str> { static SET: OnceLock<HashSet<&'static str>> = OnceLock::new(); SET.get_or_init(|| ["team","squad","group","crew","org","department","dept","now","today","these","days","again"].into_iter().collect()) }
fn not_people() -> HashSet<&'static str> { ["the","we","i","you","they","it","this","that","our","my","your","their","its","every","each","all","any","nobody","someone","everyone","he","she","there","here","who","which"].into_iter().collect() }
