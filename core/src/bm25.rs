//! BM25F lexical scoring. v2 is the default profile.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

const PHRASE_BONUS: f64 = 2.0;
const PATH_BOOST: f64 = 6.0;
const COMMON_TERM_WEIGHT: f64 = 0.25;
const COMMON_TERM_MIN_DOCS: usize = 5;

#[derive(Clone)]
pub struct LexDoc {
    pub rel: String,
    pub title: String,
    pub meta: String,
    pub body: String,
    pub paths: Vec<String>,
    pub state_key: String,
    pub valid_from: String,
    pub observed_at: String,
}

pub fn score(docs: &[LexDoc], query: &str, hints: &[String], profile: &str) -> Vec<(String, f64, String)> {
    if profile == "legacy" {
        score_legacy(docs, query, hints)
    } else {
        score_prepared(&prepare_v2(docs), query, hints)
    }
}

#[derive(Clone)]
pub struct PreparedDoc {
    pub rel: String,
    pub counts: HashMap<String, Vec<(String, u32)>>,
    pub joined: HashMap<String, String>,
    pub lowered: HashMap<String, String>,
    pub lengths: HashMap<String, usize>,
    pub paths: Vec<String>,
    pub state_key: String,
    pub valid_from: String,
    pub observed_at: String,
}

pub fn prepare_v2(docs: &[LexDoc]) -> Vec<PreparedDoc> {
    let anchors = anchor_texts(docs);
    let mut prepared = Vec::new();
    for doc in docs {
        let anchor = anchors.get(&doc.rel).cloned().unwrap_or_default();
        let fields = [
            ("title", doc.title.as_str()),
            ("meta", doc.meta.as_str()),
            ("body", doc.body.as_str()),
            ("anchor", anchor.as_str()),
        ];
        let mut counts = HashMap::new();
        let mut joined = HashMap::new();
        let mut lowered = HashMap::new();
        let mut lengths = HashMap::new();
        for (name, text) in fields {
            let folded = v2_fold(text);
            let tokens = v2_tokens(&folded);
            lengths.insert(name.to_string(), tokens.len());
            let mut table = HashMap::new();
            for token in tokens {
                *table.entry(token).or_insert(0) += 1;
            }
            joined.insert(name.to_string(), table.keys().cloned().collect::<Vec<_>>().join(" "));
            lowered.insert(name.to_string(), folded.to_lowercase());
            let mut rows: Vec<(String, u32)> = table.into_iter().collect();
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            counts.insert(name.to_string(), rows);
        }
        prepared.push(PreparedDoc {
            rel: doc.rel.clone(),
            counts,
            joined,
            lowered,
            lengths,
            paths: doc.paths.clone(),
            state_key: doc.state_key.clone(),
            valid_from: doc.valid_from.clone(),
            observed_at: doc.observed_at.clone(),
        });
    }
    prepared
}

