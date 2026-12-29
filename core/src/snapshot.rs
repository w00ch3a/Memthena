//! Prebuilt lexical snapshot written by index build and read by plain search.

use crate::bm25::{self, LexDoc, PreparedDoc};
use crate::frontmatter::Document;
use crate::vault::{self, Record, SearchOpts};
use crate::visibility::Caller;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Read};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"MEMSNAP3";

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

struct SnapView<'a> {
    view: bm25::PreparedView<'a>,
    display: [&'a str; 6],
    stale_after: &'a str,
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
        let (mtime, size) = file_stamp(&record.path);
        put_u64(&mut bytes, mtime);
        put_u64(&mut bytes, size);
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
        || !opts.agent.is_empty()
        || !std::env::var("MEMTHENA_AGENT_IDENTITY").unwrap_or_default().is_empty()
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
    // Freshness walks the vault. Map the snapshot while that walk runs.
    let index_owned = index_dir.to_path_buf();
    let reader = std::thread::spawn(move || MappedSnapshot::open(&index_owned.join("search-snapshot.bin")));
    let live = vault::canonical_stamps(project);
    let live_retracted = vault::retracted_ids(project);
    let mapped = reader
        .join()
        .map_err(|_| "snapshot read thread failed".to_string())??;
    let raw = mapped.bytes();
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
    if stored_retracted != live_retracted {
        return Err("snapshot is stale".into());
    }
    let file_count = get_u32(&mut cur)? as usize;
    let mut expected = Vec::new();
    for _ in 0..file_count {
        expected.push((
            get_str(&mut cur)?,
            get_str(&mut cur)?,
            get_u64(&mut cur)?,
            get_u64(&mut cur)?,
        ));
    }
    // Hash the vault while the snapshot views are parsed and scored. A stale
    // hash still rejects the snapshot before any row is printed.
    let live = Arc::new(live);
    let hash_live = Arc::clone(&live);
    let hasher = std::thread::spawn(move || live_digests(&hash_live));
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
    let mut starts = Vec::with_capacity(doc_count);
    for _ in 0..doc_count {
        starts.push(cur.position() as usize);
        skip_doc(&mut cur)?;
    }
    let docs = parse_views(raw, &starts)?;
    if open.len() != docs.len() || docs.iter().any(|doc| !open.contains(doc.view.rel)) {
        return Err("snapshot eligibility changed".into());
    }
    let views: Vec<&bm25::PreparedView<'_>> = docs.iter().map(|doc| &doc.view).collect();
    let scored = bm25::score_views(&views, &opts.query, &opts.hints, limit);
    let digests = hasher
        .join()
        .map_err(|_| "snapshot freshness thread failed".to_string())?;
    if !digests_match(&live, &digests, &expected) {
        return Err("snapshot is stale".into());
    }
    let mut out = String::from("path\tscore\ttype\tstate\tstatus\ttrust\tfreshness\tsensitivity\ttitle\n");
    for (rel, score, _) in scored {
        let Some(doc) = docs.iter().find(|doc| doc.view.rel == rel) else {
            return Err("snapshot missing a scored record".into());
        };
        let freshness = vault::freshness_after(doc.stale_after);
        out.push_str(&format!(
            "{}\t{:.6}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            rel,
            score,
            doc.display[0],
            doc.display[1],
            doc.display[2],
            doc.display[3],
            freshness,
            doc.display[5],
            doc.display[4]
        ));
    }
    // The process exits after printing these rows. Walking every token table
    // to free it costs about as much as scoring.
    std::mem::forget(views);
    std::mem::forget(docs);
    std::mem::forget(mapped);
    std::mem::forget(expected);
    std::mem::forget(open);
    Ok(out)
}

/// Read-only map of the snapshot file. Query scoring borrows these bytes
/// directly, so the process does not copy or re-parse the vault text.
struct MappedSnapshot {
    ptr: *mut libc::c_void,
    len: usize,
}

// The mapping is read-only and the worker hands it back before any borrow.
unsafe impl Send for MappedSnapshot {}

impl MappedSnapshot {
    fn open(path: &Path) -> Result<Self, String> {
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len() as usize;
        if len == 0 {
            return Err("snapshot is empty".into());
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err("snapshot map failed".into());
        }
        Ok(Self { ptr, len })
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) }
    }
}

impl Drop for MappedSnapshot {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr, self.len);
        }
    }
}

fn file_stamp(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|delta| delta.as_nanos() as u64)
        .unwrap_or(0);
    (mtime, meta.len())
}

