//! Prebuilt lexical snapshot written by index build and read by plain search.

use crate::bm25::{self, LexDoc, PreparedDoc};
use crate::frontmatter::Document;
use crate::vault::{self, Record, SearchOpts};
use crate::visibility::Caller;
use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

const MAGIC: &[u8; 8] = b"MEMSNAP2";

pub(crate) fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86400;
    let rem = secs % 86400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

struct SnapDoc {
    rel: String,
    prepared: PreparedDoc,
    display: [String; 6],
    stale_after: String,
}

pub fn write(
    project: &Path,
    out_dir: &Path,
    records: &[Record],
    retracted: &HashSet<String>,
) -> Result<(), String> {
    let opts = SearchOpts {
        query: String::new(),
        principal: String::new(),
        strict: false,
        include_proposed: false,
        include_cold: false,
        historical: false,
        topic: String::new(),
        as_of: String::new(),
        now: utc_now(),
        profile: "v2".to_string(),
        hints: Vec::new(),
        owner: String::new(),
        agent: String::new(),
    };
    let supersession = vault::supersession_targets(records, retracted);
    let caller = Caller {
        principal: "",
        strict: false,
        owner: "",
        agent: "",
    };
    let mut lex = Vec::new();
    let mut kept = Vec::new();
    let mut candidates = Vec::new();
    for record in records {
        if !vault::eligible_static(project, record, retracted, &supersession, &opts, &caller) {
            continue;
        }
        let Some(doc) = record.doc.as_ref() else {
            continue;
        };
        let valid_from = doc.text("brain_valid_from");
        let valid_to = doc.text("brain_valid_to");
        candidates.push((record.rel.clone(), valid_from.clone(), valid_to.clone()));
        if !vault::window_open(&valid_from, &valid_to, &opts) {
            continue;
        }
        lex.push(lex_doc(record, doc));
        kept.push(record);
    }
    let prepared = bm25::prepare_v2(&lex);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    let mut retracted_ids: Vec<_> = retracted.iter().cloned().collect();
    retracted_ids.sort();
    put_u32(&mut bytes, retracted_ids.len() as u32);
    for id in &retracted_ids {
        put_str(&mut bytes, id);
    }
    put_u32(&mut bytes, records.len() as u32);
    for record in records {
        put_str(&mut bytes, &record.rel);
        put_str(&mut bytes, &record.hash);
    }
    put_u32(&mut bytes, candidates.len() as u32);
    for (rel, valid_from, valid_to) in &candidates {
        put_str(&mut bytes, rel);
        put_str(&mut bytes, valid_from);
        put_str(&mut bytes, valid_to);
    }
    put_u32(&mut bytes, kept.len() as u32);
    for (record, prepared) in kept.iter().zip(prepared.iter()) {
        let doc = record.doc.as_ref().unwrap();
        put_str(&mut bytes, &record.rel);
        put_prepared(&mut bytes, prepared);
        for cell in display_cells(doc) {
            put_str(&mut bytes, &cell);
        }
        put_str(&mut bytes, &doc.text("stale_after"));
    }
    fs::write(out_dir.join("search-snapshot.bin"), bytes).map_err(|e| e.to_string())?;
    let lineage = records.iter().any(|record| {
        let text = String::from_utf8_lossy(&record.raw);
        text.contains("brain_state_key:") || text.contains("brain_version_of:")
    });
    fs::write(
        out_dir.join("search-snapshot.lineage"),
        if lineage { "1\n" } else { "0\n" },
    )
    .map_err(|e| e.to_string())
}