/// Snapshot scoring reads token tables from the snapshot bytes. The tables
/// stay borrowed, so a plain lexical query does not allocate one string per token.
pub struct PreparedView<'a> {
    pub rel: &'a str,
    pub counts: [Vec<(&'a str, u32)>; 4],
    pub joined: [&'a str; 4],
    pub lowered: [&'a str; 4],
    pub lengths: [usize; 4],
    pub paths: Vec<&'a str>,
    pub state_key: &'a str,
    pub valid_from: &'a str,
    pub observed_at: &'a str,
}

pub fn score_views(
    prepared: &[&PreparedView<'_>],
    query: &str,
    hints: &[String],
    limit: usize,
) -> Vec<(String, f64, String)> {
    let terms = v2_query_terms(query);
    let phrase = v2_fold(&query.trim().to_lowercase());
    let phrase_terms = legacy_query_terms(query).len();
    let hint_list = hints_from(query, hints);
    let total = prepared.len();
    if total == 0 {
        return Vec::new();
    }
    let mut average = [1.0; 4];
    for (index, slot) in average.iter_mut().enumerate() {
        let sum: usize = prepared.iter().map(|doc| doc.lengths[index]).sum();
        *slot = (sum as f64 / total as f64).max(1.0);
    }
    let mut scores = vec![0.0; total];
    let k1 = 0.9;
    let mut idfs = Vec::with_capacity(terms.len());
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(total.max(1));
    for term in &terms {
        let df = if workers <= 1 || total < 32 {
            prepared.iter().filter(|doc| view_hits(doc, term)).count()
        } else {
            let chunk = total.div_ceil(workers);
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for docs in prepared.chunks(chunk) {
                    handles.push(scope.spawn(move || docs.iter().filter(|doc| view_hits(doc, term)).count()));
                }
                handles
                    .into_iter()
                    .map(|handle| handle.join().expect("document frequency thread"))
                    .sum()
            })
        };
        idfs.push(if df == 0 { 0.0 } else { bm25_idf(total, df) });
    }
    if workers <= 1 || total < 32 {
        for (index, doc) in prepared.iter().enumerate() {
            scores[index] = view_score(doc, &terms, &idfs, &average, k1);
        }
    } else {
        let chunk = total.div_ceil(workers);
        std::thread::scope(|scope| {
            for (slot, docs) in scores.chunks_mut(chunk).zip(prepared.chunks(chunk)) {
                let terms = &terms;
                let idfs = &idfs;
                let average = &average;
                scope.spawn(move || {
                    for (score, doc) in slot.iter_mut().zip(docs.iter()) {
                        *score = view_score(doc, terms, idfs, average, k1);
                    }
                });
            }
        });
    }
    let ident_re = ident_regex();
    let mut spans = Vec::new();
    for cap in ident_re.find_iter(&v2_fold(query)) {
        let span = cap.as_str().to_lowercase();
        if !spans.contains(&span) {
            spans.push(span);
        }
    }
    for span in spans {
        let hits: Vec<usize> = prepared
            .iter()
            .enumerate()
            .filter(|(_, doc)| (0..3).any(|name| contains_ident(doc.lowered[name], &span)))
            .map(|(i, _)| i)
            .collect();
        if hits.is_empty() {
            continue;
        }
        let idf = bm25_idf(total, hits.len());
        for index in hits {
            scores[index] += 0.5 * idf;
        }
    }
    let state_docs: Vec<ScoreState<'_>> = prepared
        .iter()
        .map(|doc| ScoreState {
            rel: doc.rel,
            state_key: doc.state_key,
            valid_from: doc.valid_from,
            observed_at: doc.observed_at,
        })
        .collect();
    state_order(&state_docs, &mut scores);
    let mut rows = Vec::new();
    for (index, doc) in prepared.iter().enumerate() {
        let mut score = scores[index];
        if score > 0.0
            && phrase_terms > 1
            && !phrase.is_empty()
            && (0..3).any(|name| doc.lowered[name].contains(&phrase))
        {
            score += PHRASE_BONUS;
        }
        let matched = path_matches_view(&doc.paths, &hint_list);
        if !matched.is_empty() {
            score += PATH_BOOST;
        }
        if score > 0.0 {
            rows.push((doc.rel.to_string(), round6(score), matched));
        }
    }
    let order = |a: &(String, f64, String), b: &(String, f64, String)| {
        b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0))
    };
    if limit > 0 && rows.len() > limit {
        rows.select_nth_unstable_by(limit - 1, order);
        rows.truncate(limit);
    }
    rows.sort_by(order);
    rows
}

fn ident_regex() -> &'static Regex {
    static IDENT: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    IDENT.get_or_init(|| {
        Regex::new(
            r"[A-Za-z0-9]+(?:[._:/@#-][A-Za-z0-9]+)+|[A-Za-z]+[0-9][A-Za-z0-9]*|[0-9]+[A-Za-z][A-Za-z0-9]*",
        )
        .expect("identifier pattern")
    })
}

fn view_hits(doc: &PreparedView<'_>, term: &str) -> bool {
    for name in 0..4 {
        if term_count_view(&doc.counts[name], term) > 0 || doc.joined[name].contains(term) {
            return true;
        }
    }
    false
}

fn view_score(doc: &PreparedView<'_>, terms: &[String], idfs: &[f64], average: &[f64; 4], k1: f64) -> f64 {
    let weights = [3.0, 1.5, 1.0, 1.0];
    let b_values = [0.3, 0.5, 0.75, 0.5];
    let mut score = 0.0;
    for (term, idf) in terms.iter().zip(idfs.iter()) {
        if *idf == 0.0 {
            continue;
        }
        let mut combined = 0.0;
        for name in 0..4 {
            let count = term_count_view(&doc.counts[name], term);
            let value = if count > 0 {
                count as f64
            } else if doc.joined[name].contains(term) {
                0.5
            } else {
                continue;
            };
            let normaliser = 1.0 - b_values[name] + b_values[name] * (doc.lengths[name] as f64 / average[name]);
            combined += weights[name] * value / normaliser.max(1e-9);
        }
        if combined > 0.0 {
            score += idf * combined / (k1 + combined);
        }
    }
    score
}