/// A snapshot row is fresh only when the file bytes still match the hash
/// index build stored. mtime and size can be restored after a rewrite.
#[cfg(test)]
fn snapshot_fresh(
    live: &[(String, PathBuf, u64, u64)],
    expected: &[(String, String, u64, u64)],
) -> bool {
    digests_match(live, &live_digests(live), expected)
}

fn live_digests(live: &[(String, PathBuf, u64, u64)]) -> Vec<Option<[u8; 32]>> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(live.len().max(1));
    if workers <= 1 || live.len() < 32 {
        return live.iter().map(|got| file_digest(&got.1)).collect();
    }
    let chunk = live.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for live_chunk in live.chunks(chunk) {
            handles.push(scope.spawn(move || {
                live_chunk
                    .iter()
                    .map(|got| file_digest(&got.1))
                    .collect::<Vec<_>>()
            }));
        }
        let mut digests = Vec::with_capacity(live.len());
        for handle in handles {
            match handle.join() {
                Ok(part) => digests.extend(part),
                Err(_) => return vec![None; live.len()],
            }
        }
        digests
    })
}

fn digests_match(
    live: &[(String, PathBuf, u64, u64)],
    digests: &[Option<[u8; 32]>],
    expected: &[(String, String, u64, u64)],
) -> bool {
    if live.len() != expected.len() || digests.len() != live.len() {
        return false;
    }
    live.iter()
        .zip(digests.iter())
        .zip(expected.iter())
        .all(|((got, digest), stamp)| {
            got.0 == stamp.0
                && digest
                    .as_ref()
                    .is_some_and(|digest| hex_matches(digest, &stamp.1))
        })
}

fn file_digest(path: &Path) -> Option<[u8; 32]> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize().into())
}

fn hex_matches(digest: &[u8], expected_hex: &str) -> bool {
    if expected_hex.len() != digest.len() * 2 {
        return false;
    }
    let bytes = expected_hex.as_bytes();
    for (index, byte) in digest.iter().enumerate() {
        let Some(hi) = hex_nibble(bytes[index * 2]) else {
            return false;
        };
        let Some(lo) = hex_nibble(bytes[index * 2 + 1]) else {
            return false;
        };
        if (hi << 4) | lo != *byte {
            return false;
        }
    }
    true
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_mtime_does_not_hide_a_rewrite() {
        let dir = std::env::temp_dir().join(format!("memthena-snap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rec.md");
        fs::write(&path, b"---\ntitle: same-size\n---\nbody\n").unwrap();
        let hash = vault::hex_sha256(&fs::read(&path).unwrap());
        let live = vec![("rec.md".into(), path.clone(), 1, 24)];
        let expected = vec![("rec.md".into(), hash, 1, 24)];
        assert!(snapshot_fresh(&live, &expected));
        fs::write(&path, b"---\ntitle: replaced!\n---\nbody\n").unwrap();
        assert!(!snapshot_fresh(&live, &expected));
        let _ = fs::remove_dir_all(&dir);
    }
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

fn put_u64(out: &mut Vec<u8>, value: u64) {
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
        let empty = Vec::new();
        let table = doc.counts.get(name).unwrap_or(&empty);
        put_u32(out, table.len() as u32);
        for (key, count) in table {
            put_str(out, key);
            put_u32(out, *count);
        }
    }
}

fn get_u32<T: AsRef<[u8]>>(cur: &mut Cursor<T>) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    cur.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(buf))
}

fn get_u64<T: AsRef<[u8]>>(cur: &mut Cursor<T>) -> Result<u64, String> {
    let mut buf = [0u8; 8];
    cur.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(buf))
}

fn get_slice<'a, T: AsRef<[u8]>>(cur: &'a mut Cursor<T>) -> Result<&'a [u8], String> {
    let len = get_u32(cur)? as usize;
    let start = cur.position() as usize;
    let end = start.checked_add(len).ok_or_else(|| "snapshot truncated".to_string())?;
    let raw = cur.get_ref().as_ref();
    if end > raw.len() {
        return Err("snapshot truncated".into());
    }
    cur.set_position(end as u64);
    Ok(&cur.get_ref().as_ref()[start..end])
}

fn get_str<T: AsRef<[u8]>>(cur: &mut Cursor<T>) -> Result<String, String> {
    let bytes = get_slice(cur)?;
    std::str::from_utf8(bytes)
        .map(|text| text.to_string())
        .map_err(|e| e.to_string())
}

