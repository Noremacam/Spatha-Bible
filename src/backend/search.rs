use once_cell::sync::Lazy;
use rusqlite::{params, Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tracing::debug;

use crate::backend::bible_db::BibleDb;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Phrase = 1,
    AllWords = 2,
    WordForms = 3,
    Fuzzy1 = 4,
    Fuzzy2 = 5,
}

impl Tier {
    pub fn header_title(&self) -> Option<&'static str> {
        match self {
            Tier::Phrase | Tier::AllWords => None,
            Tier::WordForms => Some("Related word forms"),
            Tier::Fuzzy1 | Tier::Fuzzy2 => Some("Similar spellings"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub rowid: i64,
    pub canon: i64,
    pub rank: f64,
    pub tier: Tier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Canonical,
    Relevance,
}

#[derive(Debug, Clone, Default)]
pub struct HighlightSet {
    pub exact: HashSet<String>,
    pub prefixes: Vec<String>,
    pub variants: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct SearchSession {
    pub module: String,
    pub hits: Vec<Hit>,
    pub highlight: HighlightSet,
    pub sort: SortMode,
}

#[derive(Debug, Clone)]
pub struct VerseRow {
    pub rowid: i64,
    pub book: String,
    pub chapter: u32,
    pub verse: u32,
    pub text: String,
    pub tier: Tier,
}

impl std::fmt::Display for VerseRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}:{}", self.book, self.chapter, self.verse)
    }
}

struct Vocab {
    terms: Vec<String>,
}

static VOCAB_CACHE: Lazy<Mutex<HashMap<String, Arc<Vocab>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub fn invalidate_vocab_cache(module: &str) {
    if let Ok(mut cache) = VOCAB_CACHE.lock() {
        cache.remove(&module.to_ascii_uppercase());
    }
}

fn get_vocab(module: &str) -> Arc<Vocab> {
    let key = module.to_ascii_uppercase();
    if let Ok(cache) = VOCAB_CACHE.lock() {
        if let Some(v) = cache.get(&key) {
            return v.clone();
        }
    }

    let db_path = BibleDb::db_path_for_module(module);
    let mut terms = Vec::new();
    if let Ok(conn) = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        if let Ok(mut stmt) = conn.prepare("SELECT term FROM verses_vocab ORDER BY cnt DESC, term ASC") {
            if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
                for r in rows.flatten() {
                    terms.push(r);
                }
            }
        }
    }

    let arc = Arc::new(Vocab { terms });
    if let Ok(mut cache) = VOCAB_CACHE.lock() {
        cache.insert(key, arc.clone());
    }
    arc
}

/// Computes bounded Damerau-Levenshtein distance between two strings.
/// Supports insertions, deletions, substitutions, and transpositions.
pub fn damerau_levenshtein(s1: &str, s2: &str, max_dist: usize) -> Option<usize> {
    let a: Vec<char> = s1.chars().collect();
    let b: Vec<char> = s2.chars().collect();
    let n = a.len();
    let m = b.len();

    if n.abs_diff(m) > max_dist {
        return None;
    }

    let mut d = vec![vec![0usize; m + 1]; n + 1];

    for i in 0..=n {
        d[i][0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }

    for i in 1..=n {
        let mut min_in_row = d[i][0];
        for j in 1..=m {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            let mut val = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);

            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                val = val.min(d[i - 2][j - 2] + 1);
            }

            d[i][j] = val;
            min_in_row = min_in_row.min(val);
        }

        if min_in_row > max_dist {
            return None;
        }
    }

    let dist = d[n][m];
    if dist <= max_dist {
        Some(dist)
    } else {
        None
    }
}