fn term_count_view(rows: &[(&str, u32)], term: &str) -> u32 {
    rows.binary_search_by(|row| row.0.cmp(term))
        .ok()
        .map(|index| rows[index].1)
        .unwrap_or(0)
}

pub fn score_prepared(prepared: &[PreparedDoc], query: &str, hints: &[String]) -> Vec<(String, f64, String)> {
    let terms = v2_query_terms(query);
    let phrase = v2_fold(&query.trim().to_lowercase());
    let phrase_terms = legacy_query_terms(query).len();
    let hint_list = hints_from(query, hints);
    let names: [&str; 4] = ["title", "meta", "body", "anchor"];
    let total = prepared.len();
    if total == 0 {
        return Vec::new();
    }
    let mut average = HashMap::new();
    for name in names {
        let sum: usize = prepared.iter().map(|d| d.lengths[name]).sum();
        average.insert(name, (sum as f64 / total as f64).max(1.0));
    }
    let mut scores = vec![0.0; total];
    let k1 = 0.9;
    // Document frequency stays global. Each document then adds term scores
    // in query order, the same order as the serial loop.
    let mut idfs = Vec::with_capacity(terms.len());
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(total.max(1));
    for term in &terms {
        let df = if workers <= 1 || total < 32 {
            prepared.iter().filter(|doc| term_hits(doc, term, &names)).count()
        } else {
            let chunk = total.div_ceil(workers);
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for docs in prepared.chunks(chunk) {
                    let names = &names;
                    handles.push(scope.spawn(move || {
                        docs.iter().filter(|doc| term_hits(doc, term, names)).count()
                    }));
                }
                handles.into_iter().map(|handle| handle.join().expect("document frequency thread")).sum()
            })
        };
        idfs.push(if df == 0 { 0.0 } else { bm25_idf(total, df) });
    }
    if workers <= 1 || total < 32 {
        for (index, doc) in prepared.iter().enumerate() {
            scores[index] = term_score(doc, &terms, &idfs, &average, k1);
        }
    } else {
        let chunk = total.div_ceil(workers);
        std::thread::scope(|scope| {
            for (slot, docs) in scores.chunks_mut(chunk).zip(prepared.chunks(chunk)) {
                let terms = &terms;
                let idfs = &idfs;
                let average = &average;
                scope.spawn(move || {
                    for (score, doc) in slot.iter_mut().zip(docs.iter()) {
                        *score = term_score(doc, terms, idfs, average, k1);
                    }
                });
            }
        });
    }
    let ident_re = Regex::new(
        r"[A-Za-z0-9]+(?:[._:/@#-][A-Za-z0-9]+)+|[A-Za-z]+[0-9][A-Za-z0-9]*|[0-9]+[A-Za-z][A-Za-z0-9]*",
    )
    .unwrap();
    let mut spans = Vec::new();
    for cap in ident_re.find_iter(&v2_fold(query)) {
        let span = cap.as_str().to_lowercase();
        if !spans.contains(&span) {
            spans.push(span);
        }
    }
    for span in spans {
        let hits: Vec<usize> = prepared
            .iter()
            .enumerate()
            .filter(|(_, doc)| {
                ["title", "meta", "body"]
                    .iter()
                    .any(|name| contains_ident(&doc.lowered[*name], &span))
            })
            .map(|(i, _)| i)
            .collect();
        if hits.is_empty() {
            continue;
        }
        let idf = bm25_idf(total, hits.len());
        for index in hits {
            scores[index] += 0.5 * idf;
        }
    }
    let state_docs: Vec<ScoreState<'_>> = prepared
        .iter()
        .map(|doc| ScoreState {
            rel: &doc.rel,
            state_key: &doc.state_key,
            valid_from: &doc.valid_from,
            observed_at: &doc.observed_at,
        })
        .collect();
    state_order(&state_docs, &mut scores);
    let mut rows = Vec::new();
    for (index, doc) in prepared.iter().enumerate() {
        let mut score = scores[index];
        if score > 0.0
            && phrase_terms > 1
            && !phrase.is_empty()
            && ["title", "meta", "body"]
                .iter()
                .any(|name| doc.lowered[*name].contains(&phrase))
        {
            score += PHRASE_BONUS;
        }
        let matched = path_matches(&doc.paths, &hint_list);
        if !matched.is_empty() {
            score += PATH_BOOST;
        }
        if score > 0.0 {
            rows.push((doc.rel.clone(), round6(score), matched));
        }
    }
    rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
    rows
}