pub fn rows(project: &Path, index_dir: &Path, opts: &SearchOpts, limit: usize) -> Result<String, String> {
    if !opts.principal.is_empty()
        || opts.strict
        || opts.include_proposed
        || opts.include_cold
        || opts.historical
        || !opts.topic.is_empty()
        || !opts.as_of.is_empty()
        || !opts.hints.is_empty()
        || opts.profile != "v2"
    {
        return Err("snapshot covers plain lexical search only".into());
    }
    let raw = fs::read(index_dir.join("search-snapshot.bin")).map_err(|e| e.to_string())?;
    let mut cur = Cursor::new(raw);
    let mut magic = [0u8; 8];
    cur.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != MAGIC {
        return Err("snapshot magic mismatch".into());
    }
    let retracted_count = get_u32(&mut cur)? as usize;
    let mut stored_retracted = HashSet::new();
    for _ in 0..retracted_count {
        stored_retracted.insert(get_str(&mut cur)?);
    }
    if stored_retracted != vault::retracted_ids(project) {
        return Err("snapshot is stale".into());
    }
    let file_count = get_u32(&mut cur)? as usize;
    let mut expected = Vec::new();
    for _ in 0..file_count {
        expected.push((get_str(&mut cur)?, get_str(&mut cur)?));
    }
    let live = live_hashes(project);
    if live.len() != expected.len() {
        return Err("snapshot is stale".into());
    }
    for ((rel, hash), (want_rel, want_hash)) in live.iter().zip(expected.iter()) {
        if rel != want_rel || hash != want_hash {
            return Err("snapshot is stale".into());
        }
    }
    let candidate_count = get_u32(&mut cur)? as usize;
    let mut open = HashSet::new();
    for _ in 0..candidate_count {
        let rel = get_str(&mut cur)?;
        let valid_from = get_str(&mut cur)?;
        let valid_to = get_str(&mut cur)?;
        if vault::window_open(&valid_from, &valid_to, opts) {
            open.insert(rel);
        }
    }
    let doc_count = get_u32(&mut cur)? as usize;
    let mut docs = Vec::new();
    for _ in 0..doc_count {
        docs.push(SnapDoc {
            rel: get_str(&mut cur)?,
            prepared: get_prepared(&mut cur)?,
            display: [
                get_str(&mut cur)?,
                get_str(&mut cur)?,
                get_str(&mut cur)?,
                get_str(&mut cur)?,
                get_str(&mut cur)?,
                get_str(&mut cur)?,
            ],
            stale_after: get_str(&mut cur)?,
        });
    }
    if open.len() != docs.len() || docs.iter().any(|doc| !open.contains(&doc.rel)) {
        return Err("snapshot eligibility changed".into());
    }
    let mut prepared = Vec::with_capacity(docs.len());
    let mut display = Vec::with_capacity(docs.len());
    for doc in docs {
        display.push((doc.rel, doc.display, doc.stale_after));
        prepared.push(doc.prepared);
    }
    let scored = bm25::score_prepared(&prepared, &opts.query, &opts.hints);
    let mut out = String::from("path\tscore\ttype\tstate\tstatus\ttrust\tfreshness\tsensitivity\ttitle\n");
    for (rel, score, _) in scored.into_iter().take(limit) {
        let Some((_, cells, stale_after)) = display.iter().find(|(path, _, _)| path == &rel) else {
            return Err("snapshot missing a scored record".into());
        };
        let freshness = vault::freshness_after(stale_after);
        out.push_str(&format!(
            "{}\t{:.6}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            rel,
            score,
            cells[0],
            cells[1],
            cells[2],
            cells[3],
            freshness,
            cells[5],
            cells[4]
        ));
    }
    Ok(out)
}

fn live_hashes(project: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for path in vault::canonical_files(project) {
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        let rel = path
            .strip_prefix(project)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        out.push((rel, vault::hex_sha256(&raw)));
    }
    out
}

fn lex_doc(record: &Record, doc: &Document) -> LexDoc {
    LexDoc {
        rel: record.rel.clone(),
        title: bm25::clean(&doc.text("title")),
        meta: bm25::meta_text(&doc.fields),
        body: doc.body.clone(),
        paths: vault::ref_list(&doc.text("brain_paths")),
        state_key: bm25::clean(&doc.text("brain_state_key")),
        valid_from: doc.text("brain_valid_from"),
        observed_at: doc.text("brain_observed_at"),
    }
}