pub fn normalize_token(s: &str) -> String {
    let lower = s.to_lowercase();
    lower
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

pub fn tokenize_query(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();

    for c in query.chars() {
        if c.is_alphanumeric() {
            cur.push(c);
        } else if !cur.is_empty() {
            let norm = normalize_token(&cur);
            if !norm.is_empty() {
                tokens.push(norm);
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        let norm = normalize_token(&cur);
        if !norm.is_empty() {
            tokens.push(norm);
        }
    }
    tokens
}

fn fts_quote_token(t: &str) -> String {
    let clean = t.replace('"', "");
    format!("\"{}\"", clean)
}

fn query_fts_tier(
    conn: &Connection,
    match_expr: &str,
    tier: Tier,
    book_filter: Option<&str>,
    seen_rowids: &mut HashSet<i64>,
    hits: &mut Vec<Hit>,
) {
    let sql = if book_filter.is_some() {
        "SELECT v.rowid, v.book_order, v.chapter, v.verse, verses_fts.rank \
         FROM verses_fts \
         JOIN verses v ON v.rowid = verses_fts.rowid \
         WHERE verses_fts MATCH ?1 AND v.book = ?2"
    } else {
        "SELECT v.rowid, v.book_order, v.chapter, v.verse, verses_fts.rank \
         FROM verses_fts \
         JOIN verses v ON v.rowid = verses_fts.rowid \
         WHERE verses_fts MATCH ?1"
    };

    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) => {
            debug!("Failed to prepare FTS statement: {} for match {}", e, match_expr);
            return;
        }
    };

    let parse_row = |row: &rusqlite::Row| -> rusqlite::Result<(i64, i64, u32, u32, f64)> {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, u32>(2)?,
            row.get::<_, u32>(3)?,
            row.get::<_, f64>(4)?,
        ))
    };

    let rows_iter: Vec<(i64, i64, u32, u32, f64)> = if let Some(bf) = book_filter {
        stmt.query_map(params![match_expr, bf], parse_row)
            .map(|mapped| mapped.flatten().collect())
            .unwrap_or_default()
    } else {
        stmt.query_map(params![match_expr], parse_row)
            .map(|mapped| mapped.flatten().collect())
            .unwrap_or_default()
    };

    for r in rows_iter {
        let rowid = r.0;
        if seen_rowids.insert(rowid) {
            let book_order = r.1;
            let chapter = r.2;
            let verse = r.3;
            let rank = r.4;
            let canon = book_order * 1_000_000 + (chapter as i64) * 1_000 + (verse as i64);
            hits.push(Hit {
                rowid,
                canon,
                rank,
                tier,
            });
        }
    }
}