fn contains_ident(text: &str, span: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = span.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let after = i + needle.len();
            let after_ok = after == bytes.len() || !bytes[after].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn state_order<T>(docs: &[T], scores: &mut [f64])
where
    T: StateDoc,
{
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, doc) in docs.iter().enumerate() {
        if !doc.state_key().is_empty() && scores[index] > 0.0 {
            groups.entry(doc.state_key().to_string()).or_default().push(index);
        }
    }
    for members in groups.values() {
        if members.len() < 2 {
            continue;
        }
        let mut dated = Vec::new();
        let mut ok = true;
        for index in members {
            let moment = parse_time(docs[*index].valid_from()).or_else(|| parse_time(docs[*index].observed_at()));
            match moment {
                Some(ts) => dated.push((ts, *index)),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        dated.sort_by(|a, b| b.0.cmp(&a.0).then(docs[a.1].rel().cmp(docs[b.1].rel())));
        let mut values: Vec<f64> = members.iter().map(|i| scores[*i]).collect();
        values.sort_by(|a, b| b.partial_cmp(a).unwrap());
        let mut previous: Option<f64> = None;
        for ((_, index), mut value) in dated.into_iter().zip(values) {
            if let Some(prev) = previous {
                if value > prev - 1e-5 {
                    value = (prev - 1e-5).max(1e-6);
                }
            }
            scores[index] = value;
            previous = Some(value);
        }
    }
}

trait StateDoc {
    fn rel(&self) -> &str;
    fn state_key(&self) -> &str;
    fn valid_from(&self) -> &str;
    fn observed_at(&self) -> &str;
}

impl StateDoc for LexDoc {
    fn rel(&self) -> &str {
        &self.rel
    }
    fn state_key(&self) -> &str {
        &self.state_key
    }
    fn valid_from(&self) -> &str {
        &self.valid_from
    }
    fn observed_at(&self) -> &str {
        &self.observed_at
    }
}

// Prepared in score_v2 is local; implement the trait via a small adapter.
impl StateDoc for ScoreState<'_> {
    fn rel(&self) -> &str {
        self.rel
    }
    fn state_key(&self) -> &str {
        self.state_key
    }
    fn valid_from(&self) -> &str {
        self.valid_from
    }
    fn observed_at(&self) -> &str {
        self.observed_at
    }
}

struct ScoreState<'a> {
    rel: &'a str,
    state_key: &'a str,
    valid_from: &'a str,
    observed_at: &'a str,
}