fn parse_views<'a>(raw: &'a [u8], starts: &[usize]) -> Result<Vec<SnapView<'a>>, String> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(starts.len().max(1));
    if workers <= 1 || starts.len() < 32 {
        return starts.iter().map(|start| parse_view(raw, *start)).collect();
    }
    let chunk = starts.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for piece in starts.chunks(chunk) {
            handles.push(scope.spawn(move || {
                piece
                    .iter()
                    .map(|start| parse_view(raw, *start))
                    .collect::<Result<Vec<_>, _>>()
            }));
        }
        let mut docs = Vec::with_capacity(starts.len());
        for handle in handles {
            docs.extend(handle.join().map_err(|_| "snapshot parse thread failed".to_string())??);
        }
        Ok(docs)
    })
}

fn parse_view(raw: &[u8], start: usize) -> Result<SnapView<'_>, String> {
    let mut cur = Cursor::new(raw);
    cur.set_position(start as u64);
    // Each document stores its path, then the prepared record, which stores
    // the path again.
    let rel = get_str_ref(raw, &mut cur)?;
    let view = get_view(raw, &mut cur)?;
    if view.rel != rel {
        return Err("snapshot path mismatch".into());
    }
    Ok(SnapView {
        view,
        display: [
            get_str_ref(raw, &mut cur)?,
            get_str_ref(raw, &mut cur)?,
            get_str_ref(raw, &mut cur)?,
            get_str_ref(raw, &mut cur)?,
            get_str_ref(raw, &mut cur)?,
            get_str_ref(raw, &mut cur)?,
        ],
        stale_after: get_str_ref(raw, &mut cur)?,
    })
}

fn get_str_ref<'a>(raw: &'a [u8], cur: &mut Cursor<&[u8]>) -> Result<&'a str, String> {
    let len = get_u32(cur)? as usize;
    let start = cur.position() as usize;
    let end = start.checked_add(len).ok_or_else(|| "snapshot truncated".to_string())?;
    if end > raw.len() {
        return Err("snapshot truncated".into());
    }
    cur.set_position(end as u64);
    std::str::from_utf8(&raw[start..end]).map_err(|e| e.to_string())
}

fn get_view<'a>(raw: &'a [u8], cur: &mut Cursor<&[u8]>) -> Result<bm25::PreparedView<'a>, String> {
    let rel = get_str_ref(raw, cur)?;
    let state_key = get_str_ref(raw, cur)?;
    let valid_from = get_str_ref(raw, cur)?;
    let observed_at = get_str_ref(raw, cur)?;
    let path_count = get_u32(cur)? as usize;
    let mut paths = Vec::with_capacity(path_count);
    for _ in 0..path_count {
        paths.push(get_str_ref(raw, cur)?);
    }
    let mut counts: [Vec<(&str, u32)>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut joined = [""; 4];
    let mut lowered = [""; 4];
    let mut lengths = [0; 4];
    for index in 0..4 {
        joined[index] = get_str_ref(raw, cur)?;
        lowered[index] = get_str_ref(raw, cur)?;
        lengths[index] = get_u32(cur)? as usize;
        let n = get_u32(cur)? as usize;
        let mut table = Vec::with_capacity(n);
        for _ in 0..n {
            let key = get_str_ref(raw, cur)?;
            let count = get_u32(cur)?;
            table.push((key, count));
        }
        counts[index] = table;
    }
    Ok(bm25::PreparedView {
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

fn skip_doc<T: AsRef<[u8]>>(cur: &mut Cursor<T>) -> Result<(), String> {
    skip_str(cur)?;
    skip_prepared(cur)?;
    for _ in 0..6 {
        skip_str(cur)?;
    }
    skip_str(cur)
}

fn skip_prepared<T: AsRef<[u8]>>(cur: &mut Cursor<T>) -> Result<(), String> {
    for _ in 0..4 {
        skip_str(cur)?;
    }
    let path_count = get_u32(cur)? as usize;
    for _ in 0..path_count {
        skip_str(cur)?;
    }
    for _ in 0..4 {
        skip_str(cur)?;
        skip_str(cur)?;
        get_u32(cur)?;
        let n = get_u32(cur)? as usize;
        for _ in 0..n {
            skip_str(cur)?;
            get_u32(cur)?;
        }
    }
    Ok(())
}

fn skip_str<T: AsRef<[u8]>>(cur: &mut Cursor<T>) -> Result<(), String> {
    let len = get_u32(cur)? as usize;
    let next = cur
        .position()
        .checked_add(len as u64)
        .ok_or_else(|| "snapshot truncated".to_string())?;
    if next > cur.get_ref().as_ref().len() as u64 {
        return Err("snapshot truncated".into());
    }
    cur.set_position(next);
    Ok(())
}