pub fn run_search(module: &str, query: &str, book_filter: Option<&str>) -> SearchSession {
    let tokens = tokenize_query(query);
    let mut session = SearchSession {
        module: module.to_string(),
        hits: Vec::new(),
        highlight: HighlightSet::default(),
        sort: SortMode::Canonical,
    };

    let has_book_filter = book_filter.map_or(false, |b| !b.is_empty() && b != "All Books");
    if tokens.is_empty() && !has_book_filter {
        return session;
    }

    let db_path = BibleDb::db_path_for_module(module);
    let conn = match Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(_) => return session,
    };

    let bf = if has_book_filter { book_filter } else { None };

    // 1. If tokens empty but book filter is set: browse mode!
    if tokens.is_empty() {
        let bf_name = bf.unwrap();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT rowid, book_order, chapter, verse, 0.0 FROM verses WHERE book = ?1 ORDER BY chapter ASC, verse ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params![bf_name], |row| {
                let rowid: i64 = row.get(0)?;
                let book_order: i64 = row.get(1)?;
                let chapter: i64 = row.get(2)?;
                let verse: i64 = row.get(3)?;
                let canon = book_order * 1_000_000 + chapter * 1_000 + verse;
                Ok(Hit {
                    rowid,
                    canon,
                    rank: 0.0,
                    tier: Tier::AllWords,
                })
            }) {
                session.hits.extend(rows.flatten());
            }
        }
        return session;
    }

    // Set up highlight sets
    for t in &tokens {
        session.highlight.exact.insert(t.clone());
        if t.len() >= 3 {
            session.highlight.prefixes.push(t.clone());
        }
    }

    let mut seen_rowids = HashSet::new();

    // Tier 1: Exact Phrase (only if > 1 token)
    if tokens.len() > 1 {
        let phrase_expr = format!("\"{}\"", tokens.join(" "));
        query_fts_tier(
            &conn,
            &phrase_expr,
            Tier::Phrase,
            bf,
            &mut seen_rowids,
            &mut session.hits,
        );
    }

    // Tier 2: All Words (or exact single word)
    let all_words_expr = tokens
        .iter()
        .map(|t| fts_quote_token(t))
        .collect::<Vec<_>>()
        .join(" AND ");
    query_fts_tier(
        &conn,
        &all_words_expr,
        Tier::AllWords,
        bf,
        &mut seen_rowids,
        &mut session.hits,
    );

    // Tier 3: Word Forms (prefixes for tokens >= 3 chars)
    let has_prefix_token = tokens.iter().any(|t| t.len() >= 3);
    if has_prefix_token {
        let prefix_expr = tokens
            .iter()
            .map(|t| {
                if t.len() >= 3 {
                    format!("\"{}\"*", t.replace('"', ""))
                } else {
                    fts_quote_token(t)
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        query_fts_tier(
            &conn,
            &prefix_expr,
            Tier::WordForms,
            bf,
            &mut seen_rowids,
            &mut session.hits,
        );
    }

    // Tiers 4 & 5: Fuzzy matching using vocabulary
    let vocab = get_vocab(module);

    let mut token_d1_variants: Vec<Vec<String>> = Vec::new();
    let mut token_d2_variants: Vec<Vec<String>> = Vec::new();

    for t in &tokens {
        let max_dist = if t.len() < 3 {
            0
        } else if t.len() < 5 {
            1
        } else {
            2
        };

        let mut d1_list = Vec::new();
        let mut d2_list = Vec::new();

        if max_dist > 0 {
            for v_term in &vocab.terms {
                if v_term == t {
                    continue;
                }
                if let Some(dist) = damerau_levenshtein(t, v_term, max_dist) {
                    if dist == 1 {
                        if d1_list.len() < 25 {
                            d1_list.push(v_term.clone());
                        }
                    } else if dist == 2 {
                        if d2_list.len() < 25 {
                            d2_list.push(v_term.clone());
                        }
                    }
                }
            }
        }

        token_d1_variants.push(d1_list);
        token_d2_variants.push(d2_list);
    }

    // Tier 4: Fuzzy 1 (variants at distance 1)
    let has_any_d1 = token_d1_variants.iter().any(|list| !list.is_empty());
    if has_any_d1 {
        let mut d1_groups = Vec::new();
        for (i, t) in tokens.iter().enumerate() {
            let mut variants = vec![fts_quote_token(t)];
            for v in &token_d1_variants[i] {
                variants.push(fts_quote_token(v));
                session.highlight.variants.insert(v.clone());
            }
            d1_groups.push(format!("({})", variants.join(" OR ")));
        }
        let fuzzy1_expr = d1_groups.join(" AND ");
        query_fts_tier(
            &conn,
            &fuzzy1_expr,
            Tier::Fuzzy1,
            bf,
            &mut seen_rowids,
            &mut session.hits,
        );
    }

    // Tier 5: Fuzzy 2 (variants at distance 2)
    let has_any_d2 = token_d2_variants.iter().any(|list| !list.is_empty());
    if has_any_d2 {
        let mut d2_groups = Vec::new();
        for (i, t) in tokens.iter().enumerate() {
            let mut variants = vec![fts_quote_token(t)];
            for v in &token_d1_variants[i] {
                variants.push(fts_quote_token(v));
            }
            for v in &token_d2_variants[i] {
                variants.push(fts_quote_token(v));
                session.highlight.variants.insert(v.clone());
            }
            d2_groups.push(format!("({})", variants.join(" OR ")));
        }
        let fuzzy2_expr = d2_groups.join(" AND ");
        query_fts_tier(
            &conn,
            &fuzzy2_expr,
            Tier::Fuzzy2,
            bf,
            &mut seen_rowids,
            &mut session.hits,
        );
    }

    session.set_sort(SortMode::Canonical);
    session
}

impl SearchSession {
    pub fn highlight_set(&self) -> &HighlightSet {
        &self.highlight
    }

    pub fn total(&self) -> usize {
        self.hits.len()
    }

    pub fn set_sort(&mut self, mode: SortMode) {
        self.sort = mode;
        match mode {
            SortMode::Canonical => {
                self.hits.sort_by(|a, b| {
                    a.tier.cmp(&b.tier).then_with(|| a.canon.cmp(&b.canon))
                });
            }
            SortMode::Relevance => {
                self.hits.sort_by(|a, b| {
                    a.tier
                        .cmp(&b.tier)
                        .then_with(|| {
                            a.rank
                                .partial_cmp(&b.rank)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.canon.cmp(&b.canon))
                });
            }
        }
    }

    pub fn fetch_page(&self, start: usize, count: usize) -> Vec<VerseRow> {
        if start >= self.hits.len() {
            return Vec::new();
        }
        let end = (start + count).min(self.hits.len());
        let slice = &self.hits[start..end];

        let db_path = BibleDb::db_path_for_module(&self.module);
        let conn = match Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        let mut stmt = match conn.prepare(
            "SELECT book, chapter, verse, text FROM verses WHERE rowid = ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let mut rows = Vec::with_capacity(slice.len());
        for hit in slice {
            if let Ok(verse_data) = stmt.query_row(params![hit.rowid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, u32>(2)?,
                    row.get::<_, String>(3)?,
                ))
            }) {
                rows.push(VerseRow {
                    rowid: hit.rowid,
                    book: verse_data.0,
                    chapter: verse_data.1,
                    verse: verse_data.2,
                    text: clean_verse_text_internal(&verse_data.3),
                    tier: hit.tier,
                });
            }
        }
        rows
    }
}

pub fn highlight_markup(text: &str, set: &HighlightSet, tier: Tier) -> String {
    let mut result = String::with_capacity(text.len() + 64);
    let mut word_start = None;
    let mut last_idx = 0;

    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(idx, c)) in chars.iter().enumerate() {
        if c.is_alphanumeric() {
            if word_start.is_none() {
                word_start = Some(idx);
            }
        } else if let Some(start) = word_start {
            let word = &text[start..idx];
            let norm = normalize_token(word);
            let is_match = set.exact.contains(&norm)
                || (tier == Tier::WordForms && set.prefixes.iter().any(|p| norm.starts_with(p)))
                || ((tier == Tier::Fuzzy1 || tier == Tier::Fuzzy2) && set.variants.contains(&norm));

            let escaped = glib::markup_escape_text(word);
            if is_match {
                result.push_str("<b>");
                result.push_str(&escaped);
                result.push_str("</b>");
            } else {
                result.push_str(&escaped);
            }

            word_start = None;
            last_idx = idx;
        }

        if word_start.is_none() {
            let next_idx = if i + 1 < chars.len() {
                chars[i + 1].0
            } else {
                text.len()
            };
            if idx >= last_idx && next_idx > idx {
                let non_word = &text[idx..next_idx];
                result.push_str(&glib::markup_escape_text(non_word));
                last_idx = next_idx;
            }
        }
    }

    if let Some(start) = word_start {
        let word = &text[start..];
        let norm = normalize_token(word);
        let is_match = set.exact.contains(&norm)
            || (tier == Tier::WordForms && set.prefixes.iter().any(|p| norm.starts_with(p)))
            || ((tier == Tier::Fuzzy1 || tier == Tier::Fuzzy2) && set.variants.contains(&norm));

        let escaped = glib::markup_escape_text(word);
        if is_match {
            result.push_str("<b>");
            result.push_str(&escaped);
            result.push_str("</b>");
        } else {
            result.push_str(&escaped);
        }
    }

    result
}

fn clean_verse_text_internal(text: &str) -> String {
    crate::backend::bible_db::clean_verse_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_damerau_levenshtein() {
        assert_eq!(damerau_levenshtein("cat", "cat", 2), Some(0));
        assert_eq!(damerau_levenshtein("cat", "cats", 2), Some(1));
        assert_eq!(damerau_levenshtein("cats", "cat", 2), Some(1));
        assert_eq!(damerau_levenshtein("cat", "hat", 2), Some(1));
        assert_eq!(damerau_levenshtein("ab", "ba", 2), Some(1)); // transposition
        assert_eq!(damerau_levenshtein("shepard", "shepherd", 2), Some(2));
        assert_eq!(damerau_levenshtein("begining", "beginning", 2), Some(1));
        assert_eq!(damerau_levenshtein("Jeruselem", "Jerusalem", 2), Some(1));
        assert_eq!(damerau_levenshtein("recieve", "receive", 2), Some(1));
        assert_eq!(damerau_levenshtein("cat", "elephant", 2), None);
    }

    #[test]
    fn test_highlight_markup() {
        let mut set = HighlightSet::default();
        set.exact.insert("beginning".to_string());
        set.exact.insert("god".to_string());
        set.prefixes.push("fool".to_string());
        set.variants.insert("shepherd".to_string());

        let markup = highlight_markup("In the beginning God created heaven & earth.", &set, Tier::AllWords);
        assert_eq!(markup, "In the <b>beginning</b> <b>God</b> created heaven &amp; earth.");

        // Word forms highlighting only in Tier::WordForms
        let wf_markup = highlight_markup("The foolish man.", &set, Tier::WordForms);
        assert_eq!(wf_markup, "The <b>foolish</b> man.");

        let non_wf_markup = highlight_markup("The foolish man.", &set, Tier::AllWords);
        assert_eq!(non_wf_markup, "The foolish man.");

        // Fuzzy variants highlighting only in Tier::Fuzzy1/2
        let fz_markup = highlight_markup("The Lord is my shepherd.", &set, Tier::Fuzzy1);
        assert_eq!(fz_markup, "The Lord is my <b>shepherd</b>.");
    }

    #[test]
    fn test_search_tiers_and_sorting() {
        let _ = BibleDb::init_kjv_db();
        let _ = BibleDb::ensure_search_index("KJV", &[]);

        // 1. Phrase search: "in the beginning"
        let phrase_session = run_search("KJV", "in the beginning", None);
        assert!(phrase_session.total() > 0);
        let first_hit = &phrase_session.hits[0];
        assert_eq!(first_hit.tier, Tier::Phrase);

        // First page has 20
        let page1 = phrase_session.fetch_page(0, 20);
        assert_eq!(page1.len(), 20);
        assert_eq!(page1[0].book, "Genesis");
        assert_eq!(page1[0].chapter, 1);
        assert_eq!(page1[0].verse, 1);

        // 2. Word forms search: "fool"
        let fool_session = run_search("KJV", "fool", None);
        assert!(fool_session.total() > 50);
        let has_word_forms = fool_session.hits.iter().any(|h| h.tier == Tier::WordForms);
        assert!(has_word_forms, "Should find word forms for fool (fools, foolish)");

        // All exact hits come before word forms
        let first_wf_idx = fool_session.hits.iter().position(|h| h.tier == Tier::WordForms).unwrap();
        for i in 0..first_wf_idx {
            assert!(fool_session.hits[i].tier < Tier::WordForms);
        }

        // 3. Fuzzy search: "shepard" should find "shepherd" (Psalm 23:1)
        let shep_session = run_search("KJV", "shepard", None);
        assert!(shep_session.total() > 0);
        let found_psalm_23 = shep_session.fetch_page(0, shep_session.total()).into_iter().any(|r| {
            r.book == "Psalms" && r.chapter == 23 && r.verse == 1
        });
        assert!(found_psalm_23, "Fuzzy search for 'shepard' must find Psalm 23:1");

        // 4. Test SortMode
        let mut sort_test = phrase_session.clone();
        sort_test.set_sort(SortMode::Canonical);
        for w in sort_test.hits.windows(2) {
            if w[0].tier == w[1].tier {
                assert!(w[0].canon <= w[1].canon);
            }
        }

        sort_test.set_sort(SortMode::Relevance);
        for w in sort_test.hits.windows(2) {
            if w[0].tier == w[1].tier {
                assert!(w[0].rank <= w[1].rank || (w[0].rank == w[1].rank && w[0].canon <= w[1].canon));
            }
        }

        // 5. Book filter
        let luke_session = run_search("KJV", "Jesus", Some("Luke"));
        assert!(luke_session.total() > 0);
        let rows = luke_session.fetch_page(0, luke_session.total());
        for r in rows {
            assert_eq!(r.book, "Luke");
        }

        // 6. Syntax safety: punctuation, quotes, AND, OR, wildcards
        let safe_session = run_search("KJV", "\"AND OR * - ( ) ' \"\" test", None);
        let _ = safe_session.total(); // No panic or error

        // 7. Multi-word fuzzy search: "in the begining"
        let multi_fuzzy = run_search("KJV", "in the begining", None);
        assert!(multi_fuzzy.total() > 0);
        let has_gen1_1 = multi_fuzzy.fetch_page(0, multi_fuzzy.total()).into_iter().any(|r| {
            r.book == "Genesis" && r.chapter == 1 && r.verse == 1
        });
        assert!(has_gen1_1, "Multi-word fuzzy query 'in the begining' must find Genesis 1:1");

        // 8. Whole-word match: every Tier 2 hit for 'man' contains whole word 'man'
        let man_session = run_search("KJV", "man", Some("Genesis"));
        let exact_man = man_session.hits.iter().filter(|h| h.tier == Tier::AllWords).count();
        assert!(exact_man > 0);
        let man_rows = man_session.fetch_page(0, exact_man);
        for row in man_rows {
            let tokens = tokenize_query(&row.text);
            assert!(
                tokens.iter().any(|t| t == "man"),
                "Row {} {}:{} in exact tier must contain whole word 'man', but text was: {}",
                row.book, row.chapter, row.verse, row.text
            );
        }

        // 9. Pagination test: non-overlapping pages
        let p1 = phrase_session.fetch_page(0, 20);
        let p2 = phrase_session.fetch_page(20, 20);
        assert_eq!(p1.len(), 20);
        assert_eq!(p2.len(), phrase_session.total() - 20);
        let p1_ids: HashSet<i64> = p1.into_iter().map(|r| r.rowid).collect();
        for r in p2 {
            assert!(!p1_ids.contains(&r.rowid), "Page 2 must not duplicate rows from Page 1");
        }

        // 10. Performance bound: search must finish comfortably within 250ms
        let start = std::time::Instant::now();
        let perf_session = run_search("KJV", "light", None);
        let elapsed = start.elapsed();
        assert!(perf_session.total() > 0);
        assert!(elapsed < std::time::Duration::from_millis(250), "Search took {:?}, expected < 250ms", elapsed);
    }
}