fn score_legacy(docs: &[LexDoc], query: &str, hints: &[String]) -> Vec<(String, f64, String)> {
    let terms = legacy_query_terms(query);
    let phrase = query.trim().to_lowercase();
    let hint_list = hints_from(query, hints);
    struct Prepared {
        rel: String,
        tokens: HashMap<&'static str, Vec<String>>,
        lowered: HashMap<&'static str, String>,
        paths: Vec<String>,
    }
    let mut prepared = Vec::new();
    for doc in docs {
        let mut tokens = HashMap::new();
        let mut lowered = HashMap::new();
        for (name, text) in [("title", doc.title.as_str()), ("meta", doc.meta.as_str()), ("body", doc.body.as_str())] {
            lowered.insert(name, text.to_lowercase());
            tokens.insert(name, legacy_tokens(text));
        }
        prepared.push(Prepared {
            rel: doc.rel.clone(),
            tokens,
            lowered,
            paths: doc.paths.clone(),
        });
    }
    let total = prepared.len();
    if total == 0 {
        return Vec::new();
    }
    let names = ["title", "meta", "body"];
    let mut average = HashMap::new();
    for name in names {
        let sum: usize = prepared.iter().map(|d| d.tokens[name].len()).sum();
        average.insert(name, (sum as f64 / total as f64).max(1.0));
    }
    let weights = [("title", 3.0), ("meta", 1.5), ("body", 1.0)];
    let b_values = [("title", 0.3), ("meta", 0.5), ("body", 0.75)];
    let mut rows = Vec::new();
    let mut df_map: HashMap<String, usize> = HashMap::new();
    let mut freq: HashMap<String, Vec<HashMap<&'static str, f64>>> = HashMap::new();
    for term in &terms {
        let mut per = vec![HashMap::new(); total];
        let mut df = 0;
        for (index, doc) in prepared.iter().enumerate() {
            let mut any = false;
            for name in names {
                let value = legacy_tf(&doc.tokens[name], &doc.lowered[name], term);
                if value > 0.0 {
                    per[index].insert(name, value);
                    any = true;
                }
            }
            if any {
                df += 1;
            }
        }
        df_map.insert(term.clone(), df);
        freq.insert(term.clone(), per);
    }
    for (index, doc) in prepared.iter().enumerate() {
        let mut score = 0.0;
        for term in &terms {
            let values = &freq[term][index];
            if values.is_empty() {
                continue;
            }
            let mut combined = 0.0;
            for name in names {
                let Some(value) = values.get(name) else { continue };
                let b = b_values.iter().find(|(n, _)| *n == name).unwrap().1;
                let weight = weights.iter().find(|(n, _)| *n == name).unwrap().1;
                let normaliser = 1.0 - b + b * (doc.tokens[name].len() as f64 / average[name]);
                combined += weight * value / normaliser.max(1e-9);
            }
            let idf = bm25_idf(total, df_map[term]);
            score += idf * combined / (1.2 + combined);
        }
        if score > 0.0 && terms.len() > 1 && !phrase.is_empty() && names.iter().any(|name| doc.lowered[name].contains(&phrase))
        {
            score += PHRASE_BONUS;
        }
        let matched = path_matches(&doc.paths, &hint_list);
        if !matched.is_empty() {
            score += PATH_BOOST;
        }
        if score > 0.0 {
            rows.push((doc.rel.clone(), round6(score), matched));
        }
    }
    rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
    rows
}

fn legacy_tf(tokens: &[String], lowered: &str, term: &str) -> f64 {
    let mut count = 0.0;
    for token in tokens {
        if token == term || (term.len() >= 4 && token.starts_with(term)) {
            count += 1.0;
        }
    }
    if count == 0.0 && lowered.contains(term) {
        count = 0.5;
    }
    count
}

fn term_score(
    doc: &PreparedDoc,
    terms: &[String],
    idfs: &[f64],
    average: &HashMap<&str, f64>,
    k1: f64,
) -> f64 {
    let names: [&str; 4] = ["title", "meta", "body", "anchor"];
    let weights = [("title", 3.0), ("meta", 1.5), ("body", 1.0), ("anchor", 1.0)];
    let b_values = [("title", 0.3), ("meta", 0.5), ("body", 0.75), ("anchor", 0.5)];
    let mut score = 0.0;
    for (term, idf) in terms.iter().zip(idfs.iter()) {
        if *idf == 0.0 {
            continue;
        }
        let mut combined = 0.0;
        for name in names {
            let count = term_count(&doc.counts[name], term);
            let value = if count > 0 {
                count as f64
            } else if doc.joined[name].contains(term) {
                0.5
            } else {
                continue;
            };
            let b = b_values.iter().find(|(n, _)| *n == name).unwrap().1;
            let weight = weights.iter().find(|(n, _)| *n == name).unwrap().1;
            let normaliser = 1.0 - b + b * (doc.lengths[name] as f64 / average[name]);
            combined += weight * value / normaliser.max(1e-9);
        }
        if combined > 0.0 {
            score += idf * combined / (k1 + combined);
        }
    }
    score
}

fn term_hits(doc: &PreparedDoc, term: &str, names: &[&str; 4]) -> bool {
    for name in names {
        if term_count(&doc.counts[*name], term) > 0 || doc.joined[*name].contains(term) {
            return true;
        }
    }
    false
}

fn term_count(rows: &[(String, u32)], term: &str) -> u32 {
    rows.binary_search_by(|row| row.0.as_str().cmp(term))
        .ok()
        .map(|index| rows[index].1)
        .unwrap_or(0)
}