fn display_cells(doc: &Document) -> [String; 6] {
    let state = {
        let value = doc.text_alias("brain_review_state", "review_state");
        if value.is_empty() {
            doc.text("status")
        } else {
            value
        }
    };
    let status = {
        let value = doc.text("status");
        if value.is_empty() {
            "stable".to_string()
        } else {
            value
        }
    };
    let sensitivity = {
        let value = doc.text_alias("brain_sensitivity", "sensitivity");
        if value.is_empty() {
            "internal".to_string()
        } else {
            value
        }
    };
    [
        doc.text("type"),
        state,
        status,
        vault::trust_tier(doc),
        doc.text("title"),
        sensitivity,
    ]
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, value: &[u8]) {
    put_u32(out, value.len() as u32);
    out.extend_from_slice(value);
}

fn put_str(out: &mut Vec<u8>, value: &str) {
    put_bytes(out, value.as_bytes());
}

fn put_prepared(out: &mut Vec<u8>, doc: &PreparedDoc) {
    put_str(out, &doc.rel);
    put_str(out, &doc.state_key);
    put_str(out, &doc.valid_from);
    put_str(out, &doc.observed_at);
    put_u32(out, doc.paths.len() as u32);
    for path in &doc.paths {
        put_str(out, path);
    }
    for name in ["title", "meta", "body", "anchor"] {
        put_str(out, doc.joined.get(name).map(String::as_str).unwrap_or(""));
        put_str(out, doc.lowered.get(name).map(String::as_str).unwrap_or(""));
        put_u32(out, *doc.lengths.get(name).unwrap_or(&0) as u32);
        let empty = std::collections::HashMap::new();
        let table = doc.counts.get(name).unwrap_or(&empty);
        put_u32(out, table.len() as u32);
        let mut keys: Vec<_> = table.keys().cloned().collect();
        keys.sort();
        for key in keys {
            put_str(out, &key);
            put_u32(out, table[&key]);
        }
    }
}

fn get_u32(cur: &mut Cursor<Vec<u8>>) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(buf))
}

fn get_slice<'a>(cur: &'a mut Cursor<Vec<u8>>) -> Result<&'a [u8], String> {
    let len = get_u32(cur)? as usize;
    let start = cur.position() as usize;
    let end = start.checked_add(len).ok_or_else(|| "snapshot truncated".to_string())?;
    let raw = cur.get_ref();
    if end > raw.len() {
        return Err("snapshot truncated".into());
    }
    cur.set_position(end as u64);
    Ok(&cur.get_ref()[start..end])
}

fn get_str(cur: &mut Cursor<Vec<u8>>) -> Result<String, String> {
    let bytes = get_slice(cur)?;
    std::str::from_utf8(bytes)
        .map(|text| text.to_string())
        .map_err(|e| e.to_string())
}

fn get_prepared(cur: &mut Cursor<Vec<u8>>) -> Result<PreparedDoc, String> {
    let rel = get_str(cur)?;
    let state_key = get_str(cur)?;
    let valid_from = get_str(cur)?;
    let observed_at = get_str(cur)?;
    let path_count = get_u32(cur)? as usize;
    let mut paths = Vec::new();
    for _ in 0..path_count {
        paths.push(get_str(cur)?);
    }
    let mut counts = std::collections::HashMap::new();
    let mut joined = std::collections::HashMap::new();
    let mut lowered = std::collections::HashMap::new();
    let mut lengths = std::collections::HashMap::new();
    for name in ["title", "meta", "body", "anchor"] {
        joined.insert(name.to_string(), get_str(cur)?);
        lowered.insert(name.to_string(), get_str(cur)?);
        lengths.insert(name.to_string(), get_u32(cur)? as usize);
        let n = get_u32(cur)? as usize;
        let mut table = std::collections::HashMap::new();
        for _ in 0..n {
            let key = get_str(cur)?;
            let count = get_u32(cur)?;
            table.insert(key, count);
        }
        counts.insert(name.to_string(), table);
    }
    Ok(PreparedDoc {
        rel,
        counts,
        joined,
        lowered,
        lengths,
        paths,
        state_key,
        valid_from,
        observed_at,
    })
}