fn bm25_idf(total: usize, df: usize) -> f64 {
    let mut idf = (1.0 + (total as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let share = common_term_share();
    if share > 0.0 && total >= COMMON_TERM_MIN_DOCS && (df as f64) > share * total as f64 {
        idf *= COMMON_TERM_WEIGHT;
    }
    idf
}

fn common_term_share() -> f64 {
    match std::env::var("MEMTHENA_COMMON_TERM_SHARE") {
        Ok(value) => value.parse::<f64>().ok().filter(|v| *v > 0.0 && *v < 1.0).unwrap_or(0.0),
        Err(_) => 0.6,
    }
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

pub fn v2_fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    text.nfkd().filter(|c| c.is_ascii()).collect()
}

pub fn v2_stem(word: &str) -> String {
    let mut stem = word.to_string();
    if stem.len() > 3 && !stem.chars().all(|c| c.is_ascii_digit()) {
        if stem.ends_with("ies") && stem.len() > 4 {
            stem.truncate(stem.len() - 3);
            stem.push('y');
        } else if stem.ends_with("sses") {
            stem.truncate(stem.len() - 2);
        } else if stem.ends_with("es")
            && stem.len() > 4
            && (matches!(stem.as_bytes()[stem.len() - 3], b's' | b'x' | b'z')
                || stem.ends_with("ches")
                || stem.ends_with("shes"))
        {
            stem.truncate(stem.len() - 2);
        } else if stem.ends_with('s') && !stem.ends_with("ss") && !stem.ends_with("us") && !stem.ends_with("is") {
            stem.truncate(stem.len() - 1);
        }
        if stem.len() > 5 && stem.ends_with("ing") {
            stem.truncate(stem.len() - 3);
            let bytes = stem.as_bytes();
            if bytes.len() > 2 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] && !matches!(bytes[bytes.len() - 1], b'l' | b's' | b'z')
            {
                stem.pop();
            }
        } else if stem.len() > 4 && stem.ends_with("ed") && !stem.ends_with("eed") {
            stem.truncate(stem.len() - 2);
            let bytes = stem.as_bytes();
            if bytes.len() > 2 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] && !matches!(bytes[bytes.len() - 1], b'l' | b's' | b'z')
            {
                stem.pop();
            }
        }
        if stem.len() > 5 && stem.ends_with("ly") {
            stem.truncate(stem.len() - 2);
        }
        if stem.len() > 4 && stem.ends_with('e') {
            stem.pop();
        }
        if stem.len() > 3 && stem.ends_with('y') {
            stem.pop();
            stem.push('i');
        }
    }
    stem
}

fn v2_token_regex() -> &'static Regex {
    static TOKENS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    TOKENS.get_or_init(|| Regex::new(r"[A-Za-z0-9]+").expect("v2 token pattern"))
}

fn v2_tokens(text: &str) -> Vec<String> {
    let raw_re = v2_token_regex();
    let mut out = Vec::new();
    for raw in raw_re.find_iter(text) {
        let raw = raw.as_str();
        let token = raw.to_lowercase();
        if token.len() >= 2 || token.chars().all(|c| c.is_ascii_digit()) {
            out.push(v2_stem(&token));
        }
        let lower = raw.chars().all(|c| !c.is_ascii_uppercase());
        let upper = raw.chars().all(|c| !c.is_ascii_lowercase());
        let digits = raw.chars().all(|c| c.is_ascii_digit());
        if !lower && !upper && !digits {
            let parts = camel_parts(raw);
            if parts.len() > 1 {
                for part in parts {
                    let part = part.to_lowercase();
                    if part.len() >= 2 || part.chars().all(|c| c.is_ascii_digit()) {
                        out.push(v2_stem(&part));
                    }
                }
            }
        }
    }
    out
}

fn camel_parts(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            parts.push(chars[start..i].iter().collect());
            continue;
        }
        if chars[i].is_ascii_uppercase() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_uppercase() {
                i += 1;
            }
            if i < chars.len() && chars[i].is_ascii_lowercase() && i - start > 1 {
                i -= 1;
            }
            if i < chars.len() && chars[i].is_ascii_lowercase() {
                while i < chars.len() && chars[i].is_ascii_lowercase() {
                    i += 1;
                }
            }
            parts.push(chars[start..i].iter().collect());
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_lowercase() {
            i += 1;
        }
        if start == i {
            i += 1;
        } else {
            parts.push(chars[start..i].iter().collect());
        }
    }
    parts
}

fn v2_query_terms(query: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for token in v2_tokens(&v2_fold(query)) {
        if !seen.contains(&token) {
            seen.push(token);
        }
    }
    seen
}

fn legacy_regex() -> &'static Regex {
    static LEGACY: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    LEGACY.get_or_init(|| Regex::new(r"[a-z0-9]+").expect("legacy token pattern"))
}

fn legacy_tokens(text: &str) -> Vec<String> {
    let re = legacy_regex();
    re.find_iter(&text.to_lowercase())
        .map(|m| m.as_str().to_string())
        .filter(|t| t.len() > 2)
        .collect()
}

fn legacy_query_terms(query: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for token in legacy_tokens(query) {
        if !seen.contains(&token) {
            seen.push(token);
        }
    }
    seen
}

fn hints_from(query: &str, explicit: &[String]) -> Vec<String> {
    let mut hints = Vec::new();
    for item in explicit {
        let hint = normalise_hint(item);
        if !hint.is_empty() {
            hints.push(hint);
        }
    }
    let re = Regex::new(r#"(?:^|[\s`'"(\[])((?:\./)?(?:[A-Za-z0-9_.-]+/)+[A-Za-z0-9_.-]+)"#).unwrap();
    for cap in re.captures_iter(query) {
        let value = normalise_hint(&cap[1]);
        if !value.is_empty() && !value.contains("://") && !hints.contains(&value) {
            hints.push(value);
        }
    }
    hints
}

fn normalise_hint(hint: &str) -> String {
    let mut text = hint
        .trim()
        .trim_matches(|c| matches!(c, '`' | '\'' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | ':'))
        .to_string();
    while text.starts_with("./") {
        text = text[2..].to_string();
    }
    text.trim_end_matches('/').to_string()
}

fn path_matches(globs: &[String], hints: &[String]) -> String {
    let borrowed: Vec<&str> = globs.iter().map(String::as_str).collect();
    path_matches_view(&borrowed, hints)
}

fn path_matches_view(globs: &[&str], hints: &[String]) -> String {
    for pattern in globs {
        if pattern.trim().is_empty() {
            continue;
        }
        for hint in hints {
            for suffix in path_suffixes(hint) {
                if glob_match(pattern, &suffix) {
                    return format!("{pattern}~{hint}");
                }
            }
        }
    }
    String::new()
}

fn path_suffixes(hint: &str) -> Vec<String> {
    let parts: Vec<&str> = hint.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    (0..parts.len()).map(|i| parts[i..].join("/")).collect()
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let mut pattern = pattern.trim().to_string();
    while pattern.starts_with("./") {
        pattern = pattern[2..].to_string();
    }
    glob_inner(&pattern, text)
}

fn glob_inner(pattern: &str, text: &str) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    if let Some(rest) = pattern.strip_prefix("**/") {
        if glob_inner(rest, text) {
            return true;
        }
        if let Some(pos) = text.find('/') {
            return glob_inner(pattern, &text[pos + 1..]);
        }
        return false;
    }
    if let Some(rest) = pattern.strip_prefix("**") {
        return (0..=text.len()).any(|i| glob_inner(rest, &text[i..]));
    }
    if let Some(rest) = pattern.strip_prefix('*') {
        for i in 0..=text.len() {
            if text[..i].contains('/') {
                break;
            }
            if glob_inner(rest, &text[i..]) {
                return true;
            }
        }
        return false;
    }
    if let Some(rest) = pattern.strip_prefix('?') {
        if text.is_empty() || text.starts_with('/') {
            return false;
        }
        return glob_inner(rest, &text[1..]);
    }
    let mut chars = pattern.chars();
    let Some(want) = chars.next() else {
        return text.is_empty();
    };
    let mut text_chars = text.chars();
    match text_chars.next() {
        Some(got) if got == want => glob_inner(chars.as_str(), text_chars.as_str()),
        _ => false,
    }
}

fn anchor_texts(docs: &[LexDoc]) -> HashMap<String, String> {
    let link_re = Regex::new(r"\[([^\]\n]*)\]\(([^)\s]+)\)|\[\[([^\]\n]+)\]\]").unwrap();
    let mut by_rel = HashSet::new();
    let mut by_suffix: HashMap<String, Vec<String>> = HashMap::new();
    let mut by_base: HashMap<String, Vec<String>> = HashMap::new();
    for doc in docs {
        by_rel.insert(doc.rel.clone());
        let mut start = doc.rel.find('/');
        while let Some(pos) = start {
            by_suffix.entry(doc.rel[pos + 1..].to_string()).or_default().push(doc.rel.clone());
            start = doc.rel[pos + 1..].find('/').map(|n| pos + 1 + n);
        }
        let base = doc.rel.rsplit('/').next().unwrap_or(&doc.rel);
        let base = base.strip_suffix(".md").unwrap_or(base);
        by_base.entry(base.to_string()).or_default().push(doc.rel.clone());
    }
    let mut anchors: HashMap<String, Vec<String>> = HashMap::new();
    for doc in docs {
        for cap in link_re.captures_iter(&doc.body) {
            let text = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let target = cap
                .get(2)
                .or_else(|| cap.get(3))
                .map(|m| m.as_str())
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .split('|')
                .next()
                .unwrap_or("")
                .trim();
            let mut target = target.to_string();
            while target.starts_with("./") {
                target = target[2..].to_string();
            }
            if target.is_empty() || target.contains("://") {
                continue;
            }
            let mut found = if by_rel.contains(&target) {
                Some(target.clone())
            } else {
                None
            };
            if found.is_none() {
                if let Some(suffix) = by_suffix.get(&target) {
                    if suffix.len() == 1 {
                        found = Some(suffix[0].clone());
                    }
                }
            }
            if found.is_none() {
                let base = target.rsplit('/').next().unwrap_or(&target);
                let base = base.strip_suffix(".md").unwrap_or(base);
                if let Some(hits) = by_base.get(base) {
                    if hits.len() == 1 {
                        found = Some(hits[0].clone());
                    }
                }
            }
            if let Some(found) = found {
                if found != doc.rel {
                    let piece = [text, doc.title.as_str()]
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    anchors.entry(found).or_default().push(piece);
                }
            }
        }
    }
    anchors.into_iter().map(|(k, v)| (k, v.join(" "))).collect()
}

pub fn parse_time(value: &str) -> Option<i64> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    // Accept YYYY-MM-DD or RFC3339-ish UTC timestamps. Enough for ordering.
    let date = if text.len() >= 10 { &text[..10] } else { return None };
    let parts: Vec<_> = date.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let year: i64 = parts[0].parse().ok()?;
    let month: i64 = parts[1].parse().ok()?;
    let day: i64 = parts[2].parse().ok()?;
    let mut seconds = ((year * 12 + month) * 31 + day) * 86400;
    if text.len() >= 19 {
        let h: i64 = text[11..13].parse().ok()?;
        let m: i64 = text[14..16].parse().ok()?;
        let s: i64 = text[17..19].parse().ok()?;
        seconds += h * 3600 + m * 60 + s;
    }
    Some(seconds)
}

pub fn meta_text(fields: &[(String, crate::frontmatter::FieldValue)]) -> String {
    let skip = Regex::new(
        r"(hash|sha256|_id$|^brain_schema_version$|^okf_version$|_at$|^timestamp$|^generated$|^verified$|^brain_provenance$|^brain_source_ref$|^brain_code_anchors$|^description$)",
    )
    .unwrap();
    let mut keys: Vec<_> = fields.iter().map(|(k, _)| k.clone()).collect();
    keys.sort();
    let mut values = Vec::new();
    for key in keys {
        if key == "title" || skip.is_match(&key) {
            continue;
        }
        if let Some((_, value)) = fields.iter().find(|(k, _)| k == &key) {
            match value {
                crate::frontmatter::FieldValue::Map(_) => {}
                crate::frontmatter::FieldValue::List(items) => {
                    for item in items {
                        let text = clean(&item.as_text());
                        if !text.is_empty() {
                            values.push(text);
                        }
                    }
                }
                other => {
                    let text = clean(&other.as_text());
                    if !text.is_empty() {
                        values.push(text);
                    }
                }
            }
        }
    }
    values.join(" ")
}

pub fn clean(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ").trim().to_string()
}

// Silence unused adapter until state_order is generic over the local Prepared type.
#[allow(dead_code)]
fn _keep_state_adapter() {
    let _ = ScoreState {
        rel: "",
        state_key: "",
        valid_from: "",
        observed_at: "",
    };
}
