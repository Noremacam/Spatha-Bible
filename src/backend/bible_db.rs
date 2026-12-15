//! Per-Bible Scripture database providing instant, reliable full-text search
//! and passage retrieval scoped to the actively selected Bible translation.

use flate2::read::GzDecoder;
use once_cell::sync::Lazy;
use rusqlite::{params, Connection, OpenFlags};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tracing::{debug, info};

use super::cipher::SWCipher;
use super::versification::{ChapterSpec, Versification};

/// Schema version for indexed non-KJV Bible SQLite databases.
/// Bump this whenever SWORD versification decoding changes so existing cached
/// databases are automatically re-indexed from the on-disk SWORD files.
const BIBLE_DB_USER_VERSION: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionHeading {
    pub verse: u32,
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayVerse {
    pub verse: u32,
    pub html: String,
    pub poetry_level: u8,
    pub stanza_break: bool,
}

type DecodedVerseRow = (String, u32, u32, String, u32, String, u8, bool);

struct DecodedBibleTestament {
    verses: Vec<DecodedVerseRow>,
    headings: Vec<(String, u32, u32, u32, String, String)>,
}

static KJV_DB_GZ: &[u8] = include_bytes!("../../data/bible_kjv.db.gz");

pub struct BibleDb {
    conn: Mutex<Connection>,
}

static INIT_MUTEX: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static INDEX_MUTEX: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static BIBLE_DB_CACHE: Lazy<Mutex<HashMap<String, Arc<BibleDb>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

impl BibleDb {
    pub(crate) fn default_sword_data_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if p.exists() && !paths.contains(&p) {
                paths.push(p);
            }
        };

        if let Ok(sword_path) = std::env::var("SWORD_PATH") {
            for p in sword_path.split(':') {
                if !p.is_empty() {
                    push_unique(PathBuf::from(p));
                }
            }
        }

        push_unique(glib::user_data_dir().join("sword"));
        push_unique(glib::home_dir().join(".sword"));
        push_unique(glib::home_dir().join(".var/app/org.xiphos.Xiphos/.sword"));

        for sys_path in &[
            "/app/share/sword",
            "/usr/share/sword",
            "/usr/local/share/sword",
            "/var/lib/sword",
        ] {
            push_unique(PathBuf::from(sys_path));
        }

        push_unique(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("data")
                .join("sword"),
        );

        paths
    }

    fn effective_data_paths_for_module(module: &str, data_paths: &[PathBuf]) -> Vec<PathBuf> {
        if find_sword_module_data(module, data_paths).is_some() {
            return data_paths.to_vec();
        }
        let mut combined = data_paths.to_vec();
        for p in Self::default_sword_data_paths() {
            if !combined.contains(&p) {
                combined.push(p);
            }
        }
        combined
    }

    /// Returns the SQLite file path for a Bible module's database.
    pub fn db_path_for_module(module: &str) -> PathBuf {
        let user_data = glib::user_data_dir().join("spatha");
        let safe_name = module.to_ascii_lowercase().replace(' ', "_");
        user_data.join(format!("bible_{}.db", safe_name))
    }

    /// Checks if a search & display database is up to date for the given Bible module.
    pub fn is_module_ready(module: &str) -> bool {
        let path = Self::db_path_for_module(module);
        let has_kjv_sword = module.eq_ignore_ascii_case("KJV")
            && find_sword_module_data("KJV", &Self::default_sword_data_paths()).is_some();

        if !path.exists() {
            if module.eq_ignore_ascii_case("KJV") && !has_kjv_sword {
                let _ = Self::init_kjv_db();
                if !path.exists() {
                    return false;
                }
            } else {
                return false;
            }
        }

        match Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(conn) => {
                let v: u32 = conn
                    .query_row("PRAGMA user_version", [], |r| r.get(0))
                    .unwrap_or(0);
                let required_version = if module.eq_ignore_ascii_case("KJV") && !has_kjv_sword {
                    2
                } else {
                    BIBLE_DB_USER_VERSION
                };
                if v < required_version {
                    return false;
                }
                if module.eq_ignore_ascii_case("KJVA") {
                    let book_cnt: u32 = conn
                        .query_row("SELECT count(DISTINCT book) FROM verses", [], |r| r.get(0))
                        .unwrap_or(0);
                    if book_cnt < 80 {
                        return false;
                    }
                }
                true
            }
            Err(_) => false,
        }
    }

    /// Ensures the Bible module has an up-to-date search, heading, and rich-formatting database.
    /// Automatically re-indexes already-downloaded modules whose cached `.db` predates
    /// `BIBLE_DB_USER_VERSION` when their SWORD files are present on disk.
    pub fn ensure_search_index(module: &str, data_paths: &[PathBuf]) -> Result<(), String> {
        let _index_guard = INDEX_MUTEX.lock().unwrap_or_else(|p| p.into_inner());
        if Self::is_module_ready(module) {
            return Ok(());
        }

        let effective_paths = Self::effective_data_paths_for_module(module, data_paths);
        let has_sword = find_sword_module_data(module, &effective_paths).is_some();

        if module.eq_ignore_ascii_case("KJV") && !has_sword {
            Self::init_kjv_db()?;
        }

        let db_path = Self::db_path_for_module(module);
        if !db_path.exists() {
            return Self::index_module_locked(module, &effective_paths, false);
        }

        let current_version: u32 = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()
        .and_then(|c| c.query_row("PRAGMA user_version", [], |r| r.get(0)).ok())
        .unwrap_or(0);

        if current_version < BIBLE_DB_USER_VERSION && has_sword {
            info!(
                "Re-indexing {} from SWORD source (db schema v{} -> v{})",
                module, current_version, BIBLE_DB_USER_VERSION
            );
            return Self::index_module_locked(module, &effective_paths, true);
        }

        info!("Upgrading search index to v2 for module: {}", module);
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| e.to_string())?;

        conn.execute_batch(
            "PRAGMA synchronous = OFF;
             CREATE VIRTUAL TABLE IF NOT EXISTS verses_fts USING fts5(
                 text,
                 content='verses',
                 content_rowid='rowid',
                 tokenize='unicode61 remove_diacritics 2'
             );
             INSERT INTO verses_fts(verses_fts) VALUES('rebuild');
             CREATE VIRTUAL TABLE IF NOT EXISTS verses_vocab USING fts5vocab(verses_fts, 'row');
             PRAGMA user_version = 2;",
        )
        .map_err(|e| e.to_string())?;

        drop(conn);
        Self::invalidate_cache(module);
        info!("Search index successfully upgraded to v2 for module: {}", module);
        Ok(())
    }

    /// Global fallback for KJV
    #[allow(dead_code)]
    pub fn global() -> Option<Arc<BibleDb>> {
        Self::for_module("KJV")
    }

    /// Returns a cached or newly opened `BibleDb` for the specified Bible translation.
    /// Under the active-Bible design, queries are strictly scoped to this database.
    pub fn for_module(module: &str) -> Option<Arc<BibleDb>> {
        let key = module.to_ascii_uppercase();

        {
            let cache = BIBLE_DB_CACHE.lock().ok()?;
            if let Some(db) = cache.get(&key) {
                return Some(db.clone());
            }
        }

        if key == "KJV" {
            if !Self::is_module_ready(module) {
                let _ = Self::ensure_search_index("KJV", &[]);
            }
        }

        if !Self::is_module_ready(module) {
            return None;
        }

        let path = Self::db_path_for_module(module);
        match Self::open_path(&path) {
            Ok(db) => {
                let arc = Arc::new(db);
                if let Ok(mut cache) = BIBLE_DB_CACHE.lock() {
                    cache.insert(key, arc.clone());
                }
                Some(arc)
            }
            Err(e) => {
                debug!("Failed to open BibleDb for {}: {}", module, e);
                None
            }
        }
    }

    /// Invalidates in-memory cache for a module after indexing or re-indexing.
    pub fn invalidate_cache(module: &str) {
        if let Ok(mut cache) = BIBLE_DB_CACHE.lock() {
            cache.remove(&module.to_ascii_uppercase());
        }
        crate::backend::search::invalidate_vocab_cache(module);
    }

    /// Ensures the complete KJV database is unpacked from compressed assets.
    pub fn init_kjv_db() -> Result<PathBuf, String> {
        let _guard = INIT_MUTEX.lock().map_err(|e| e.to_string())?;
        let user_data = glib::user_data_dir().join("spatha");
        fs::create_dir_all(&user_data).map_err(|e| format!("Failed to create spatha data dir: {}", e))?;
        let db_path = user_data.join("bible_kjv.db");

        let need_unpack = match fs::metadata(&db_path) {
            Ok(meta) => {
                if meta.len() >= 1_000_000 {
                    let valid_existing = Connection::open_with_flags(
                        &db_path,
                        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )
                    .ok()
                    .and_then(|c| c.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0)).ok())
                    .map_or(false, |v| v >= 2);
                    !valid_existing
                } else {
                    true
                }
            }
            Err(_) => true,
        };

        if need_unpack {
            debug!("Inflating embedded Bible database ({} bytes compressed)...", KJV_DB_GZ.len());
            let mut decoder = GzDecoder::new(KJV_DB_GZ);
            let mut uncompressed = Vec::with_capacity(6 * 1024 * 1024);
            decoder
                .read_to_end(&mut uncompressed)
                .map_err(|e| format!("Failed to decompress bible database: {}", e))?;

            let tmp_path = user_data.join(format!("bible_kjv.db.tmp.{}", std::process::id()));
            fs::write(&tmp_path, &uncompressed)
                .map_err(|e| format!("Failed to write decompressed bible db: {}", e))?;
            fs::rename(&tmp_path, &db_path)
                .map_err(|e| format!("Failed to finalize bible db: {}", e))?;
            info!("Successfully inflated complete Bible database to {:?}", db_path);
        }

        Ok(db_path)
    }

    #[allow(dead_code)]
    pub fn open() -> Result<Self, String> {
        let path = Self::init_kjv_db()?;
        Self::open_path(&path)
    }

    pub fn open_path(path: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("Failed to open bible db at {:?}: {}", path, e))?;

        conn.execute_batch("PRAGMA query_only = ON; PRAGMA cache_size = -2000;")
            .map_err(|e| format!("Failed to configure bible db: {}", e))?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn get_chapter_verses(&self, book: &str, chapter: u32) -> Vec<(u32, String)> {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };

        let mut stmt = match conn.prepare(
            "SELECT verse, text FROM verses WHERE book = ?1 AND chapter = ?2 ORDER BY verse ASC",
        ) {
            Ok(s) => s,
            Err(e) => {
                debug!("Failed to prepare get_chapter_verses statement: {}", e);
                return Vec::new();
            }
        };

        let rows = stmt.query_map(params![book, chapter], |row| {
            let v: u32 = row.get(0)?;
            let text: String = row.get(1)?;
            Ok((v, clean_verse_text(&text)))
        });

        match rows {
            Ok(mapped) => mapped.filter_map(Result::ok).collect(),
            Err(e) => {
                debug!("Failed to query chapter verses: {}", e);
                Vec::new()
            }
        }
    }

    pub fn get_chapter_display_verses(&self, book: &str, chapter: u32) -> Vec<DisplayVerse> {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };

        if let Ok(mut stmt) = conn.prepare(
            "SELECT verse, text, display_html, poetry_level, stanza_break
             FROM verses
             WHERE book = ?1 AND chapter = ?2
             ORDER BY verse ASC",
        ) {
            if let Ok(mapped) = stmt.query_map(params![book, chapter], |row| {
                let verse: u32 = row.get(0)?;
                let text: String = row.get(1)?;
                let display_html: String = row.get(2)?;
                let poetry_level: i64 = row.get(3)?;
                let stanza_break: i64 = row.get(4)?;
                let html = if display_html.is_empty() {
                    glib::markup_escape_text(&clean_verse_text(&text)).to_string()
                } else {
                    display_html
                };
                Ok(DisplayVerse {
                    verse,
                    html,
                    poetry_level: poetry_level.clamp(0, 3) as u8,
                    stanza_break: stanza_break != 0,
                })
            }) {
                return mapped.filter_map(Result::ok).collect();
            }
        }

        drop(conn);
        self.get_chapter_verses(book, chapter)
            .into_iter()
            .map(|(verse, text)| DisplayVerse {
                verse,
                html: glib::markup_escape_text(&text).to_string(),
                poetry_level: 0,
                stanza_break: false,
            })
            .collect()
    }

    pub fn get_chapter_headings(&self, book: &str, chapter: u32) -> Vec<SectionHeading> {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };

        let mut stmt = match conn.prepare(
            "SELECT verse, kind, text
             FROM headings
             WHERE book = ?1 AND chapter = ?2
             ORDER BY verse ASC, ord ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        stmt.query_map(params![book, chapter], |row| {
            Ok(SectionHeading {
                verse: row.get(0)?,
                kind: row.get(1)?,
                text: row.get(2)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Returns the exact number of verses for a given book and chapter.
    pub fn get_chapter_verse_count(book: &str, chapter: u32) -> u32 {
        if let Some(b) = crate::backend::verse_key::find_book(book) {
            for v11n in [
                &Versification::KJV,
                &Versification::KJVA,
                &Versification::NRSVA,
                &Versification::LXX,
                &Versification::VULG,
                &Versification::LUTHER,
            ] {
                if let Some(cnt) = v11n.chapter_verse_count(b.osis_name, chapter) {
                    return cnt;
                }
            }
        }

        if let Some(db) = Self::for_module("KJV") {
            if let Ok(conn) = db.conn.lock() {
                if let Ok(count) = conn.query_row(
                    "SELECT count(*) FROM verses WHERE book = ?1 AND chapter = ?2",
                    params![book, chapter],
                    |row| row.get::<_, u32>(0),
                ) {
                    if count > 0 {
                        return count;
                    }
                }
            }
        }
        30
    }

    /// Returns the number of chapters for `book` in `module` (querying the module's
    /// indexed SQLite database when ready, or falling back to canonical metadata).
    pub fn get_book_chapter_count_for_module(module: &str, book: &str) -> u32 {
        let canonical = crate::backend::verse_key::find_book(book)
            .map(|b| b.name)
            .unwrap_or(book);
        if let Some(db) = Self::for_module(module) {
            if let Ok(conn) = db.conn.lock() {
                if let Ok(Some(max_ch)) = conn.query_row(
                    "SELECT MAX(chapter) FROM verses WHERE book = ?1",
                    params![canonical],
                    |row| row.get::<_, Option<u32>>(0),
                ) {
                    if max_ch > 0 {
                        return max_ch;
                    }
                }
            }
        }
        crate::backend::verse_key::find_book(book)
            .map(|b| b.chapter_count)
            .unwrap_or(1)
    }

    /// Returns the highest verse number for `(book, chapter)` in `module` (querying the
    /// module's indexed SQLite database when ready, or falling back to canonical data).
    pub fn get_chapter_verse_count_for_module(module: &str, book: &str, chapter: u32) -> u32 {
        let canonical = crate::backend::verse_key::find_book(book)
            .map(|b| b.name)
            .unwrap_or(book);
        if let Some(db) = Self::for_module(module) {
            if let Ok(conn) = db.conn.lock() {
                if let Ok(Some(max_v)) = conn.query_row(
                    "SELECT MAX(verse) FROM verses WHERE book = ?1 AND chapter = ?2",
                    params![canonical, chapter],
                    |row| row.get::<_, Option<u32>>(0),
                ) {
                    if max_v > 0 {
                        return max_v;
                    }
                }
            }
        }
        Self::get_chapter_verse_count(book, chapter)
    }

    /// Returns the list of biblical books present in a given Bible translation.
    /// Returns all available books from SQLite if indexed, or a suitable canonical default.
    pub fn get_books_for_module(module: &str) -> Vec<crate::backend::verse_key::BibleBook> {
        if let Some(db) = Self::for_module(module) {
            if let Ok(conn) = db.conn.lock() {
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT book, MAX(chapter) FROM verses GROUP BY book ORDER BY MIN(book_order)",
                ) {
                    if let Ok(rows) = stmt.query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
                    }) {
                        let pairs: Vec<(String, u32)> = rows.filter_map(Result::ok).collect();
                        if !pairs.is_empty() {
                            let mut books = Vec::new();
                            for (name, max_ch) in pairs {
                                if let Some(b) = crate::backend::verse_key::find_book(&name) {
                                    let mut book = b.clone();
                                    if max_ch > 0 {
                                        book.chapter_count = max_ch;
                                    }
                                    books.push(book);
                                }
                            }
                            if !books.is_empty() {
                                return books;
                            }
                        }
                    }
                }
            }
        }

        if module.eq_ignore_ascii_case("KJVA") {
            return Versification::KJVA.books();
        }

        // Fallback default placeholder: 66 Protestant canon books
        Versification::KJV.books()
    }

    /// Checks whether a specific book is contained within the translation.
    pub fn module_contains_book(module: &str, book: &str) -> bool {
        let canonical = crate::backend::verse_key::find_book(book)
            .map(|b| b.name)
            .unwrap_or(book);
        if let Some(db) = Self::for_module(module) {
            if let Ok(conn) = db.conn.lock() {
                if let Ok(found) = conn.query_row(
                    "SELECT 1 FROM verses WHERE book = ?1 LIMIT 1",
                    params![canonical],
                    |_| Ok(true),
                ) {
                    return found;
                }
            }
        }
        if module.eq_ignore_ascii_case("KJV") {
            if let Some(b) = crate::backend::verse_key::find_book(book) {
                return Versification::KJV.contains_osis(b.osis_name);
            }
        }
        if module.eq_ignore_ascii_case("KJVA") {
            if let Some(b) = crate::backend::verse_key::find_book(book) {
                return Versification::KJVA.contains_osis(b.osis_name);
            }
        }
        false
    }

    /// Rebuilds the SQLite database for a Bible module from scratch (e.g. after unlocking).
    pub fn reindex_module(module: &str, data_paths: &[PathBuf]) -> Result<(), String> {
        let _index_guard = INDEX_MUTEX.lock().unwrap_or_else(|p| p.into_inner());
        let db_path = Self::db_path_for_module(module);
        if db_path.exists() {
            let _ = fs::remove_file(&db_path);
        }
        Self::invalidate_cache(module);
        Self::index_module_locked(module, data_paths, true)
    }

    /// Generates/indexes a full SQLite search database for a given Bible module.
    pub fn index_module(module: &str, data_paths: &[PathBuf]) -> Result<(), String> {
        let _index_guard = INDEX_MUTEX.lock().unwrap_or_else(|p| p.into_inner());
        Self::index_module_locked(module, data_paths, false)
    }

    fn index_module_locked(
        module: &str,
        data_paths: &[PathBuf],
        force: bool,
    ) -> Result<(), String> {
        let effective_paths = Self::effective_data_paths_for_module(module, data_paths);
        let mod_data = find_sword_module_data(module, &effective_paths);

        if module.eq_ignore_ascii_case("KJV") && mod_data.is_none() {
            Self::init_kjv_db()?;
            return Ok(());
        }

        if !force && Self::is_module_ready(module) {
            return Ok(());
        }

        info!("Starting database indexing for Bible module: {}", module);
        let user_data = glib::user_data_dir().join("spatha");
        fs::create_dir_all(&user_data).map_err(|e| e.to_string())?;

        let db_path = Self::db_path_for_module(module);
        let tmp_seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = user_data.join(format!(
            "bible_{}.db.tmp.{}.{}",
            module.to_ascii_lowercase(),
            std::process::id(),
            tmp_seq
        ));

        if let Some(ref md) = mod_data {
            if md.is_encrypted && md.cipher_key.is_none() {
                return Err(format!(
                    "Bible module '{}' is locked and requires an unlock key",
                    module
                ));
            }
        }

        // 1. Decode from SWORD data files (zText / zText4 / RawText / RawText4)
        let mut verses: Vec<DecodedVerseRow> = Vec::new();
        let mut headings: Vec<(String, u32, u32, u32, String, String)> = Vec::new();
        if let Some(ref md) = mod_data {
            let v11n = Versification::resolve(&md.versification, &md.data_dir, &md.driver);
            debug!(
                "Found SWORD data dir for {}: {:?} (driver: {}, versification: {})",
                module, md.data_dir, md.driver, v11n.name
            );
            let ot_chapters = v11n.ot_chapters();
            let nt_chapters = v11n.nt_chapters();

            let cipher = md.cipher_key.as_deref().map(SWCipher::new);
            let drv_lower = md.driver.to_ascii_lowercase();
            match drv_lower.as_str() {
                "ztext" | "ztext4" => {
                    let is_4byte = drv_lower == "ztext4";
                    for (prefix, chapters) in [("ot", &ot_chapters), ("nt", &nt_chapters)] {
                        if !chapters.is_empty()
                            && find_compressed_triplet(&md.data_dir, prefix).is_some()
                        {
                            let decoded = decode_sword_ztext_testament(
                                &md.data_dir,
                                prefix,
                                chapters,
                                is_4byte,
                                cipher.as_ref(),
                            )?;
                            verses.extend(decoded.verses);
                            headings.extend(decoded.headings);
                        }
                    }
                }
                "rawtext" | "rawtext4" => {
                    let is_4byte = drv_lower == "rawtext4";
                    for (prefix, chapters) in [("ot", &ot_chapters), ("nt", &nt_chapters)] {
                        if !chapters.is_empty()
                            && md.data_dir.join(prefix).exists()
                            && md.data_dir.join(format!("{}.vss", prefix)).exists()
                        {
                            let decoded = decode_sword_rawtext_testament(
                                &md.data_dir,
                                prefix,
                                chapters,
                                is_4byte,
                                cipher.as_ref(),
                            )?;
                            verses.extend(decoded.verses);
                            headings.extend(decoded.headings);
                        }
                    }
                }
                _ => {}
            }
        }

        if verses.is_empty() {
            return Err(format!("No SWORD Scripture verses found to index for module {}", module));
        }

        // 3. Write into temporary SQLite database
        let _ = fs::remove_file(&tmp_path);
        let mut conn = Connection::open(&tmp_path).map_err(|e| e.to_string())?;

        conn.execute_batch(
            "PRAGMA synchronous = OFF;
             PRAGMA journal_mode = MEMORY;
             CREATE TABLE verses (
                 book TEXT NOT NULL,
                 chapter INTEGER NOT NULL,
                 verse INTEGER NOT NULL,
                 text TEXT NOT NULL,
                 book_order INTEGER NOT NULL,
                 display_html TEXT NOT NULL DEFAULT '',
                 poetry_level INTEGER NOT NULL DEFAULT 0,
                 stanza_break INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE headings (
                 book TEXT NOT NULL,
                 chapter INTEGER NOT NULL,
                 verse INTEGER NOT NULL,
                 ord INTEGER NOT NULL,
                 kind TEXT NOT NULL,
                 text TEXT NOT NULL
             );",
        )
        .map_err(|e| e.to_string())?;

        {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO verses (book, chapter, verse, text, book_order, display_html, poetry_level, stanza_break)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    )
                    .map_err(|e| e.to_string())?;

                for (book, chapter, verse, text, book_order, display_html, poetry_level, stanza_break) in &verses {
                    stmt.execute(params![
                        book,
                        chapter,
                        verse,
                        text,
                        book_order,
                        display_html,
                        i64::from(*poetry_level),
                        if *stanza_break { 1i64 } else { 0i64 }
                    ])
                    .map_err(|e| e.to_string())?;
                }
            }
            {
                let mut h_stmt = tx
                    .prepare("INSERT INTO headings (book, chapter, verse, ord, kind, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
                    .map_err(|e| e.to_string())?;

                for (book, chapter, verse, ord, kind, text) in &headings {
                    h_stmt
                        .execute(params![book, chapter, verse, ord, kind, text])
                        .map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        }

        conn.execute_batch(&format!(
            "CREATE INDEX idx_book_chap_verse ON verses(book, chapter, verse);
             CREATE INDEX idx_book_order ON verses(book_order, chapter, verse);
             CREATE INDEX idx_headings_book_chap ON headings(book, chapter, verse, ord);
             CREATE VIRTUAL TABLE verses_fts USING fts5(
                 text,
                 content='verses',
                 content_rowid='rowid',
                 tokenize='unicode61 remove_diacritics 2'
             );
             INSERT INTO verses_fts(verses_fts) VALUES('rebuild');
             CREATE VIRTUAL TABLE verses_vocab USING fts5vocab(verses_fts, 'row');
             PRAGMA user_version = {};",
            BIBLE_DB_USER_VERSION
        ))
        .map_err(|e| e.to_string())?;

        drop(conn);

        fs::rename(&tmp_path, &db_path).map_err(|e| e.to_string())?;
        Self::invalidate_cache(module);

        info!(
            "Successfully indexed search database for {} ({} verses) at {:?}",
            module,
            verses.len(),
            db_path
        );
        Ok(())
    }
}

/// Metadata resolved from a SWORD `.conf` file alongside the module's on-disk data directory.
pub(crate) struct SwordModuleData {
    pub data_dir: PathBuf,
    pub driver: String,
    pub versification: String,
    pub source_type: String,
    pub cipher_key: Option<String>,
    pub is_encrypted: bool,
    pub encoding: String,
}

/// Resolves the compressed SWORD block/verse/data triplet for `prefix` (`ot` or `nt`),
/// supporting book-compressed (`.bzs`/`.bzv`/`.bzz`), chapter-compressed (`.czs`/`.czv`/`.czz`),
/// and verse-compressed (`.vzs`/`.vzv`/`.vzz`) modules.
pub(crate) fn find_compressed_triplet(
    base_dir: &Path,
    prefix: &str,
) -> Option<(PathBuf, PathBuf, PathBuf)> {
    for (s_ext, v_ext, z_ext) in [
        ("bzs", "bzv", "bzz"),
        ("czs", "czv", "czz"),
        ("vzs", "vzv", "vzz"),
    ] {
        let s = base_dir.join(format!("{}.{}", prefix, s_ext));
        let v = base_dir.join(format!("{}.{}", prefix, v_ext));
        let z = base_dir.join(format!("{}.{}", prefix, z_ext));
        if s.exists() && v.exists() && z.exists() {
            return Some((s, v, z));
        }
    }
    None
}

/// Decodes raw bytes as UTF-8 when valid, otherwise falling back to Windows-1252 / Latin-1
/// so legacy older SWORD modules remain legible without replacement characters.
pub(crate) fn decode_sword_bytes(bytes: &[u8]) -> String {
    let trimmed = match bytes.iter().position(|&b| b == 0) {
        Some(pos) => &bytes[..pos],
        None => bytes,
    };
    if let Ok(s) = std::str::from_utf8(trimmed) {
        return s.to_string();
    }
    let mut out = String::with_capacity(trimmed.len());
    for &b in trimmed {
        let ch = match b {
            0x80 => '\u{20AC}',
            0x82 => '\u{201A}',
            0x83 => '\u{0192}',
            0x84 => '\u{201E}',
            0x85 => '\u{2026}',
            0x86 => '\u{2020}',
            0x87 => '\u{2021}',
            0x88 => '\u{02C6}',
            0x89 => '\u{2030}',
            0x8A => '\u{0160}',
            0x8B => '\u{2039}',
            0x8C => '\u{0152}',
            0x8E => '\u{017D}',
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201C}',
            0x94 => '\u{201D}',
            0x95 => '\u{2022}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            0x98 => '\u{02DC}',
            0x99 => '\u{2122}',
            0x9A => '\u{0161}',
            0x9B => '\u{203A}',
            0x9C => '\u{0153}',
            0x9E => '\u{017E}',
            0x9F => '\u{0178}',
            _ => b as char,
        };
        out.push(ch);
    }
    out
}

/// Resolves a SWORD `DataPath` relative to `base`, normalizing slashes and falling back
/// to case-insensitive component matching on POSIX filesystems when archives use different casing.
fn resolve_sword_data_path(base: &Path, raw_data_path: &str) -> Option<PathBuf> {
    let normalized = raw_data_path.trim().replace('\\', "/");
    let rel = normalized.trim_start_matches("./").trim_start_matches('/');
    if rel.is_empty() {
        return None;
    }

    let exact = base.join(rel);
    if exact.exists() {
        return Some(exact);
    }

    let mut cur = base.to_path_buf();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return None;
        }
        let direct = cur.join(seg);
        if direct.exists() {
            cur = direct;
            continue;
        }
        let mut matched = None;
        if let Ok(entries) = fs::read_dir(&cur) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.eq_ignore_ascii_case(seg) {
                        matched = Some(entry.path());
                        break;
                    }
                }
            }
        }
        cur = matched?;
    }

    cur.exists().then_some(cur)
}

/// Finds the data directory, driver, versification, and source markup type for a SWORD module.
pub(crate) fn find_sword_module_data(module: &str, data_paths: &[PathBuf]) -> Option<SwordModuleData> {
    let mod_lower = module.to_ascii_lowercase();

    for base in data_paths {
        let modsd = base.join("mods.d");
        if !modsd.is_dir() {
            continue;
        }

        if let Ok(entries) = fs::read_dir(&modsd) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map_or(false, |ext| ext.eq_ignore_ascii_case("conf"))
                {
                    let file_stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    let matches_name = file_stem.eq_ignore_ascii_case(&mod_lower);

                    // SWORD .conf files occasionally include Latin-1/Windows-1252 copyright
                    // and typographic symbols (e.g. NET / NETnotes), so decode with
                    // Windows-1252 fallback rather than inserting replacement diamonds.
                    if let Ok(raw) = fs::read(&path) {
                        let content = decode_sword_bytes(&raw);
                        let (sec, entries) = super::repository::parse_conf_entries(&content);
                        let section_matches =
                            sec.eq_ignore_ascii_case(module) || sec.eq_ignore_ascii_case(&mod_lower);
                        let mut mod_drv = "zText".to_string();
                        let mut data_path = String::new();
                        let mut versification = String::new();
                        let mut source_type = String::new();
                        let mut has_cipher_key = false;
                        let mut cipher_key_raw = String::new();
                        let mut encoding = String::new();

                        for (k, v) in entries {
                            let key = k.to_ascii_lowercase();
                            let val = v.trim();
                            match key.as_str() {
                                "moddrv" => mod_drv = val.to_string(),
                                "datapath" => data_path = val.to_string(),
                                "versification" => versification = val.to_string(),
                                "sourcetype" => source_type = val.to_string(),
                                "cipherkey" => {
                                    has_cipher_key = true;
                                    cipher_key_raw = val.to_string();
                                }
                                "encoding" => encoding = val.to_string(),
                                _ => {}
                            }
                        }

                        if matches_name || section_matches {
                            let cipher_key = if !cipher_key_raw.trim().is_empty() {
                                Some(cipher_key_raw.trim().to_string())
                            } else if has_cipher_key {
                                super::sword::SwordManager::load_stored_cipher_key(module)
                            } else {
                                None
                            };

                            if let Some(resolved) = resolve_sword_data_path(base, &data_path) {
                                return Some(SwordModuleData {
                                    data_dir: resolved,
                                    driver: mod_drv,
                                    versification,
                                    source_type,
                                    cipher_key,
                                    is_encrypted: has_cipher_key,
                                    encoding,
                                });
                            }
                            for other_base in data_paths {
                                if let Some(resolved) = resolve_sword_data_path(other_base, &data_path) {
                                    return Some(SwordModuleData {
                                        data_dir: resolved,
                                        driver: mod_drv,
                                        versification,
                                        source_type,
                                        cipher_key,
                                        is_encrypted: has_cipher_key,
                                        encoding,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    None
}

const MAX_ZTEXT_BZS_SIZE: u64 = 2 * 1024 * 1024; // 2 MB
const MAX_ZTEXT_BZV_SIZE: u64 = 5 * 1024 * 1024; // 5 MB
const MAX_ZTEXT_BZZ_SIZE: u64 = 50 * 1024 * 1024; // 50 MB
const MAX_ZTEXT_BLOCK_UNCOMPRESSED_SIZE: u64 = 5 * 1024 * 1024; // 5 MB
const MAX_ZTEXT_TOTAL_UNCOMPRESSED_SIZE: usize = 60 * 1024 * 1024; // 60 MB

const MAX_RAWTEXT_VSS_SIZE: u64 = 5 * 1024 * 1024; // 5 MB
const MAX_RAWTEXT_ENTRY_BYTES: usize = 256 * 1024; // 256 KB

fn read_ztext_raw_entry(
    bzv_bytes: &[u8],
    record_size: usize,
    num_entries: usize,
    decompressed_blocks: &HashMap<u32, Vec<u8>>,
    is_4byte_len: bool,
    idx: usize,
) -> Option<String> {
    if idx >= num_entries {
        return None;
    }
    let chunk = &bzv_bytes[idx * record_size..(idx + 1) * record_size];
    let b_idx = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
    let v_off = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize;
    let v_len = if is_4byte_len {
        u32::from_le_bytes(chunk[8..12].try_into().unwrap()) as usize
    } else {
        u16::from_le_bytes(chunk[8..10].try_into().unwrap()) as usize
    };

    if v_len == 0 || v_len > 64 * 1024 {
        return None;
    }

    let block = decompressed_blocks.get(&b_idx)?;
    if v_off.saturating_add(v_len) <= block.len() {
        Some(decode_sword_bytes(&block[v_off..v_off + v_len]))
    } else {
        None
    }
}

/// Decodes a SWORD zText / zText4 testament (`ot` or `nt`) with byte-accurate index traversal
/// and optional Sapphire II block decryption.
fn decode_sword_ztext_testament(
    base_dir: &Path,
    prefix: &str,
    chapters: &[ChapterSpec],
    is_4byte_len: bool,
    cipher: Option<&SWCipher>,
) -> Result<DecodedBibleTestament, String> {
    let (bzs_path, bzv_path, bzz_path) = find_compressed_triplet(base_dir, prefix)
        .ok_or_else(|| format!("SWORD zText files missing in {:?}", base_dir))?;

    // Sanity check file sizes to avoid unbounded memory consumption
    for (path, max_sz, desc) in [
        (&bzs_path, MAX_ZTEXT_BZS_SIZE, "block index .bzs"),
        (&bzv_path, MAX_ZTEXT_BZV_SIZE, "verse index .bzv"),
        (&bzz_path, MAX_ZTEXT_BZZ_SIZE, "compressed data .bzz"),
    ] {
        if let Ok(meta) = fs::metadata(path) {
            if meta.len() > max_sz {
                return Err(format!(
                    "Security violation: SWORD {} exceeds maximum size ({} bytes)",
                    desc,
                    meta.len()
                ));
            }
        }
    }

    let bzs_bytes = fs::read(&bzs_path).map_err(|e| e.to_string())?;
    let bzv_bytes = fs::read(&bzv_path).map_err(|e| e.to_string())?;
    let bzz_bytes = fs::read(&bzz_path).map_err(|e| e.to_string())?;

    let num_blocks = std::cmp::min(bzs_bytes.len() / 12, 10_000);
    let mut decompressed_blocks = HashMap::with_capacity(num_blocks);
    let mut total_decompressed_bytes = 0usize;

    for i in 0..num_blocks {
        let chunk = &bzs_bytes[i * 12..(i + 1) * 12];
        let offset = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize;
        let uc_size = u32::from_le_bytes(chunk[8..12].try_into().unwrap()) as usize;

        if size > 0 && offset.saturating_add(size) <= bzz_bytes.len() {
            let comp_slice = &bzz_bytes[offset..offset + size];
            let decrypted_buf;
            let zlib_input = if let Some(c) = cipher {
                decrypted_buf = c.decrypt_block(comp_slice);
                &decrypted_buf[..]
            } else {
                comp_slice
            };

            let mut decoder = flate2::read::ZlibDecoder::new(zlib_input);
            // Cap initial buffer allocation to prevent OOM panics on corrupt uc_size
            let safe_alloc = std::cmp::min(uc_size, 1024 * 1024);
            let mut uncomp = Vec::with_capacity(safe_alloc);
            let mut bounded_reader =
                std::io::Read::take(&mut decoder, MAX_ZTEXT_BLOCK_UNCOMPRESSED_SIZE + 1);
            match bounded_reader.read_to_end(&mut uncomp) {
                Ok(_) if uncomp.len() as u64 <= MAX_ZTEXT_BLOCK_UNCOMPRESSED_SIZE => {
                    total_decompressed_bytes += uncomp.len();
                    if total_decompressed_bytes > MAX_ZTEXT_TOTAL_UNCOMPRESSED_SIZE {
                        return Err(
                            "Security violation: Cumulative uncompressed SWORD zText size exceeded limit"
                                .to_string(),
                        );
                    }
                    decompressed_blocks.insert(i as u32, uncomp);
                }
                Ok(_) => {
                    return Err(
                        "Security violation: SWORD zText block uncompressed size exceeded limit"
                            .to_string(),
                    );
                }
                Err(e) => {
                    if cipher.is_some() && size > 2 {
                        return Err(format!(
                            "Invalid unlock key: failed to decrypt Bible block {}: {}",
                            i, e
                        ));
                    }
                }
            }
        }
    }

    let record_size = if is_4byte_len { 12 } else { 10 };
    let num_entries = bzv_bytes.len() / record_size;

    let mut verses = Vec::new();
    let mut headings = Vec::new();
    let mut entry_idx = 2; // skip testament and module headings
    let mut cur_book = "";

    for spec in chapters {
        if cur_book != spec.book_name {
            cur_book = spec.book_name;
            entry_idx += 1; // book heading
        }

        let mut chapter_state = ChapterMarkupState::default();
        if let Some(ch_raw) = read_ztext_raw_entry(
            &bzv_bytes,
            record_size,
            num_entries,
            &decompressed_blocks,
            is_4byte_len,
            entry_idx,
        ) {
            chapter_state.observe_chapter_intro(&ch_raw);
        }
        entry_idx += 1; // chapter heading

        for v in 1..=spec.verse_count {
            let raw = read_ztext_raw_entry(
                &bzv_bytes,
                record_size,
                num_entries,
                &decompressed_blocks,
                is_4byte_len,
                entry_idx,
            );
            entry_idx += 1;

            let Some(raw) = raw else {
                continue;
            };
            let parsed = parse_sword_verse_rich(&raw, spec.chapter, v, &mut chapter_state);
            if !parsed.plain_text.is_empty() {
                verses.push((
                    spec.book_name.to_string(),
                    spec.chapter,
                    v,
                    parsed.plain_text,
                    spec.book_order,
                    parsed.display_html,
                    parsed.poetry_level,
                    parsed.stanza_break,
                ));
                for (ord, (kind, heading_text)) in parsed.headings.into_iter().enumerate() {
                    headings.push((
                        spec.book_name.to_string(),
                        spec.chapter,
                        v,
                        ord as u32,
                        kind,
                        heading_text,
                    ));
                }
            }
        }
    }

    Ok(DecodedBibleTestament { verses, headings })
}

fn read_rawtext_raw_entry(
    vss_bytes: &[u8],
    record_size: usize,
    num_entries: usize,
    data_len: u64,
    reader: &mut BufReader<File>,
    is_4byte_len: bool,
    cipher: Option<&SWCipher>,
    idx: usize,
) -> Result<Option<String>, String> {
    if idx >= num_entries {
        return Ok(None);
    }
    let chunk = &vss_bytes[idx * record_size..(idx + 1) * record_size];
    let v_off = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as u64;
    let v_len = if is_4byte_len {
        u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize
    } else {
        u16::from_le_bytes(chunk[4..6].try_into().unwrap()) as usize
    };

    if v_len == 0 || v_len > MAX_RAWTEXT_ENTRY_BYTES {
        return Ok(None);
    }
    if v_off.saturating_add(v_len as u64) > data_len {
        return Ok(None);
    }

    reader.seek(SeekFrom::Start(v_off)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; v_len];
    reader.read_exact(&mut buf).map_err(|e| e.to_string())?;

    let plain_bytes = if let Some(c) = cipher {
        c.decrypt_block(&buf)
    } else {
        buf
    };
    Ok(Some(decode_sword_bytes(&plain_bytes)))
}

/// Decodes an uncompressed SWORD Bible testament (`RawText` = 6B `.vss`, `RawText4` = 8B `.vss`)
/// with optional per-entry Sapphire II decryption.
fn decode_sword_rawtext_testament(
    base_dir: &Path,
    prefix: &str,
    chapters: &[ChapterSpec],
    is_4byte_len: bool,
    cipher: Option<&SWCipher>,
) -> Result<DecodedBibleTestament, String> {
    let data_path = base_dir.join(prefix);
    let vss_path = base_dir.join(format!("{}.vss", prefix));

    if let Ok(meta) = fs::metadata(&vss_path) {
        if meta.len() > MAX_RAWTEXT_VSS_SIZE {
            return Err(format!(
                "Security violation: SWORD .vss index exceeds maximum size ({} bytes)",
                meta.len()
            ));
        }
    }

    let vss_bytes = fs::read(&vss_path).map_err(|e| e.to_string())?;
    let data_file = File::open(&data_path).map_err(|e| e.to_string())?;
    let data_len = data_file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut reader = BufReader::new(data_file);

    let record_size = if is_4byte_len { 8 } else { 6 };
    let num_entries = vss_bytes.len() / record_size;

    let mut verses = Vec::new();
    let mut headings = Vec::new();
    let mut entry_idx = 2usize; // skip testament and module headings
    let mut cur_book = "";

    for spec in chapters {
        if cur_book != spec.book_name {
            cur_book = spec.book_name;
            entry_idx += 1; // book heading
        }

        let mut chapter_state = ChapterMarkupState::default();
        if let Some(ch_raw) = read_rawtext_raw_entry(
            &vss_bytes,
            record_size,
            num_entries,
            data_len,
            &mut reader,
            is_4byte_len,
            cipher,
            entry_idx,
        )? {
            chapter_state.observe_chapter_intro(&ch_raw);
        }
        entry_idx += 1; // chapter heading

        for v in 1..=spec.verse_count {
            let cur_idx = entry_idx;
            entry_idx += 1;
            let Some(raw) = read_rawtext_raw_entry(
                &vss_bytes,
                record_size,
                num_entries,
                data_len,
                &mut reader,
                is_4byte_len,
                cipher,
                cur_idx,
            )? else {
                continue;
            };
            let parsed = parse_sword_verse_rich(&raw, spec.chapter, v, &mut chapter_state);
            if !parsed.plain_text.is_empty() {
                verses.push((
                    spec.book_name.to_string(),
                    spec.chapter,
                    v,
                    parsed.plain_text,
                    spec.book_order,
                    parsed.display_html,
                    parsed.poetry_level,
                    parsed.stanza_break,
                ));
                for (ord, (kind, heading_text)) in parsed.headings.into_iter().enumerate() {
                    headings.push((
                        spec.book_name.to_string(),
                        spec.chapter,
                        v,
                        ord as u32,
                        kind,
                        heading_text,
                    ));
                }
            }
        }
    }

    Ok(DecodedBibleTestament { verses, headings })
}

fn find_tag_end_quote_aware(rest: &str) -> Option<usize> {
    let mut in_quote: Option<char> = None;
    for (idx, ch) in rest.char_indices() {
        match (in_quote, ch) {
            (None, '"' | '\'') => in_quote = Some(ch),
            (Some(q), c) if q == c => in_quote = None,
            (None, '>') => return Some(idx),
            _ => {}
        }
    }
    None
}

fn extract_xml_attr(attrs: &str, attr_name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = &attrs[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let slice = &attrs[val_start..i];
            if i < bytes.len() {
                i += 1;
            }
            slice
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &attrs[val_start..i]
        };
        if name.eq_ignore_ascii_case(attr_name) {
            return Some(decode_bible_xml_entities(val));
        }
    }
    None
}

fn decode_bible_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            if semi <= 10 {
                let ent = &after[..semi];
                let decoded = match ent {
                    "amp" => Some("&"),
                    "quot" => Some("\""),
                    "apos" => Some("'"),
                    "lt" => Some("<"),
                    "gt" => Some(">"),
                    "nbsp" => Some(" "),
                    "ndash" => Some("\u{2013}"),
                    "mdash" => Some("\u{2014}"),
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push_str(ch);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn classify_title_kind(attrs: &str) -> Option<&'static str> {
    let raw_type = extract_xml_attr(attrs, "type")
        .map(|t| t.trim().to_ascii_lowercase())
        .unwrap_or_default();
    match raw_type.as_str() {
        "main" | "chapter" | "x-bookgroup" | "x-bookgroup-end" | "runninghead" | "continued" => {
            None
        }
        "psalm" => Some("psalm"),
        "acrostic" => Some("acrostic"),
        _ => Some("section"),
    }
}

fn find_closing_title_tag(lower_rest: &str) -> Option<(usize, usize)> {
    let mut search_from = 0usize;
    while let Some(rel) = lower_rest[search_from..].find("</title") {
        let pos = search_from + rel;
        let after_name = &lower_rest[pos + 7..];
        if after_name
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c.is_whitespace())
        {
            if let Some(rel_gt) = after_name.find('>') {
                return Some((pos, pos + 7 + rel_gt));
            }
            return None;
        }
        search_from = pos + 7;
    }
    None
}

#[derive(Debug, Default, Clone)]
struct ChapterMarkupState {
    active_jesus_q_ids: Vec<String>,
    in_gbf_red_letter: bool,
    in_lg: bool,
    current_l_level: u8,
    had_poetry_in_chapter: bool,
    pending_stanza_break: bool,
}

impl ChapterMarkupState {
    fn is_jesus_active(&self) -> bool {
        !self.active_jesus_q_ids.is_empty() || self.in_gbf_red_letter
    }

    fn observe_chapter_intro(&mut self, raw: &str) {
        let s = strip_sword_notes(raw);
        let lower = s.to_ascii_lowercase();
        let mut cursor = 0usize;

        while let Some(rel_lt) = s[cursor..].find('<') {
            let lt_pos = cursor + rel_lt;
            let Some(rel_gt) = find_tag_end_quote_aware(&s[lt_pos + 1..]) else {
                break;
            };
            let tag_end = lt_pos + 1 + rel_gt + 1;
            let raw_inner = s[lt_pos + 1..lt_pos + 1 + rel_gt].trim();
            let lower_inner = lower[lt_pos + 1..lt_pos + 1 + rel_gt].trim();

            if raw_inner == "FR" {
                self.in_gbf_red_letter = true;
                cursor = tag_end;
                continue;
            } else if raw_inner == "Fr" {
                self.in_gbf_red_letter = false;
                cursor = tag_end;
                continue;
            }

            let is_closing = lower_inner.starts_with('/');
            let is_self_closing = !is_closing && raw_inner.ends_with('/');
            let tag_body = lower_inner
                .trim_start_matches('/')
                .trim_end_matches('/')
                .trim();
            let raw_body = raw_inner
                .trim_start_matches('/')
                .trim_end_matches('/')
                .trim();
            let name_end = tag_body
                .find(|c: char| c.is_whitespace())
                .unwrap_or(tag_body.len());
            let tag_name = &tag_body[..name_end];
            let attrs = raw_body[name_end..].trim();

            if !is_closing && tag_name == "title" && !is_self_closing {
                if let Some((_, close_rel_gt)) = find_closing_title_tag(&lower[tag_end..]) {
                    cursor = tag_end + close_rel_gt + 1;
                    continue;
                }
            }

            match tag_name {
                "lg" => {
                    let has_sid = extract_xml_attr(attrs, "sID").is_some();
                    let has_eid = extract_xml_attr(attrs, "eID").is_some();
                    if is_closing || has_eid {
                        self.in_lg = false;
                        self.current_l_level = 0;
                    } else if has_sid || !is_self_closing {
                        self.in_lg = true;
                    }
                }
                "l" => {
                    let is_selah = extract_xml_attr(attrs, "type")
                        .map_or(false, |t| t.trim().eq_ignore_ascii_case("selah"));
                    if !is_selah {
                        let has_sid = extract_xml_attr(attrs, "sID").is_some();
                        let has_eid = extract_xml_attr(attrs, "eID").is_some();
                        if is_closing || has_eid {
                            self.current_l_level = 0;
                        } else if has_sid || !is_self_closing {
                            self.current_l_level = parse_l_level(attrs);
                            self.in_lg = true;
                        }
                    }
                }
                "q" => {
                    let sid = extract_xml_attr(attrs, "sID");
                    let eid = extract_xml_attr(attrs, "eID");
                    let is_jesus = extract_xml_attr(attrs, "who")
                        .map_or(false, |w| w.trim().eq_ignore_ascii_case("jesus"));
                    if let Some(id) = eid {
                        self.active_jesus_q_ids.retain(|x| x != &id);
                    } else if let Some(id) = sid {
                        if is_jesus && !self.active_jesus_q_ids.contains(&id) {
                            self.active_jesus_q_ids.push(id);
                        }
                    }
                }
                _ => {}
            }

            cursor = tag_end;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineStyle {
    WordsOfChrist,
    TransAdded,
    Em,
    Strong,
    SmallCaps,
    DivineName,
    Underline,
    Sup,
    Sub,
    Selah,
}

impl InlineStyle {
    fn open_tag(self) -> &'static str {
        match self {
            Self::WordsOfChrist => "<span class=\"words-of-christ\">",
            Self::TransAdded => "<em class=\"trans-added\">",
            Self::Em => "<em>",
            Self::Strong => "<strong>",
            Self::SmallCaps => "<span class=\"small-caps\">",
            Self::DivineName => "<span class=\"divine-name\">",
            Self::Underline => "<u>",
            Self::Sup => "<sup>",
            Self::Sub => "<sub>",
            Self::Selah => "<span class=\"poetry-selah\">",
        }
    }

    fn close_tag(self) -> &'static str {
        match self {
            Self::WordsOfChrist | Self::SmallCaps | Self::DivineName | Self::Selah => "</span>",
            Self::TransAdded | Self::Em => "</em>",
            Self::Strong => "</strong>",
            Self::Underline => "</u>",
            Self::Sup => "</sup>",
            Self::Sub => "</sub>",
        }
    }
}

#[derive(Debug)]
struct ParsedSwordVerse {
    plain_text: String,
    display_html: String,
    poetry_level: u8,
    stanza_break: bool,
    headings: Vec<(String, String)>,
}

fn parse_l_level(attrs: &str) -> u8 {
    extract_xml_attr(attrs, "level")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .map(|lvl| lvl.clamp(1, 3))
        .unwrap_or(1)
}

fn normalize_divine_name_small_caps(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let prev_is_apostrophe = start > 0 && matches!(chars[start - 1], '\'' | '\u{2019}');
            if prev_is_apostrophe && word.eq_ignore_ascii_case("s") {
                out.push('s');
            } else if word.len() >= 2 && word.bytes().all(|b| b.is_ascii_uppercase()) {
                let mut iter = word.chars();
                if let Some(first) = iter.next() {
                    out.push(first.to_ascii_uppercase());
                    for c in iter {
                        out.push(c.to_ascii_lowercase());
                    }
                }
            } else {
                out.push_str(&word);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn strip_strongs_brackets_only(text: &str) -> String {
    if !text.contains("[G") && !text.contains("[H") {
        return text.to_string();
    }
    let mut cleaned = String::with_capacity(text.len());
    let mut in_bracket = false;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' && i + 1 < chars.len() && (chars[i + 1] == 'G' || chars[i + 1] == 'H') {
            in_bracket = true;
            i += 1;
            continue;
        }
        if in_bracket {
            if chars[i] == ']' {
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        cleaned.push(chars[i]);
        i += 1;
    }
    cleaned
}

fn strip_sword_notes(raw: &str) -> String {
    let mut cut = raw.len().min(64 * 1024);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut s = raw[..cut].to_string();

    // Strip OSIS <note>...</note> and self-closing <note .../>
    let mut iterations = 0usize;
    let mut note_search_from = 0usize;
    while iterations < 200 {
        let lower = s.to_ascii_lowercase();
        let Some(rel_start) = lower[note_search_from..].find("<note") else {
            break;
        };
        let start = note_search_from + rel_start;
        let after_name = &lower[start + 5..];
        if !after_name
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/')
        {
            note_search_from = start + 5;
            continue;
        }
        iterations += 1;
        let Some(rel_gt) = find_tag_end_quote_aware(&s[start + 1..]) else {
            break;
        };
        let tag_end = start + 1 + rel_gt + 1;
        let is_self_closing = s[start + 1..start + 1 + rel_gt].trim_end().ends_with('/');
        if is_self_closing {
            s.replace_range(start..tag_end, "");
            note_search_from = start;
        } else if let Some(end_rel) = lower[tag_end..].find("</note>") {
            s.replace_range(start..tag_end + end_rel + 7, "");
            note_search_from = start;
        } else {
            s.replace_range(start..tag_end, "");
            note_search_from = start;
        }
    }

    // Strip GBF footnotes <RF>...<Rf> (case-sensitive, distinct from red-letter <FR>...<Fr>)
    let mut gbf_iters = 0usize;
    let mut rf_from = 0usize;
    while gbf_iters < 200 {
        let Some(rel_start) = s[rf_from..].find("<RF>") else {
            break;
        };
        gbf_iters += 1;
        let start = rf_from + rel_start;
        if let Some(end_rel) = s[start + 4..].find("<Rf>") {
            s.replace_range(start..start + 4 + end_rel + 4, "");
            rf_from = start;
        } else {
            s.replace_range(start..start + 4, "");
            rf_from = start;
        }
    }

    s
}

fn has_bare_osis_line_break_outside_titles(s: &str, lower: &str) -> bool {
    let mut cursor = 0usize;
    while let Some(rel_lt) = s[cursor..].find('<') {
        let lt_pos = cursor + rel_lt;
        let Some(rel_gt) = find_tag_end_quote_aware(&s[lt_pos + 1..]) else {
            break;
        };
        let tag_end = lt_pos + 1 + rel_gt + 1;
        let raw_inner = s[lt_pos + 1..lt_pos + 1 + rel_gt].trim();
        let lower_inner = lower[lt_pos + 1..lt_pos + 1 + rel_gt].trim();

        let is_open_title = lower_inner.starts_with("title")
            && lower_inner[5..]
                .chars()
                .next()
                .map_or(true, |c| c.is_whitespace() || c == '/');
        if is_open_title && !raw_inner.ends_with('/') {
            if let Some((_, close_rel_gt)) = find_closing_title_tag(&lower[tag_end..]) {
                cursor = tag_end + close_rel_gt + 1;
                continue;
            }
        }

        if !lower_inner.starts_with('/') && raw_inner.ends_with('/') {
            let tag_body = lower_inner.trim_end_matches('/').trim();
            let raw_body = raw_inner.trim_end_matches('/').trim();
            let name_end = tag_body
                .find(|c: char| c.is_whitespace())
                .unwrap_or(tag_body.len());
            if &tag_body[..name_end] == "l" {
                let attrs = raw_body[name_end..].trim();
                let is_selah = extract_xml_attr(attrs, "type")
                    .map_or(false, |t| t.trim().eq_ignore_ascii_case("selah"));
                let has_sid = extract_xml_attr(attrs, "sID").is_some();
                let has_eid = extract_xml_attr(attrs, "eID").is_some();
                if !is_selah && !has_sid && !has_eid {
                    return true;
                }
            }
        }

        cursor = tag_end;
    }
    false
}

struct RichHtmlEmitter<'a> {
    out: String,
    open_tags: Vec<InlineStyle>,
    q_container_stack: Vec<bool>,
    local_styles: Vec<InlineStyle>,
    hi_stack: Vec<Option<InlineStyle>>,
    pending_subline_level: Option<u8>,
    in_subline: bool,
    last_emitted_space: bool,
    /// A structural tag (`<l>`, `<lg>`, `<lb>`, `<p>`, `<milestone>`) separated two words
    /// without any whitespace in the source. The plain text already got a space for it;
    /// the display HTML gets one before the next word unless a new poetic line opens.
    pending_word_gap: bool,
    state: &'a mut ChapterMarkupState,
}

impl<'a> RichHtmlEmitter<'a> {
    fn new(cap: usize, state: &'a mut ChapterMarkupState) -> Self {
        Self {
            out: String::with_capacity(cap),
            open_tags: Vec::new(),
            q_container_stack: Vec::new(),
            local_styles: Vec::new(),
            hi_stack: Vec::new(),
            pending_subline_level: None,
            in_subline: false,
            last_emitted_space: true,
            pending_word_gap: false,
            state,
        }
    }

    fn desired_styles(&self) -> Vec<InlineStyle> {
        let mut desired = Vec::new();
        let jesus_active = self.state.is_jesus_active()
            || self.q_container_stack.iter().any(|&is_j| is_j);
        if jesus_active {
            desired.push(InlineStyle::WordsOfChrist);
        }
        for &st in &self.local_styles {
            if !desired.contains(&st) {
                desired.push(st);
            }
        }
        desired
    }

    fn close_all_open_tags(&mut self) {
        while let Some(st) = self.open_tags.pop() {
            self.out.push_str(st.close_tag());
        }
    }

    /// Closes open style tags that are no longer wanted and returns the desired style
    /// list plus how many of its leading entries are still open.
    fn close_undesired_tags(&mut self) -> (Vec<InlineStyle>, usize) {
        let desired = self.desired_styles();
        let mut common = 0usize;
        while common < self.open_tags.len()
            && common < desired.len()
            && self.open_tags[common] == desired[common]
        {
            common += 1;
        }
        while self.open_tags.len() > common {
            if let Some(st) = self.open_tags.pop() {
                self.out.push_str(st.close_tag());
            }
        }
        (desired, common)
    }

    fn sync_tags_to_desired(&mut self) {
        let (desired, common) = self.close_undesired_tags();
        for &st in &desired[common..] {
            self.out.push_str(st.open_tag());
            self.open_tags.push(st);
        }
    }

    fn trim_trailing_ascii_space(&mut self) {
        while self.out.ends_with(' ') {
            self.out.pop();
        }
    }

    fn flush_pending_subline(&mut self) {
        if let Some(lvl) = self.pending_subline_level.take() {
            self.trim_trailing_ascii_space();
            self.close_all_open_tags();
            self.trim_trailing_ascii_space();
            if self.in_subline {
                self.out.push_str("</span>");
            }
            let clamped = lvl.clamp(1, 3);
            self.out.push_str(&format!(
                "<span class=\"poetry-subline poetry-subline-level-{}\">",
                clamped
            ));
            self.in_subline = true;
            self.last_emitted_space = true;
            self.pending_word_gap = false;
        }
    }

    fn mark_word_gap(&mut self) {
        self.pending_word_gap = true;
    }

    fn emit_text_chunk(&mut self, decoded_no_brackets: &str, plain_out: &mut String, seen_verse_text: &mut bool) {
        if decoded_no_brackets.is_empty() {
            return;
        }
        plain_out.push_str(decoded_no_brackets);
        if !decoded_no_brackets.trim().is_empty() {
            *seen_verse_text = true;
            self.state.pending_stanza_break = false;
        }

        // Whitespace right before a new poetic line is replaced by the line break itself.
        let has_visible_text = decoded_no_brackets.chars().any(|c| !c.is_whitespace());
        if !has_visible_text && self.pending_subline_level.is_some() {
            return;
        }

        // Open any pending poetic line *before* normalizing whitespace, so the
        // "last emitted a space" state reflects this chunk's own characters rather
        // than being reset afterwards (which used to swallow the next word gap).
        self.flush_pending_subline();

        let mut normalized = String::with_capacity(decoded_no_brackets.len() + 1);
        if std::mem::take(&mut self.pending_word_gap) && !self.last_emitted_space {
            normalized.push(' ');
            self.last_emitted_space = true;
        }
        for ch in decoded_no_brackets.chars() {
            if ch.is_whitespace() {
                if !self.last_emitted_space {
                    normalized.push(' ');
                    self.last_emitted_space = true;
                }
            } else {
                normalized.push(ch);
                self.last_emitted_space = false;
            }
        }

        if normalized.is_empty() {
            return;
        }

        let in_divine_name = self.local_styles.contains(&InlineStyle::DivineName);
        let styled_text = if in_divine_name {
            normalize_divine_name_small_caps(&normalized)
        } else {
            normalized
        };

        // A leading word gap belongs between the previous run and the next one, so it
        // goes after closing finished styles but before opening new ones.
        let styled_text = match styled_text.strip_prefix(' ') {
            Some(rest) => {
                self.close_undesired_tags();
                self.out.push(' ');
                rest.to_string()
            }
            None => styled_text,
        };
        if styled_text.is_empty() {
            return;
        }

        self.sync_tags_to_desired();
        self.out.push_str(&glib::markup_escape_text(&styled_text));
    }

    fn finish(mut self) -> String {
        self.pending_subline_level = None;
        self.trim_trailing_ascii_space();
        self.close_all_open_tags();
        self.trim_trailing_ascii_space();
        if self.in_subline {
            self.out.push_str("</span>");
            self.in_subline = false;
        }
        self.out.trim().to_string()
    }
}

/// Parses raw SWORD OSIS/GBF verse markup into:
/// - `plain_text` (no HTML tags, headings, or notes — used for FTS5, copy, and VOTD),
/// - `display_html` (sanitized allowlisted HTML spans for reader view),
/// - `poetry_level` (0 = prose, 1..=3 = poetic base indent), `stanza_break`, and
/// - pre-verse `headings`.
fn parse_sword_verse_rich(
    raw: &str,
    chapter: u32,
    verse: u32,
    state: &mut ChapterMarkupState,
) -> ParsedSwordVerse {
    let s = strip_sword_notes(raw);
    let lower = s.to_ascii_lowercase();
    let has_bare_l = has_bare_osis_line_break_outside_titles(&s, &lower);

    let prev_pending_stanza = state.pending_stanza_break;
    state.pending_stanza_break = false;

    let mut plain_out = String::with_capacity(s.len());
    let mut headings: Vec<(String, String)> = Vec::new();
    let mut seen_verse_text = false;
    let inherited_level = if state.in_lg {
        state.current_l_level.max(1)
    } else {
        0
    };
    let mut verse_poetry_level: u8 = if has_bare_l {
        inherited_level.max(1)
    } else {
        inherited_level
    };
    let mut explicit_stanza_break_before_text = false;
    let mut consecutive_line_milestones = 0u8;

    let mut emitter = RichHtmlEmitter::new(s.len() + 64, state);
    let mut cursor = 0usize;

    while let Some(rel_lt) = s[cursor..].find('<') {
        let lt_pos = cursor + rel_lt;
        if lt_pos > cursor {
            let chunk = &s[cursor..lt_pos];
            let decoded = decode_bible_xml_entities(chunk);
            let no_brackets = strip_strongs_brackets_only(&decoded);
            if !no_brackets.trim().is_empty() {
                consecutive_line_milestones = 0;
            }
            emitter.emit_text_chunk(&no_brackets, &mut plain_out, &mut seen_verse_text);
        }

        let after_lt = &s[lt_pos + 1..];
        let Some(rel_gt) = find_tag_end_quote_aware(after_lt) else {
            let decoded = decode_bible_xml_entities(&s[lt_pos..]);
            let no_brackets = strip_strongs_brackets_only(&decoded);
            emitter.emit_text_chunk(&no_brackets, &mut plain_out, &mut seen_verse_text);
            cursor = s.len();
            break;
        };

        let tag_end = lt_pos + 1 + rel_gt + 1;
        let raw_inner = s[lt_pos + 1..lt_pos + 1 + rel_gt].trim();
        let lower_inner = lower[lt_pos + 1..lt_pos + 1 + rel_gt].trim();

        if raw_inner.starts_with('!') || raw_inner.starts_with('?') {
            cursor = tag_end;
            continue;
        }

        // Case-sensitive GBF inline formatting tags
        match raw_inner {
            "FR" => {
                emitter.state.in_gbf_red_letter = true;
                cursor = tag_end;
                continue;
            }
            "Fr" => {
                emitter.state.in_gbf_red_letter = false;
                cursor = tag_end;
                continue;
            }
            "FI" => {
                emitter.local_styles.push(InlineStyle::Em);
                cursor = tag_end;
                continue;
            }
            "Fi" => {
                if let Some(pos) = emitter.local_styles.iter().rposition(|&st| st == InlineStyle::Em) {
                    emitter.local_styles.remove(pos);
                }
                cursor = tag_end;
                continue;
            }
            "FB" => {
                emitter.local_styles.push(InlineStyle::Strong);
                cursor = tag_end;
                continue;
            }
            "Fb" => {
                if let Some(pos) = emitter.local_styles.iter().rposition(|&st| st == InlineStyle::Strong) {
                    emitter.local_styles.remove(pos);
                }
                cursor = tag_end;
                continue;
            }
            _ => {}
        }

        let is_closing = lower_inner.starts_with('/');
        let is_self_closing = !is_closing && raw_inner.ends_with('/');
        let tag_body = lower_inner
            .trim_start_matches('/')
            .trim_end_matches('/')
            .trim();
        let raw_body = raw_inner
            .trim_start_matches('/')
            .trim_end_matches('/')
            .trim();
        let name_end = tag_body
            .find(|c: char| c.is_whitespace())
            .unwrap_or(tag_body.len());
        let tag_name = &tag_body[..name_end];
        let attrs = raw_body[name_end..].trim();

        if !is_closing && tag_name == "title" {
            if is_self_closing {
                cursor = tag_end;
                continue;
            }
            if let Some((close_rel_lt, close_rel_gt)) = find_closing_title_tag(&lower[tag_end..]) {
                let close_lt = tag_end + close_rel_lt;
                let close_gt = tag_end + close_rel_gt;
                let inner = &s[tag_end..close_lt];
                cursor = close_gt + 1;

                if !seen_verse_text {
                    if let Some(kind) = classify_title_kind(attrs) {
                        let stripped = clean_verse_text(inner);
                        let decoded = decode_bible_xml_entities(&stripped);
                        let cleaned_heading =
                            decoded.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !cleaned_heading.is_empty() {
                            let skip_bare_num = verse == 1 && {
                                let no_dot = cleaned_heading
                                    .trim_end_matches('.')
                                    .trim()
                                    .to_ascii_lowercase();
                                no_dot == format!("psalm {}", chapter)
                                    || no_dot == format!("chapter {}", chapter)
                            };
                            if !skip_bare_num {
                                headings.push((kind.to_string(), cleaned_heading));
                            }
                        }
                    }
                }
                continue;
            }
            cursor = tag_end;
            continue;
        }

        match tag_name {
            "q" => {
                let sid = extract_xml_attr(attrs, "sID");
                let eid = extract_xml_attr(attrs, "eID");
                let is_jesus = extract_xml_attr(attrs, "who")
                    .map_or(false, |w| w.trim().eq_ignore_ascii_case("jesus"));
                let marker = extract_xml_attr(attrs, "marker").filter(|m| !m.is_empty());

                if let Some(id) = eid {
                    if let Some(m) = marker.as_deref() {
                        emitter.emit_text_chunk(m, &mut plain_out, &mut seen_verse_text);
                    }
                    emitter.state.active_jesus_q_ids.retain(|x| x != &id);
                } else if let Some(id) = sid {
                    if is_jesus && !emitter.state.active_jesus_q_ids.contains(&id) {
                        emitter.state.active_jesus_q_ids.push(id);
                    }
                    if let Some(m) = marker.as_deref() {
                        emitter.emit_text_chunk(m, &mut plain_out, &mut seen_verse_text);
                    }
                } else if is_closing {
                    emitter.q_container_stack.pop();
                } else if !is_self_closing {
                    emitter.q_container_stack.push(is_jesus);
                    if let Some(m) = marker.as_deref() {
                        emitter.emit_text_chunk(m, &mut plain_out, &mut seen_verse_text);
                    }
                } else if let Some(m) = marker.as_deref() {
                    emitter.emit_text_chunk(m, &mut plain_out, &mut seen_verse_text);
                }
            }
            "transchange" => {
                if is_closing {
                    if let Some(pos) = emitter
                        .local_styles
                        .iter()
                        .rposition(|&st| st == InlineStyle::TransAdded)
                    {
                        emitter.local_styles.remove(pos);
                    }
                } else if !is_self_closing {
                    let tc_type = extract_xml_attr(attrs, "type")
                        .map(|t| t.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    if matches!(
                        tc_type.as_str(),
                        "" | "added" | "supplied" | "amplified" | "implied"
                    ) {
                        emitter.local_styles.push(InlineStyle::TransAdded);
                    }
                }
            }
            "hi" => {
                if is_closing {
                    if let Some(Some(st)) = emitter.hi_stack.pop() {
                        if let Some(pos) = emitter.local_styles.iter().rposition(|&x| x == st) {
                            emitter.local_styles.remove(pos);
                        }
                    }
                } else if !is_self_closing {
                    let hi_type = extract_xml_attr(attrs, "type")
                        .map(|t| t.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    let style = match hi_type.as_str() {
                        "italic" | "emphasis" | "illuminated" | "" => Some(InlineStyle::Em),
                        "bold" => Some(InlineStyle::Strong),
                        "small-caps" => Some(InlineStyle::SmallCaps),
                        "underline" => Some(InlineStyle::Underline),
                        "super" => Some(InlineStyle::Sup),
                        "sub" => Some(InlineStyle::Sub),
                        _ => None,
                    };
                    if let Some(st) = style {
                        emitter.local_styles.push(st);
                    }
                    emitter.hi_stack.push(style);
                }
            }
            "divinename" => {
                if is_closing {
                    if let Some(pos) = emitter
                        .local_styles
                        .iter()
                        .rposition(|&st| st == InlineStyle::DivineName)
                    {
                        emitter.local_styles.remove(pos);
                    }
                } else if !is_self_closing {
                    emitter.local_styles.push(InlineStyle::DivineName);
                }
            }
            "lg" => {
                if !plain_out.is_empty() && !plain_out.ends_with(' ') {
                    plain_out.push(' ');
                }
                emitter.mark_word_gap();
                let has_sid = extract_xml_attr(attrs, "sID").is_some();
                let has_eid = extract_xml_attr(attrs, "eID").is_some();
                if is_closing || has_eid {
                    emitter.state.in_lg = false;
                    emitter.state.current_l_level = 0;
                    if seen_verse_text {
                        emitter.state.pending_stanza_break = true;
                    } else if emitter.state.had_poetry_in_chapter {
                        explicit_stanza_break_before_text = true;
                    }
                } else if has_sid || !is_self_closing {
                    emitter.state.in_lg = true;
                    if !seen_verse_text && emitter.state.had_poetry_in_chapter {
                        explicit_stanza_break_before_text = true;
                    } else if seen_verse_text {
                        emitter.pending_subline_level = Some(1);
                    }
                }
            }
            "l" => {
                let is_selah = extract_xml_attr(attrs, "type")
                    .map_or(false, |t| t.trim().eq_ignore_ascii_case("selah"));
                let has_sid = extract_xml_attr(attrs, "sID").is_some();
                let has_eid = extract_xml_attr(attrs, "eID").is_some();

                if is_selah {
                    if !plain_out.is_empty() && !plain_out.ends_with(' ') {
                        plain_out.push(' ');
                    }
                    emitter.mark_word_gap();
                    if is_closing || has_eid {
                        if let Some(pos) = emitter
                            .local_styles
                            .iter()
                            .rposition(|&st| st == InlineStyle::Selah)
                        {
                            emitter.local_styles.remove(pos);
                        }
                    } else if !is_self_closing || has_sid {
                        emitter.local_styles.push(InlineStyle::Selah);
                    }
                } else {
                    if !plain_out.is_empty() && !plain_out.ends_with(' ') {
                        plain_out.push(' ');
                    }
                    emitter.mark_word_gap();
                    if is_self_closing && !has_sid && !has_eid {
                        // Bare <l /> (NETtext line break)
                        verse_poetry_level = verse_poetry_level.max(1);
                        if seen_verse_text {
                            emitter.pending_subline_level = Some(2);
                        }
                    } else if is_closing || has_eid {
                        if let Some(pos) = emitter
                            .local_styles
                            .iter()
                            .rposition(|&st| st == InlineStyle::Selah)
                        {
                            emitter.local_styles.remove(pos);
                        }
                        emitter.state.current_l_level = 0;
                    } else {
                        let lvl = parse_l_level(attrs);
                        emitter.state.current_l_level = lvl;
                        if !seen_verse_text {
                            verse_poetry_level = lvl;
                        } else {
                            emitter.pending_subline_level = Some(lvl);
                        }
                    }
                }
            }
            "milestone" => {
                let ms_type = extract_xml_attr(attrs, "type")
                    .map(|t| t.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let ms_subtype = extract_xml_attr(attrs, "subType")
                    .map(|t| t.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let is_line = ms_type == "line";
                let is_poetry_start = ms_type == "x-poetry";
                let is_poetry_line = is_line && ms_subtype == "x-poetry";
                let is_nasb_break = is_line && matches!(ms_subtype.as_str(), "x-pm" | "x-a");
                // Only line/paragraph/poetry milestones separate words. Formatting markers such
                // as NASB's `“<milestone type="x-superiorComma"/>How` sit inside a word run.
                if is_line || ms_type == "x-p" || is_poetry_start {
                    if !plain_out.is_empty() && !plain_out.ends_with(' ') {
                        plain_out.push(' ');
                    }
                    emitter.mark_word_gap();
                }
                if is_poetry_start {
                    consecutive_line_milestones = 0;
                    verse_poetry_level = verse_poetry_level.max(1);
                    if seen_verse_text {
                        emitter.pending_subline_level = Some(1);
                    }
                } else if is_poetry_line {
                    consecutive_line_milestones = 0;
                    verse_poetry_level = verse_poetry_level.max(1);
                    if seen_verse_text {
                        emitter.pending_subline_level = Some(2);
                    }
                } else if is_nasb_break {
                    consecutive_line_milestones = 0;
                    if !seen_verse_text {
                        if emitter.state.had_poetry_in_chapter {
                            explicit_stanza_break_before_text = true;
                        }
                    } else if has_bare_l || emitter.state.in_lg || verse_poetry_level > 0 {
                        emitter.pending_subline_level = Some(1);
                        emitter.state.pending_stanza_break = true;
                    }
                } else if is_line && (has_bare_l || emitter.state.in_lg || verse_poetry_level > 0) {
                    consecutive_line_milestones = consecutive_line_milestones.saturating_add(1);
                    if seen_verse_text {
                        emitter.pending_subline_level = Some(1);
                        if consecutive_line_milestones >= 2 {
                            emitter.state.pending_stanza_break = true;
                        }
                    }
                }
            }
            "lb" | "p" => {
                if !plain_out.is_empty() && !plain_out.ends_with(' ') {
                    plain_out.push(' ');
                }
                emitter.mark_word_gap();
            }
            _ => {}
        }

        cursor = tag_end;
    }

    if cursor < s.len() {
        let decoded = decode_bible_xml_entities(&s[cursor..]);
        let no_brackets = strip_strongs_brackets_only(&decoded);
        emitter.emit_text_chunk(&no_brackets, &mut plain_out, &mut seen_verse_text);
    }

    if has_bare_l {
        verse_poetry_level = verse_poetry_level.max(1);
    }

    let had_prev_poetry = emitter.state.had_poetry_in_chapter;
    let stanza_break = if verse_poetry_level > 0 {
        let brk = had_prev_poetry && (explicit_stanza_break_before_text || prev_pending_stanza);
        emitter.state.had_poetry_in_chapter = true;
        brk
    } else {
        emitter.state.pending_stanza_break = false;
        false
    };

    let display_html = emitter.finish();
    let plain_text = plain_out.split_whitespace().collect::<Vec<&str>>().join(" ");

    ParsedSwordVerse {
        plain_text,
        display_html,
        poetry_level: verse_poetry_level,
        stanza_break,
        headings,
    }
}

/// Extracts pre-verse headings from raw SWORD markup and returns `(clean_verse_text, headings)`
/// where `clean_verse_text` has all `<note>` and `<title>` blocks stripped cleanly.
fn extract_raw_sword_verse_and_headings(
    raw: &str,
    chapter: u32,
    verse: u32,
) -> (String, Vec<(String, String)>) {
    let mut state = ChapterMarkupState::default();
    let parsed = parse_sword_verse_rich(raw, chapter, verse, &mut state);
    (parsed.plain_text, parsed.headings)
}

/// Removes note tags, section titles, markup, and extra whitespace from raw SWORD text.
#[allow(dead_code)]
fn clean_raw_sword_verse(raw: &str) -> String {
    extract_raw_sword_verse_and_headings(raw, 0, 0).0
}

pub fn clean_verse_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    let mut cleaned = String::with_capacity(out.len());
    let mut in_bracket = false;
    let chars: Vec<char> = out.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' && i + 1 < chars.len() && (chars[i + 1] == 'G' || chars[i + 1] == 'H') {
            in_bracket = true;
            i += 1;
            continue;
        }
        if in_bracket {
            if chars[i] == ']' {
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        cleaned.push(chars[i]);
        i += 1;
    }
    cleaned.split_whitespace().collect::<Vec<&str>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fts5_supported() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE verses (book TEXT, chapter INT, verse INT, text TEXT, book_order INT);
             INSERT INTO verses (rowid, book, chapter, verse, text, book_order) VALUES (1, 'Genesis', 1, 1, 'In the beginning God created', 1);
             CREATE VIRTUAL TABLE verses_fts USING fts5(text, content='verses', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2');
             INSERT INTO verses_fts(verses_fts) VALUES('rebuild');
             CREATE VIRTUAL TABLE verses_vocab USING fts5vocab(verses_fts, 'row');"
        ).unwrap();

        let mut stmt = conn.prepare(
            "SELECT v.rowid, v.book_order, v.chapter, v.verse, verses_fts.rank
             FROM verses_fts
             JOIN verses v ON v.rowid = verses_fts.rowid
             WHERE verses_fts MATCH '\"beginning\"'"
        ).unwrap();
        let rows: Vec<(i64, f64)> = stmt.query_map([], |row| Ok((row.get(0)?, row.get(4)?))).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 1);

        let mut vocab_stmt = conn.prepare("SELECT term FROM verses_vocab WHERE term = 'beginning'").unwrap();
        let vocab: Vec<String> = vocab_stmt.query_map([], |row| row.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(vocab.len(), 1);
    }

    #[test]
    fn test_bible_db_full_text_search_fool() {
        let _ = BibleDb::init_kjv_db();
        let _ = BibleDb::ensure_search_index("KJV", &[]);
        // 1. Search 'fool' across all books
        let all_fools = crate::backend::search::run_search("KJV", "fool", None);
        assert!(all_fools.total() >= 50, "Should find numerous occurrences of 'fool'");

        // 2. Search 'fool' in Proverbs
        let proverbs_fools = crate::backend::search::run_search("KJV", "fool", Some("Proverbs"));
        assert!(proverbs_fools.total() > 0, "Proverbs must contain 'fool' verses");
        for res in proverbs_fools.fetch_page(0, proverbs_fools.total()) {
            assert_eq!(res.book, "Proverbs");
        }

        // 3. Search 'fool' in Psalms
        let psalms_fools = crate::backend::search::run_search("KJV", "fool", Some("Psalms"));
        assert!(psalms_fools.total() > 0, "Psalms must contain 'fool'");
        assert!(
            psalms_fools
                .fetch_page(0, psalms_fools.total())
                .iter()
                .any(|r| r.book == "Psalms" && r.chapter == 14 && r.verse == 1),
            "Psalm 14:1 ('The fool hath said in his heart...') must be in results"
        );
    }

    #[test]
    fn test_bible_db_search_jesus_in_luke() {
        let _ = BibleDb::init_kjv_db();
        let _ = BibleDb::ensure_search_index("KJV", &[]);
        let results = crate::backend::search::run_search("KJV", "Jesus", Some("Luke"));
        assert!(results.total() > 0, "Must find Jesus in Luke");
        let rows = results.fetch_page(0, results.total());
        let mut found_exact_jesus = 0;
        for res in &rows {
            assert_eq!(res.book, "Luke");
            if res.tier <= crate::backend::search::Tier::AllWords {
                assert!(res.text.to_lowercase().contains("jesus"));
                found_exact_jesus += 1;
            }
        }
        assert!(found_exact_jesus > 0, "Must find exact matches for Jesus in Luke");
        // Luke 1:31 check
        assert!(rows.iter().any(|r| r.chapter == 1 && r.verse == 31));
    }

    #[test]
    fn test_bible_db_get_chapter_verses() {
        let db = BibleDb::for_module("KJV").expect("Failed to open KJV BibleDb");
        let gen1 = db.get_chapter_verses("Genesis", 1);
        assert_eq!(gen1.len(), 31, "Genesis 1 must have 31 verses");
        assert!(gen1[0].1.contains("In the beginning God created the heaven and the earth"));

        let john1 = db.get_chapter_verses("John", 1);
        assert_eq!(john1.len(), 51, "John 1 must have 51 verses");
        assert!(john1[0].1.contains("In the beginning was the Word"));
    }

    #[test]
    fn test_search_scoped_to_active_bible_only() {
        let _ = BibleDb::init_kjv_db();
        let _ = BibleDb::ensure_search_index("KJV", &[]);
        assert!(BibleDb::is_module_ready("KJV"));

        // KJV has "maketh me to lie down" in Psalms 23:2
        let kjv_res = crate::backend::search::run_search("KJV", "maketh me to lie down", Some("Psalms"));
        assert!(kjv_res.total() > 0, "KJV must contain 'maketh me to lie down'");

        // If another module isn't indexed, search returns 0 results
        let fake_res = crate::backend::search::run_search("NONEXISTENT_BIBLE", "maketh me to lie down", Some("Psalms"));
        assert_eq!(fake_res.total(), 0);
    }

    #[test]
    fn test_search_justice_no_duplicate_repeated_mock_verses() {
        let _ = BibleDb::init_kjv_db();
        let _ = BibleDb::ensure_search_index("KJV", &[]);

        let res = crate::backend::search::run_search("KJV", "justice", None);
        assert!(res.total() > 0 && res.total() < 100, "Real search for 'justice' in KJV should return ~29 verses, got {}", res.total());

        let items = res.fetch_page(0, res.total());
        let mut distinct_texts = std::collections::HashSet::new();
        for item in &items {
            distinct_texts.insert(item.text.clone());
        }
        assert!(distinct_texts.len() > 10, "Verses must be distinct real verses, not repeating mock text");
    }

    #[test]
    fn test_sword_ztext_nettext_indexing_and_search() {
        let sword_dir = glib::user_data_dir().join("sword");
        if sword_dir.join("mods.d/nettext.conf").exists() {
            let res = BibleDb::ensure_search_index("NETtext", &[sword_dir]);
            assert!(res.is_ok(), "NETtext indexing must succeed: {:?}", res);

            let s_res = crate::backend::search::run_search("NETtext", "justice", None);
            assert!(s_res.total() > 50 && s_res.total() < 300, "Real search for justice in NETtext should return ~150-200 verses, got {}", s_res.total());

            let db = BibleDb::for_module("NETtext").expect("NETtext BibleDb must open");
            let gen2 = db.get_chapter_verses("Genesis", 2);
            assert!(!gen2.is_empty(), "Genesis 2 must not be empty");
            assert!(
                gen2[1].1.to_lowercase().contains("seventh day") || gen2[1].1.to_lowercase().contains("rested"),
                "Genesis 2:2 in NETtext must be real scripture, got: {}",
                gen2[1].1
            );

            let matt2_headings = db.get_chapter_headings("Matthew", 2);
            assert!(
                matt2_headings
                    .iter()
                    .any(|h| h.verse == 13 && h.kind == "section" && h.text == "The Escape to Egypt"),
                "NETtext Matthew 2 must include 'The Escape to Egypt' before verse 13, got: {:?}",
                matt2_headings
            );
            let matt2_verses = db.get_chapter_verses("Matthew", 2);
            let matt2_v13 = matt2_verses
                .iter()
                .find(|(v, _)| *v == 13)
                .map(|(_, t)| t.as_str())
                .unwrap_or("");
            assert!(
                !matt2_v13.contains("The Escape to Egypt"),
                "NETtext Matthew 2:13 verse text must NOT contain heading, got: {}",
                matt2_v13
            );
        }
    }

    #[test]
    fn test_sword_ztext_nasb_indexing_and_books() {
        let sword_dir = glib::user_data_dir().join("sword");
        if sword_dir.join("mods.d/nasb.conf").exists() {
            let res = BibleDb::ensure_search_index("NASB", std::slice::from_ref(&sword_dir));
            assert!(res.is_ok(), "NASB indexing must succeed: {:?}", res);

            assert!(BibleDb::is_module_ready("NASB"));
            assert!(BibleDb::module_contains_book("NASB", "Genesis"));
            assert!(BibleDb::module_contains_book("NASB", "John"));
            assert!(BibleDb::module_contains_book("NASB", "Revelation"));

            let books = BibleDb::get_books_for_module("NASB");
            assert_eq!(books.len(), 66, "NASB must contain all 66 canonical books");

            let db = BibleDb::for_module("NASB").expect("NASB BibleDb must open");
            let gen1 = db.get_chapter_verses("Genesis", 1);
            assert!(!gen1.is_empty(), "Genesis 1 in NASB must not be empty");
            assert!(
                gen1[0].1.contains("In the beginning God created"),
                "Genesis 1:1 in NASB must be real scripture, got: {}",
                gen1[0].1
            );
            let gen1_disp = db.get_chapter_display_verses("Genesis", 1);
            assert_eq!(gen1_disp[0].poetry_level, 0, "Genesis 1:1 must remain prose");

            for ch in [1u32, 23u32] {
                let disp = db.get_chapter_display_verses("Psalms", ch);
                let plain = db.get_chapter_verses("Psalms", ch);
                assert_eq!(disp.len(), plain.len());
                for (dv, (pv_num, p_text)) in disp.iter().zip(plain.iter()) {
                    assert_eq!(dv.verse, *pv_num);
                    assert_eq!(dv.poetry_level, 1, "NASB Psalm {ch}:{} must be poetic", dv.verse);
                    assert_eq!(
                        display_words(&dv.html),
                        *p_text,
                        "NASB Psalm {ch}:{} display words must match plain text",
                        dv.verse
                    );
                }
            }

            let ps1 = db.get_chapter_display_verses("Psalms", 1);
            assert_eq!(ps1.len(), 6);
            assert!(!ps1[0].stanza_break);
            assert!(!ps1[1].stanza_break);
            assert!(!ps1[2].stanza_break);
            assert!(ps1[3].stanza_break, "NASB Psalm 1:4 must start a new stanza after x-PM");
            assert!(!ps1[4].stanza_break);
            assert!(!ps1[5].stanza_break);
            for v in &ps1[0..4] {
                assert!(v.html.contains("poetry-subline-level-2"));
            }
        }

        if sword_dir.join("mods.d/nasb1995.conf").exists() {
            let res = BibleDb::ensure_search_index("NASB1995", std::slice::from_ref(&sword_dir));
            assert!(res.is_ok(), "NASB1995 indexing must succeed: {:?}", res);
            let db = BibleDb::for_module("NASB1995").expect("NASB1995 BibleDb must open");
            let ps1 = db.get_chapter_display_verses("Psalms", 1);
            assert_eq!(ps1.len(), 6);
            assert!(ps1.iter().all(|v| v.poetry_level == 1));
            assert!(ps1[3].stanza_break, "NASB1995 Psalm 1:4 must start a new stanza");
            let gen1 = db.get_chapter_display_verses("Genesis", 1);
            assert_eq!(gen1[0].poetry_level, 0, "NASB1995 Genesis 1:1 must remain prose");
        }
    }

    #[test]
    fn test_find_sword_module_data_latin1_conf_and_case_fallback() {
        let tmp = std::env::temp_dir().join(format!("spatha_find_mod_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let modsd = tmp.join("mods.d");
        let actual_data_dir = tmp.join("modules/comments/zcom/NETnotesfree");
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&actual_data_dir).unwrap();

        // Include raw Latin-1 0xA9 (copyright symbol) and lowercase DataPath vs mixed-case dir
        let mut conf_bytes = Vec::new();
        conf_bytes.extend_from_slice(
            b"[NETnotesfree]\n\
              DataPath=./modules/comments/zcom/netnotesfree/\n\
              ModDrv=zCom\n\
              SourceType=ThML\n\
              Copyright=Copyright ",
        );
        conf_bytes.push(0xA9);
        conf_bytes.extend_from_slice(b" 1996-2006 Biblical Studies Press\n");
        fs::write(modsd.join("netnotesfree.conf"), &conf_bytes).unwrap();

        let found = find_sword_module_data("NETnotesfree", std::slice::from_ref(&tmp))
            .expect("Must resolve module even with Latin-1 bytes and mismatched directory casing");
        assert_eq!(found.driver, "zCom");
        assert_eq!(found.source_type, "ThML");
        assert_eq!(found.data_dir, actual_data_dir);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_encrypted_ztext_bible_indexing_and_verification() {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        let temp = std::env::temp_dir().join(format!(
            "spatha-enc-ztext-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = fs::remove_dir_all(&temp);
        let mod_name = format!("EncZText_{}", std::process::id());
        let modsd = temp.join("mods.d");
        let data_dir = temp.join("modules/texts/ztext").join(mod_name.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let real_key = "1234-efGH-9012";
        let personalized_key = SWCipher::personalize(&format!("ABCD-{}", real_key), true);

        // Build OT block containing Genesis 1:1 at slot 4 (0=mod,1=test,2=book,3=chap,4=Gen 1:1)
        let verse_text = "In the beginning God created the heavens and the earth.";
        let raw_block = verse_text.as_bytes();
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw_block).unwrap();
        let compressed = enc.finish().unwrap();
        let cipher = SWCipher::new(real_key);
        let encrypted_block = cipher.encrypt_block(&compressed);

        let mut bzs = Vec::with_capacity(12);
        bzs.extend_from_slice(&0u32.to_le_bytes());
        bzs.extend_from_slice(&(encrypted_block.len() as u32).to_le_bytes());
        bzs.extend_from_slice(&(raw_block.len() as u32).to_le_bytes());

        let mut bzv = vec![0u8; 5 * 10];
        bzv[4 * 10..4 * 10 + 4].copy_from_slice(&0u32.to_le_bytes());
        bzv[4 * 10 + 4..4 * 10 + 8].copy_from_slice(&0u32.to_le_bytes());
        bzv[4 * 10 + 8..4 * 10 + 10].copy_from_slice(&(raw_block.len() as u16).to_le_bytes());

        fs::write(data_dir.join("ot.bzs"), &bzs).unwrap();
        fs::write(data_dir.join("ot.bzv"), &bzv).unwrap();
        fs::write(data_dir.join("ot.bzz"), &encrypted_block).unwrap();

        // 1. Locked conf -> indexing fails, no DB created
        let conf_path = modsd.join(format!("{}.conf", mod_name.to_ascii_lowercase()));
        let locked_conf = format!(
            "[{}]\nDataPath=./modules/texts/ztext/{}/\nModDrv=zText\nEncoding=UTF-8\nCipherKey=\nLang=en\n",
            mod_name,
            mod_name.to_ascii_lowercase()
        );
        fs::write(&conf_path, &locked_conf).unwrap();
        let _ = fs::remove_file(BibleDb::db_path_for_module(&mod_name));
        assert!(BibleDb::index_module(&mod_name, std::slice::from_ref(&temp)).is_err());
        assert!(!BibleDb::db_path_for_module(&mod_name).exists());

        let md = find_sword_module_data(&mod_name, std::slice::from_ref(&temp)).unwrap();
        assert!(crate::backend::cipher::verify_module_cipher_key(&md, "WrongKey").is_err());
        assert!(crate::backend::cipher::verify_module_cipher_key(&md, real_key).is_ok());
        assert!(crate::backend::cipher::verify_module_cipher_key(&md, &personalized_key).is_ok());

        // 2. Wrong key in .conf -> indexing fails explicitly without creating empty DB
        let wrong_conf = locked_conf.replace("CipherKey=", "CipherKey=WrongKey");
        fs::write(&conf_path, &wrong_conf).unwrap();
        assert!(BibleDb::index_module(&mod_name, std::slice::from_ref(&temp)).is_err());
        assert!(!BibleDb::db_path_for_module(&mod_name).exists());

        // 3. Valid personalized key -> indexing succeeds and yields exact Genesis 1:1 verse
        let good_conf = locked_conf.replace("CipherKey=", &format!("CipherKey={}", personalized_key));
        fs::write(&conf_path, &good_conf).unwrap();
        BibleDb::reindex_module(&mod_name, std::slice::from_ref(&temp))
            .expect("Personalized key must decrypt and index");

        let db = BibleDb::for_module(&mod_name).expect("open encrypted BibleDb");
        let gen1 = db.get_chapter_verses("Genesis", 1);
        assert_eq!(gen1.len(), 1);
        assert_eq!(gen1[0], (1, verse_text.to_string()));

        let _ = fs::remove_file(BibleDb::db_path_for_module(&mod_name));
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_encrypted_rawtext_bible_indexing_and_verification() {
        let temp = std::env::temp_dir().join(format!(
            "spatha-enc-rawtext-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = fs::remove_dir_all(&temp);
        let mod_name = format!("EncRawText_{}", std::process::id());
        let modsd = temp.join("mods.d");
        let data_dir = temp.join("modules/texts/rawtext").join(mod_name.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let key = "RawBibleSecret99";
        let verse_text = "In the beginning was the Word, and the Word was with God.";
        let cipher = SWCipher::new(key);
        let encrypted_verse = cipher.encrypt_block(verse_text.as_bytes());

        // NT slot 4 = Matthew 1:1
        let mut vss = vec![0u8; 5 * 6];
        vss[4 * 6..4 * 6 + 4].copy_from_slice(&0u32.to_le_bytes());
        vss[4 * 6 + 4..4 * 6 + 6].copy_from_slice(&(encrypted_verse.len() as u16).to_le_bytes());
        fs::write(data_dir.join("nt"), &encrypted_verse).unwrap();
        fs::write(data_dir.join("nt.vss"), &vss).unwrap();

        let conf_path = modsd.join(format!("{}.conf", mod_name.to_ascii_lowercase()));
        let locked_conf = format!(
            "[{}]\nDataPath=./modules/texts/rawtext/{}/\nModDrv=RawText\nEncoding=UTF-8\nCipherKey=\nLang=en\n",
            mod_name,
            mod_name.to_ascii_lowercase()
        );
        fs::write(&conf_path, &locked_conf).unwrap();

        let md = find_sword_module_data(&mod_name, std::slice::from_ref(&temp)).unwrap();
        assert!(crate::backend::cipher::verify_module_cipher_key(&md, "BadRawKey").is_err());
        assert!(crate::backend::cipher::verify_module_cipher_key(&md, key).is_ok());

        let good_conf = locked_conf.replace("CipherKey=", &format!("CipherKey={}", key));
        fs::write(&conf_path, &good_conf).unwrap();
        let _ = fs::remove_file(BibleDb::db_path_for_module(&mod_name));
        BibleDb::reindex_module(&mod_name, std::slice::from_ref(&temp)).expect("RawText decrypts");

        let db = BibleDb::for_module(&mod_name).expect("open encrypted RawText BibleDb");
        let matt1 = db.get_chapter_verses("Matthew", 1);
        assert_eq!(matt1.len(), 1);
        assert_eq!(matt1[0], (1, verse_text.to_string()));

        let _ = fs::remove_file(BibleDb::db_path_for_module(&mod_name));
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_nrsva_versification_and_automatic_v2_reindex() {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        fn slot_index(chapters: &[ChapterSpec], book: &str, ch: u32, verse: u32) -> usize {
            let mut idx = 2usize;
            let mut cur_book = "";
            for spec in chapters {
                if cur_book != spec.book_name {
                    cur_book = spec.book_name;
                    idx += 1;
                }
                idx += 1;
                for v in 1..=spec.verse_count {
                    if spec.book_name == book && spec.chapter == ch && v == verse {
                        return idx;
                    }
                    idx += 1;
                }
            }
            panic!("Slot not found for {} {}:{}", book, ch, verse);
        }

        fn write_ztext_testament(
            dir: &Path,
            prefix: &str,
            total_entries: usize,
            chapters: &[ChapterSpec],
            entries: &[(&str, u32, u32, &str)],
        ) {
            let mut block_raw = Vec::new();
            let mut bzv = vec![0u8; total_entries * 10];
            for &(book, ch, verse, text) in entries {
                let slot = slot_index(chapters, book, ch, verse);
                let off = block_raw.len() as u32;
                let bytes = text.as_bytes();
                block_raw.extend_from_slice(bytes);
                let base = slot * 10;
                bzv[base..base + 4].copy_from_slice(&0u32.to_le_bytes());
                bzv[base + 4..base + 8].copy_from_slice(&off.to_le_bytes());
                bzv[base + 8..base + 10].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
            }
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&block_raw).unwrap();
            let compressed = enc.finish().unwrap();

            let mut bzs = Vec::with_capacity(12);
            bzs.extend_from_slice(&0u32.to_le_bytes());
            bzs.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            bzs.extend_from_slice(&(block_raw.len() as u32).to_le_bytes());

            fs::write(dir.join(format!("{}.bzs", prefix)), &bzs).unwrap();
            fs::write(dir.join(format!("{}.bzv", prefix)), &bzv).unwrap();
            fs::write(dir.join(format!("{}.bzz", prefix)), &compressed).unwrap();
        }

        let temp = std::env::temp_dir().join(format!(
            "spatha-nrsva-reindex-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mod_name = format!("SynthNRSVA_{}", std::process::id());
        struct Cleanup {
            temp: PathBuf,
            mod_name: String,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                BibleDb::invalidate_cache(&self.mod_name);
                let _ = fs::remove_file(BibleDb::db_path_for_module(&self.mod_name));
                let _ = fs::remove_dir_all(&self.temp);
            }
        }
        let _guard = Cleanup {
            temp: temp.clone(),
            mod_name: mod_name.clone(),
        };

        let _ = fs::remove_dir_all(&temp);
        let modsd = temp.join("mods.d");
        let data_dir = temp
            .join("modules/texts/ztext")
            .join(mod_name.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let ot_chapters = Versification::NRSVA.ot_chapters();
        let nt_chapters = Versification::NRSVA.nt_chapters();
        write_ztext_testament(
            &data_dir,
            "ot",
            Versification::NRSVA.ot_entry_count(),
            &ot_chapters,
            &[
                ("Genesis", 1, 1, "Gen 1:1 synthetic"),
                ("Tobit", 1, 1, "Tobit 1:1 synthetic"),
                ("Prayer of Manasses", 1, 15, "PrMan 1:15 synthetic"),
                ("2 Esdras", 1, 1, "2Esd 1:1 synthetic"),
            ],
        );
        write_ztext_testament(
            &data_dir,
            "nt",
            Versification::NRSVA.nt_entry_count(),
            &nt_chapters,
            &[
                ("Jude", 1, 1, "Jude 1:1 synthetic"),
                ("Revelation", 13, 1, "Rev 13:1 synthetic"),
                ("Revelation", 22, 21, "Rev 22:21 synthetic"),
            ],
        );

        let conf = format!(
            "[{}]\nDataPath=./modules/texts/ztext/{}/\nModDrv=zText\nEncoding=UTF-8\nVersification=NRSVA\nLang=en\n",
            mod_name,
            mod_name.to_ascii_lowercase()
        );
        fs::write(
            modsd.join(format!("{}.conf", mod_name.to_ascii_lowercase())),
            conf,
        )
        .unwrap();

        // Seed a stale user_version = 2 DB simulating an already-downloaded Bible cached before v3
        let db_path = BibleDb::db_path_for_module(&mod_name);
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let _ = fs::remove_file(&db_path);
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE verses (
                     book TEXT NOT NULL,
                     chapter INTEGER NOT NULL,
                     verse INTEGER NOT NULL,
                     text TEXT NOT NULL,
                     book_order INTEGER NOT NULL
                 );
                 INSERT INTO verses VALUES ('Genesis', 1, 1, 'stale v2 verse', 0);
                 CREATE VIRTUAL TABLE verses_fts USING fts5(text, content='verses', content_rowid='rowid');
                 INSERT INTO verses_fts(verses_fts) VALUES('rebuild');
                 CREATE VIRTUAL TABLE verses_vocab USING fts5vocab(verses_fts, 'row');
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }

        assert!(
            !BibleDb::is_module_ready(&mod_name),
            "Stale v2 DB must trigger automatic re-indexing"
        );

        BibleDb::ensure_search_index(&mod_name, std::slice::from_ref(&temp))
            .expect("ensure_search_index must automatically re-index v2 DB");
        assert!(BibleDb::is_module_ready(&mod_name));

        {
            let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let ver: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(ver, BIBLE_DB_USER_VERSION);
        }

        let books = BibleDb::get_books_for_module(&mod_name);
        let book_names: Vec<&str> = books.iter().map(|b| b.name).collect();
        for expected in ["Genesis", "Tobit", "Prayer of Manasses", "2 Esdras", "Jude", "Revelation"] {
            assert!(
                book_names.contains(&expected),
                "Expected '{}' in re-indexed books: {:?}",
                expected,
                book_names
            );
        }

        assert_eq!(
            BibleDb::get_chapter_verse_count_for_module(&mod_name, "Prayer of Manasses", 1),
            15
        );

        let db = BibleDb::for_module(&mod_name).expect("Re-indexed BibleDb must open");
        assert_eq!(
            db.get_chapter_verses("Tobit", 1),
            vec![(1, "Tobit 1:1 synthetic".to_string())]
        );
        assert_eq!(
            db.get_chapter_verses("Prayer of Manasses", 1),
            vec![(15, "PrMan 1:15 synthetic".to_string())]
        );
        assert_eq!(
            db.get_chapter_verses("2 Esdras", 1),
            vec![(1, "2Esd 1:1 synthetic".to_string())]
        );
        assert_eq!(
            db.get_chapter_verses("Jude", 1),
            vec![(1, "Jude 1:1 synthetic".to_string())]
        );
        assert_eq!(
            db.get_chapter_verses("Revelation", 13),
            vec![(1, "Rev 13:1 synthetic".to_string())]
        );
        assert_eq!(
            db.get_chapter_verses("Revelation", 22),
            vec![(21, "Rev 22:21 synthetic".to_string())]
        );
    }

    #[test]
    fn test_sword_ztext_engrv1895eb_nrsva_apocrypha_and_nt_alignment() {
        let sword_dir = glib::user_data_dir().join("sword");
        if sword_dir.join("mods.d/engRV1895eb.conf").exists() {
            BibleDb::ensure_search_index("engRV1895eb", &[sword_dir])
                .expect("engRV1895eb indexing must succeed");
            assert!(BibleDb::is_module_ready("engRV1895eb"));

            let books = BibleDb::get_books_for_module("engRV1895eb");
            assert_eq!(
                books.len(),
                79,
                "engRV1895eb should contain 39 OT + 13 Apocrypha + 27 NT = 79 books"
            );

            let names: Vec<&str> = books.iter().map(|b| b.name).collect();
            for apo in [
                "Tobit",
                "Judith",
                "Wisdom",
                "Sirach",
                "Baruch",
                "Prayer of Azariah",
                "Susanna",
                "Bel and the Dragon",
                "1 Maccabees",
                "2 Maccabees",
                "1 Esdras",
                "Prayer of Manasses",
                "2 Esdras",
            ] {
                assert!(names.contains(&apo), "Missing Apocrypha book '{}'", apo);
            }

            assert_eq!(
                BibleDb::get_chapter_verse_count_for_module("engRV1895eb", "Prayer of Manasses", 1),
                15
            );

            let db = BibleDb::for_module("engRV1895eb").expect("open engRV1895eb BibleDb");
            let tob1 = db.get_chapter_verses("Tobit", 1);
            assert!(
                tob1.iter().any(|(v, t)| *v == 1 && t.contains("Tobit")),
                "Tobit 1:1 should be present, got {:?}",
                tob1.first()
            );

            let bar6 = db.get_chapter_verses("Baruch", 6);
            assert!(
                bar6.iter().any(|(v, t)| *v == 1 && t.contains("epistle")),
                "Baruch 6:1 (Epistle of Jeremy) should be present, got {:?}",
                bar6.first()
            );

            let prman = db.get_chapter_verses("Prayer of Manasses", 1);
            assert_eq!(prman.len(), 15);
            assert_eq!(prman.last().unwrap().0, 15);

            let jude1 = db.get_chapter_verses("Jude", 1);
            assert!(
                jude1.iter().any(|(v, t)| *v == 1 && t.contains("Judas")),
                "Jude 1:1 must be properly aligned, got {:?}",
                jude1.first()
            );

            let rev1 = db.get_chapter_verses("Revelation", 1);
            assert!(
                rev1.iter().any(|(v, t)| *v == 1 && t.contains("Revelation of Jesus Christ")),
                "Revelation 1:1 must be properly aligned, got {:?}",
                rev1.first()
            );

            let rev13 = db.get_chapter_verses("Revelation", 13);
            assert!(
                rev13.iter().any(|(v, t)| *v == 1 && t.contains("sand of the sea")),
                "Revelation 13:1 must be properly aligned, got {:?}",
                rev13.first()
            );

            let rev22 = db.get_chapter_verses("Revelation", 22);
            assert!(
                rev22.iter().any(|(v, t)| *v == 21 && t.contains("grace of the Lord Jesus")),
                "Revelation 22:21 must be properly aligned, got {:?}",
                rev22.last()
            );
        }
    }

    #[test]
    fn test_sword_ztext_arbnav2012eb_nrsv_nt_alignment() {
        let sword_dir = glib::user_data_dir().join("sword");
        if sword_dir.join("mods.d/arbnav2012eb.conf").exists() {
            BibleDb::ensure_search_index("arbnav2012eb", &[sword_dir])
                .expect("arbnav2012eb indexing must succeed");
            assert!(BibleDb::is_module_ready("arbnav2012eb"));

            let db = BibleDb::for_module("arbnav2012eb").expect("open arbnav2012eb BibleDb");
            assert!(
                db.get_chapter_verses("Jude", 1).iter().any(|(v, _)| *v == 1),
                "arbnav2012eb Jude 1:1 must not be missing"
            );
            assert!(
                db.get_chapter_verses("Revelation", 1).iter().any(|(v, _)| *v == 1),
                "arbnav2012eb Revelation 1:1 must not be missing"
            );
            assert!(
                db.get_chapter_verses("Revelation", 13).iter().any(|(v, _)| *v == 1),
                "arbnav2012eb Revelation 13:1 must not be missing"
            );
        }
    }

    #[test]
    fn test_extract_preverse_headings_and_strip_from_verse_text() {
        // 1. NETtext-style preverse section heading
        let net_raw = "<title subtype=\"x-preverse\" type=\"section\">The Escape to Egypt</title>After they had gone, an<note osisRef=\"Matt.2.13\" n=\"20\">20</note> angel appeared.";
        let (v_text, heads) = extract_raw_sword_verse_and_headings(net_raw, 2, 13);
        assert_eq!(v_text, "After they had gone, an angel appeared.");
        assert_eq!(
            heads,
            vec![("section".to_string(), "The Escape to Egypt".to_string())]
        );

        // 2. Stacked titles with nested <hi> and <note> (Lam 1:1 style)
        let lam_raw = "<title subtype=\"x-preverse\" type=\"section\"><hi type=\"bold\">א</hi> (<hi type=\"italic\">Alef</hi>)<note osisRef=\"Lam.1.1\" n=\"1\">1</note> </title><title>The Prophet Speaks:</title>How lonely sits the city!";
        let (v_text, heads) = extract_raw_sword_verse_and_headings(lam_raw, 1, 1);
        assert_eq!(v_text, "How lonely sits the city!");
        assert_eq!(
            heads,
            vec![
                ("section".to_string(), "א (Alef)".to_string()),
                ("section".to_string(), "The Prophet Speaks:".to_string()),
            ]
        );

        // 3. arbnav2012eb-style x-preverse milestone wrapping <title canonical="false" type="sub">
        let arb_raw = "<div type=\"x-milestone\" subType=\"x-preverse\" sID=\"pv1\"/><div sID=\"g1\" type=\"section\"/><title canonical=\"false\" type=\"sub\">The Flight to Egypt </title><div sID=\"g2\" type=\"x-p\"/><div type=\"x-milestone\" subType=\"x-preverse\" eID=\"pv1\"/>When they had departed.";
        let (v_text, heads) = extract_raw_sword_verse_and_headings(arb_raw, 2, 13);
        assert_eq!(v_text, "When they had departed.");
        assert_eq!(
            heads,
            vec![("section".to_string(), "The Flight to Egypt".to_string())]
        );

        // 4. Psalm superscription and acrostic titles
        let ps_raw = "<title canonical=\"true\" type=\"psalm\">A Psalm of David.</title>The LORD is my shepherd.";
        let (v_text, heads) = extract_raw_sword_verse_and_headings(ps_raw, 23, 1);
        assert_eq!(v_text, "The LORD is my shepherd.");
        assert_eq!(
            heads,
            vec![("psalm".to_string(), "A Psalm of David.".to_string())]
        );

        let acr_raw = "<title canonical=\"true\" type=\"acrostic\">א ALEPH.</title>Blessed are the undefiled.";
        let (v_text, heads) = extract_raw_sword_verse_and_headings(acr_raw, 119, 1);
        assert_eq!(v_text, "Blessed are the undefiled.");
        assert_eq!(
            heads,
            vec![("acrostic".to_string(), "א ALEPH.".to_string())]
        );

        // 5. Ignored titles: main, chapter, redundant bare "Psalm 3", and trailing post-verse title
        let ignored_raw = "<title type=\"main\">BOOK ONE</title><title type=\"chapter\">CHAPTER 3.</title><title subtype=\"x-preverse\" type=\"section\">Psalm 3 </title>Lord, how many are my foes!<title>New Testament</title>";
        let (v_text, heads) = extract_raw_sword_verse_and_headings(ignored_raw, 3, 1);
        assert_eq!(v_text, "Lord, how many are my foes!");
        assert!(heads.is_empty(), "Expected no headings, got {:?}", heads);
    }

    #[test]
    fn test_ztext_headings_indexing_render_copy_and_votd_isolation() {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        let temp = std::env::temp_dir().join(format!(
            "spatha-headings-iso-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mod_name = format!("SynthHeadings_{}", std::process::id());
        struct Cleanup {
            temp: PathBuf,
            mod_name: String,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                BibleDb::invalidate_cache(&self.mod_name);
                let _ = fs::remove_file(BibleDb::db_path_for_module(&self.mod_name));
                let _ = fs::remove_dir_all(&self.temp);
            }
        }
        let _guard = Cleanup {
            temp: temp.clone(),
            mod_name: mod_name.clone(),
        };

        let _ = fs::remove_dir_all(&temp);
        let modsd = temp.join("mods.d");
        let data_dir = temp
            .join("modules/texts/ztext")
            .join(mod_name.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let nt_chapters = Versification::KJV.nt_chapters();
        let mut slot_idx = 2usize;
        let mut cur_book = "";
        let mut matt2_slots = HashMap::new();
        for spec in &nt_chapters {
            if cur_book != spec.book_name {
                cur_book = spec.book_name;
                slot_idx += 1;
            }
            slot_idx += 1;
            for v in 1..=spec.verse_count {
                if spec.book_name == "Matthew" && spec.chapter == 2 {
                    matt2_slots.insert(v, slot_idx);
                }
                slot_idx += 1;
            }
        }

        let mut block_raw = Vec::new();
        let mut bzv = vec![0u8; Versification::KJV.nt_entry_count() * 10];
        for v in 1..=23u32 {
            let text = match v {
                1 => "<title subtype=\"x-preverse\" type=\"section\">The Visit of the Wise Men</title>After Jesus was born in Bethlehem.".to_string(),
                13 => "<title subtype=\"x-preverse\" type=\"section\">The Escape to Egypt</title>After they had gone, an angel appeared to Joseph.".to_string(),
                19 => "<title subtype=\"x-preverse\" type=\"section\">The Return to Nazareth</title>After Herod had died, an angel appeared in Egypt.".to_string(),
                _ => format!("Matthew two verse {} text.", v),
            };
            let s = matt2_slots[&v];
            let off = block_raw.len() as u32;
            let bytes = text.as_bytes();
            block_raw.extend_from_slice(bytes);
            let base = s * 10;
            bzv[base..base + 4].copy_from_slice(&0u32.to_le_bytes());
            bzv[base + 4..base + 8].copy_from_slice(&off.to_le_bytes());
            bzv[base + 8..base + 10].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
        }

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&block_raw).unwrap();
        let compressed = enc.finish().unwrap();

        let mut bzs = Vec::with_capacity(12);
        bzs.extend_from_slice(&0u32.to_le_bytes());
        bzs.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        bzs.extend_from_slice(&(block_raw.len() as u32).to_le_bytes());

        fs::write(data_dir.join("nt.bzs"), &bzs).unwrap();
        fs::write(data_dir.join("nt.bzv"), &bzv).unwrap();
        fs::write(data_dir.join("nt.bzz"), &compressed).unwrap();

        let conf = format!(
            "[{}]\nDataPath=./modules/texts/ztext/{}/\nModDrv=zText\nSourceType=OSIS\nEncoding=UTF-8\nVersification=KJV\nLang=en\n",
            mod_name,
            mod_name.to_ascii_lowercase()
        );
        fs::write(
            modsd.join(format!("{}.conf", mod_name.to_ascii_lowercase())),
            conf,
        )
        .unwrap();

        BibleDb::index_module(&mod_name, std::slice::from_ref(&temp))
            .expect("index synthetic zText with headings");

        let db = BibleDb::for_module(&mod_name).expect("open synthetic BibleDb");
        let headings = db.get_chapter_headings("Matthew", 2);
        assert_eq!(
            headings,
            vec![
                SectionHeading {
                    verse: 1,
                    kind: "section".to_string(),
                    text: "The Visit of the Wise Men".to_string(),
                },
                SectionHeading {
                    verse: 13,
                    kind: "section".to_string(),
                    text: "The Escape to Egypt".to_string(),
                },
                SectionHeading {
                    verse: 19,
                    kind: "section".to_string(),
                    text: "The Return to Nazareth".to_string(),
                },
            ]
        );

        let verses = db.get_chapter_verses("Matthew", 2);
        let v13 = verses.iter().find(|(v, _)| *v == 13).unwrap().1.as_str();
        assert_eq!(v13, "After they had gone, an angel appeared to Joseph.");

        // Reader rendering: headings appear outside <span class="verse"> and break paragraphs cleanly
        let mgr = crate::backend::sword::SwordManager::isolated_for_test(temp.clone());
        let vk = crate::backend::verse_key::VerseKey::new("Matthew", 2, 13);
        let rendered = mgr.get_rendered_passage(&mod_name, &vk);
        assert!(rendered.contains("<h3 class=\"section-heading\">The Visit of the Wise Men</h3>\n<p class=\"passage-paragraph\">\n<span class=\"verse\" id=\"v1\""));
        assert!(rendered.contains("<h3 class=\"section-heading\">The Escape to Egypt</h3>\n<p class=\"passage-paragraph\">\n<span class=\"verse\" id=\"v13\""));
        assert!(rendered.contains("<h3 class=\"section-heading\">The Return to Nazareth</h3>\n<p class=\"passage-paragraph\">\n<span class=\"verse\" id=\"v19\""));

        // Clipboard copy isolation: single verse & multi-verse range never include headings
        let single_text = mgr.get_verse_text(&mod_name, &vk).unwrap();
        assert!(!single_text.contains("The Escape to Egypt"));
        let range_text = mgr.get_verse_range_text(&mod_name, "Matthew", 2, 12, 14).unwrap();
        assert!(!range_text.contains("The Escape to Egypt"));
        let copied = crate::backend::sword::SwordManager::format_verse_range_for_clipboard(
            &range_text,
            "Matthew",
            2,
            12,
            14,
            &mod_name,
        );
        assert!(!copied.contains("The Escape to Egypt"));

        // Verse of the Day isolation: resolved text & Pango markup never include headings
        let votd_sel = crate::backend::verse_of_the_day::VotdSelection {
            date: crate::backend::verse_of_the_day::SimpleDate::new(2026, 12, 13),
            usfm_book: "MAT".to_string(),
            book_name: "Matthew".to_string(),
            chapter: 2,
            start_verse: 13,
            end_verse: 13,
            categories: vec!["guidance".to_string()],
            holiday: None,
            holiday_day_index: None,
        };
        let votd = crate::backend::verse_of_the_day::resolve_verse_text(
            &mgr,
            &votd_sel,
            &mod_name,
            None,
        )
        .expect("resolve VOTD from synthetic module");
        assert_eq!(votd.translation, mod_name);
        assert!(!votd.plain_text.contains("The Escape to Egypt"));
        assert!(!votd
            .pango_markup_with_verse_color(None)
            .contains("The Escape to Egypt"));
    }

    #[test]
    fn test_parse_rich_words_of_christ_container_milestone_and_gbf() {
        // 1. Per-verse container <q who="Jesus"> with nested <transChange type="added">
        let mut state = ChapterMarkupState::default();
        let kjv_v = parse_sword_verse_rich(
            "<q marker=\"\" who=\"Jesus\"><w lemma=\"strong:G3107\">Blessed</w> <transChange type=\"added\">are</transChange> the poor</q>",
            5,
            3,
            &mut state,
        );
        assert_eq!(kjv_v.plain_text, "Blessed are the poor");
        assert_eq!(
            kjv_v.display_html,
            "<span class=\"words-of-christ\">Blessed <em class=\"trans-added\">are</em> the poor</span>"
        );
        assert!(!state.is_jesus_active());

        // 2. Cross-verse milestoned <q who="Jesus" sID="q1"/> closing at offset 0 of next verse
        let mut m_state = ChapterMarkupState::default();
        let v1 = parse_sword_verse_rich(
            "He said, <q who=\"Jesus\" sID=\"q1\"/>Verily I say, ",
            5,
            18,
            &mut m_state,
        );
        assert_eq!(v1.plain_text, "Verily I say,".replace("Verily", "He said, Verily"));
        assert_eq!(
            v1.display_html,
            "He said, <span class=\"words-of-christ\">Verily I say,</span>"
        );
        assert!(m_state.is_jesus_active());

        let v2 = parse_sword_verse_rich(
            "it shall not pass.<q eID=\"q1\"/> Truly.",
            5,
            19,
            &mut m_state,
        );
        assert_eq!(v2.plain_text, "it shall not pass. Truly.");
        assert_eq!(
            v2.display_html,
            "<span class=\"words-of-christ\">it shall not pass.</span> Truly."
        );
        assert!(!m_state.is_jesus_active());

        // Closing at offset 0 of a verse must NOT emit an empty span
        let mut z_state = ChapterMarkupState::default();
        let z1 = parse_sword_verse_rich("<q who=\"Jesus\" sID=\"q2\"/>Follow me.", 4, 19, &mut z_state);
        assert_eq!(z1.display_html, "<span class=\"words-of-christ\">Follow me.</span>");
        let z2 = parse_sword_verse_rich("<q eID=\"q2\"/>And they left.", 4, 20, &mut z_state);
        assert_eq!(z2.display_html, "And they left.");
        assert!(!z2.display_html.contains("words-of-christ"));

        // 3. GBF <FR>...<Fr> red letter and <RF>...<Rf> footnote stripping
        let mut g_state = ChapterMarkupState::default();
        let g1 = parse_sword_verse_rich(
            "Jesus said, <FR>Peace be unto you.<RF>See John 20:19<Rf><Fr>",
            20,
            19,
            &mut g_state,
        );
        assert_eq!(g1.plain_text, "Jesus said, Peace be unto you.");
        assert_eq!(
            g1.display_html,
            "Jesus said, <span class=\"words-of-christ\">Peace be unto you.</span>"
        );
        assert!(!g_state.is_jesus_active());
    }

    #[test]
    fn test_parse_rich_italics_emphasis_and_divine_name_small_caps() {
        let mut state = ChapterMarkupState::default();

        // Nested bold+italic <hi> (NETtext Song 1:2)
        let song = parse_sword_verse_rich(
            "<hi type=\"bold\"><hi type=\"italic\">The Beloved:</hi></hi> Kiss me.",
            1,
            2,
            &mut state,
        );
        assert_eq!(song.plain_text, "The Beloved: Kiss me.");
        assert_eq!(
            song.display_html,
            "<strong><em>The Beloved:</em></strong> Kiss me."
        );

        // <hi type="small-caps"> and flush possessive after <divineName type="x-yhwh">LORD</divineName>'s
        let net_ps = parse_sword_verse_rich(
            "The <divineName type=\"x-yhwh\">LORD</divineName>'s <hi type=\"small-caps\">Lord</hi> spoke.",
            110,
            1,
            &mut state,
        );
        assert_eq!(net_ps.plain_text, "The LORD's Lord spoke.");
        assert_eq!(
            net_ps.display_html,
            "The <span class=\"divine-name\">Lord</span>&apos;s <span class=\"small-caps\">Lord</span> spoke."
        );

        // KJV-style mixed-case <divineName>Lord</divineName>
        let kjv_ps = parse_sword_verse_rich(
            "The <divineName>Lord</divineName> is <transChange type=\"added\">my</transChange> shepherd.",
            23,
            1,
            &mut state,
        );
        assert_eq!(kjv_ps.plain_text, "The Lord is my shepherd.");
        assert_eq!(
            kjv_ps.display_html,
            "The <span class=\"divine-name\">Lord</span> is <em class=\"trans-added\">my</em> shepherd."
        );
    }

    #[test]
    fn test_parse_rich_poetry_nettext_and_osis_lg_stanzas() {
        // 1. NETtext Psalm 23:1 with italic title, <milestone type="line" />, <l /> intra-line & trailing <l />
        let mut net_state = ChapterMarkupState::default();
        let p1 = parse_sword_verse_rich(
            "<title subtype=\"x-preverse\" type=\"section\">Psalm 23</title><hi type=\"italic\">A psalm of David.</hi><milestone type=\"line\" />The <divineName type=\"x-yhwh\">LORD</divineName> is my shepherd, <l />I lack nothing. <l />",
            23,
            1,
            &mut net_state,
        );
        assert_eq!(p1.poetry_level, 1);
        assert!(!p1.stanza_break);
        assert_eq!(
            p1.plain_text,
            "A psalm of David. The LORD is my shepherd, I lack nothing."
        );
        assert_eq!(
            p1.display_html,
            "<em>A psalm of David.</em><span class=\"poetry-subline poetry-subline-level-1\">The <span class=\"divine-name\">Lord</span> is my shepherd,</span><span class=\"poetry-subline poetry-subline-level-2\">I lack nothing.</span>"
        );
        assert!(!p1.display_html.ends_with("<span class=\"poetry-subline poetry-subline-level-2\"></span>"));

        // Prose verse with <milestone type="line" /><milestone type="line" /> and NO <l /> stays prose
        let mut prose_state = ChapterMarkupState::default();
        let gen = parse_sword_verse_rich(
            "Then God said, <milestone type=\"line\" /><milestone type=\"line\" />\"Let us make humankind.\"",
            1,
            26,
            &mut prose_state,
        );
        assert_eq!(gen.poetry_level, 0);
        assert!(!gen.display_html.contains("poetry-subline"));

        // 2. engRV1895eb-style chapter-0 <lg sID><l level="1" sID/>, selah, <l level="2">, and stanza break
        let mut rv_state = ChapterMarkupState::default();
        rv_state.observe_chapter_intro(
            "<chapter n=\"3\" osisID=\"Ps.3\"/><lg sID=\"g1\"/><l level=\"1\" sID=\"l1\"/>",
        );
        let rv1 = parse_sword_verse_rich(
            "LORD, how are mine adversaries increased!<l eID=\"l1\" level=\"1\"/>",
            3,
            1,
            &mut rv_state,
        );
        assert_eq!(rv1.poetry_level, 1);
        assert!(!rv1.stanza_break);

        let rv2 = parse_sword_verse_rich(
            "<l level=\"1\" sID=\"l2\"/>Many say there is no help.<l eID=\"l2\" level=\"1\"/><l sID=\"l3\" type=\"selah\"/>Selah<l eID=\"l3\" type=\"selah\"/><l level=\"2\" sID=\"l4\"/>second half<l eID=\"l4\" level=\"2\"/><lg eID=\"g1\"/>",
            3,
            2,
            &mut rv_state,
        );
        assert_eq!(rv2.poetry_level, 1);
        assert!(!rv2.stanza_break, "Closing <lg eID> at end of verse must break AFTER rv2, not before it");
        assert_eq!(
            rv2.plain_text,
            "Many say there is no help. Selah second half"
        );
        assert!(rv2.display_html.contains("<span class=\"poetry-selah\">Selah</span>"));
        assert!(rv2
            .display_html
            .contains("<span class=\"poetry-subline poetry-subline-level-2\">second half</span>"));

        let rv3 = parse_sword_verse_rich(
            "<lg sID=\"g2\"/><l level=\"1\" sID=\"l5\"/>But thou, O LORD, art a shield.<l eID=\"l5\" level=\"1\"/>",
            3,
            3,
            &mut rv_state,
        );
        assert_eq!(rv3.poetry_level, 1);
        assert!(rv3.stanza_break, "New <lg> after closed <lg> must trigger stanza_break");

        // Closing <lg eID/> at the end of a verse must also break before the next poetic verse
        // even if that next verse does not open with an explicit <lg sID/>.
        let rv4 = parse_sword_verse_rich(
            "<l level=\"1\" sID=\"l6\"/>End of stanza two.<l eID=\"l6\" level=\"1\"/><lg eID=\"g2\"/>",
            3,
            4,
            &mut rv_state,
        );
        assert!(!rv4.stanza_break);
        let rv5 = parse_sword_verse_rich(
            "<l level=\"1\" sID=\"l7\"/>Start of next stanza.<l eID=\"l7\" level=\"1\"/>",
            3,
            5,
            &mut rv_state,
        );
        assert_eq!(rv5.poetry_level, 1);
        assert!(
            rv5.stanza_break,
            "Closing <lg eID> on previous verse must trigger stanza_break on next poetic verse"
        );
    }

    #[test]
    fn test_parse_rich_poetry_nasb_milestones() {
        // 1. NASB Psalm 1:1-4 with <milestone type="x-Poetry"/>, <milestone subType="x-Poetry" type="line"/>,
        //    and trailing <milestone subType="x-PM" type="line"/> triggering stanza_break on v4.
        let mut ps_state = ChapterMarkupState::default();
        let v1 = parse_sword_verse_rich(
            "<div type=\"x-milestone\" subType=\"x-preverse\" sID=\"pv949\"/><title subType=\"x-preverse\" type=\"section\">The Righteous and the Wicked Contrasted.</title> <div type=\"x-milestone\" subType=\"x-preverse\" eID=\"pv949\"/><milestone type=\"x-Poetry\"/>Blessed is the person who does not walk in the counsel of the wicked, <milestone subType=\"x-Poetry\" type=\"line\"/>Nor stand in the path of sinners, <milestone subType=\"x-Poetry\" type=\"line\"/>Nor sit in the seat of scoffers! ",
            1,
            1,
            &mut ps_state,
        );
        let v2 = parse_sword_verse_rich(
            "<milestone type=\"x-Poetry\"/>But his delight is in the Law of the <seg><divineName>Lord</divineName></seg>, <milestone subType=\"x-Poetry\" type=\"line\"/>And on His Law he meditates day and night. ",
            1,
            2,
            &mut ps_state,
        );
        let v3 = parse_sword_verse_rich(
            "<milestone type=\"x-Poetry\"/>He will be like a tree planted by streams of water, <milestone subType=\"x-Poetry\" type=\"line\"/>Which yields its fruit in its season, <milestone subType=\"x-Poetry\" type=\"line\"/>And its leaf does not wither; <milestone subType=\"x-Poetry\" type=\"line\"/>And in whatever he does, he prospers. <milestone subType=\"x-PM\" type=\"line\"/> ",
            1,
            3,
            &mut ps_state,
        );
        let v4 = parse_sword_verse_rich(
            "<milestone type=\"x-Poetry\"/>The wicked are not so, <milestone subType=\"x-Poetry\" type=\"line\"/>But they are like chaff which the wind blows away. ",
            1,
            4,
            &mut ps_state,
        );

        for (num, v) in [(1, &v1), (2, &v2), (3, &v3), (4, &v4)] {
            assert_eq!(v.poetry_level, 1, "Ps 1:{num} must be poetic");
            assert!(
                v.display_html.contains("<span class=\"poetry-subline poetry-subline-level-2\">"),
                "Ps 1:{num} must contain level-2 poetic sublines: {}",
                v.display_html
            );
            assert_eq!(display_words(&v.display_html), v.plain_text);
        }
        assert!(!v1.stanza_break);
        assert!(!v2.stanza_break);
        assert!(!v3.stanza_break);
        assert!(!v3.display_html.ends_with("</span></span>"));
        assert!(!v3.display_html.contains("poetry-subline-level-1\"></span>"));
        assert!(v4.stanza_break, "Ps 1:4 must start a new stanza after v3's trailing x-PM");

        // 2. Prose intro -> inline x-Poetry -> trailing x-A followed by prose (Gen 2:23 -> 2:24)
        let mut gen2_state = ChapterMarkupState::default();
        let gen2_23 = parse_sword_verse_rich(
            "Then the man said, <milestone subType=\"x-Poetry\" type=\"line\"/>\u{201c}At last this is bone of my bones, <milestone subType=\"x-Poetry\" type=\"line\"/>And flesh of my flesh; <milestone subType=\"x-Poetry\" type=\"line\"/>She shall be called \u{2018}woman,\u{2019} <milestone subType=\"x-Poetry\" type=\"line\"/>Because she was taken out of man.\u{201d} <milestone subType=\"x-A\" type=\"line\"/> ",
            2,
            23,
            &mut gen2_state,
        );
        assert_eq!(gen2_23.poetry_level, 1);
        assert!(!gen2_23.stanza_break);
        assert!(gen2_23.display_html.contains("poetry-subline-level-2"));
        assert_eq!(display_words(&gen2_23.display_html), gen2_23.plain_text);

        let gen2_24 = parse_sword_verse_rich(
            "For this reason a man shall leave his father and his mother, and be joined to his wife; and they shall become one flesh. ",
            2,
            24,
            &mut gen2_state,
        );
        assert_eq!(gen2_24.poetry_level, 0);
        assert!(!gen2_24.stanza_break);
        assert!(!gen2_24.display_html.contains("poetry-subline"));

        // 3. Trailing x-A between two poetic verses triggers stanza_break (Gen 9:25 -> 9:26)
        let mut gen9_state = ChapterMarkupState::default();
        let gen9_25 = parse_sword_verse_rich(
            "So he said, <milestone subType=\"x-Poetry\" type=\"line\"/>\u{201c}Cursed be Canaan; <milestone subType=\"x-Poetry\" type=\"line\"/>A servant of servants <milestone subType=\"x-Poetry\" type=\"line\"/>He shall be to his brothers.\u{201d} <milestone subType=\"x-A\" type=\"line\"/> ",
            9,
            25,
            &mut gen9_state,
        );
        let gen9_26 = parse_sword_verse_rich(
            "He also said, <milestone subType=\"x-Poetry\" type=\"line\"/>\u{201c}Blessed be the <seg><divineName>Lord</divineName></seg>, <milestone subType=\"x-Poetry\" type=\"line\"/>The God of Shem; ",
            9,
            26,
            &mut gen9_state,
        );
        assert_eq!(gen9_25.poetry_level, 1);
        assert!(!gen9_25.stanza_break);
        assert_eq!(gen9_26.poetry_level, 1);
        assert!(gen9_26.stanza_break, "Trailing x-A must start a new stanza on next poetic verse");

        // 4. Prose verse with x-PM stays prose
        let mut prose_state = ChapterMarkupState::default();
        let prose_pm = parse_sword_verse_rich(
            "And God saw that it was good. <milestone subType=\"x-PM\" type=\"line\"/>",
            1,
            10,
            &mut prose_state,
        );
        assert_eq!(prose_pm.poetry_level, 0);
        assert!(!prose_pm.stanza_break);
        assert!(!prose_pm.display_html.contains("poetry-subline"));

        // 5. Mid-verse x-PM (Jeremiah 48:47 pattern) emits a level-1 subline and does not leak stanza_break
        let mut jer_state = ChapterMarkupState::default();
        let jer_47 = parse_sword_verse_rich(
            "<milestone type=\"x-Poetry\"/><milestone marker=\"\u{201c}\" subType=\"optional\" type=\"cQuote\"/>Yet I will restore the fortunes of Moab <milestone subType=\"x-Poetry\" type=\"line\"/>In the latter days,\u{201d} declares the <seg><divineName>Lord</divineName></seg>. <milestone subType=\"x-PM\" type=\"line\"/> <hi type=\"bold\">T</hi>his is the extent of the judgment on Moab. ",
            48,
            47,
            &mut jer_state,
        );
        assert_eq!(jer_47.poetry_level, 1);
        assert!(
            jer_47
                .display_html
                .contains("<span class=\"poetry-subline poetry-subline-level-1\"><strong>T</strong>his is the extent of the judgment on Moab.</span>"),
            "Mid-verse x-PM must open a level-1 subline: {}",
            jer_47.display_html
        );
        assert_eq!(display_words(&jer_47.display_html), jer_47.plain_text);

        let jer_next = parse_sword_verse_rich(
            "<milestone type=\"x-Poetry\"/>Next poetic line",
            48,
            48,
            &mut jer_state,
        );
        assert_eq!(jer_next.poetry_level, 1);
        assert!(!jer_next.stanza_break, "Mid-verse x-PM must not leak stanza_break to the next verse");
    }

    /// Text of `display_html` with tags removed and entities decoded, whitespace-normalized,
    /// so it can be compared word-for-word with `plain_text`.
    fn display_words(html: &str) -> String {
        // A poetry-subline span starts a new line, so it counts as a word gap.
        let html = html.replace("<span class=\"poetry-subline", " <span class=\"poetry-subline");
        let mut text = String::new();
        let mut in_tag = false;
        for ch in html.chars() {
            match ch {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => text.push(ch),
                _ => {}
            }
        }
        decode_bible_xml_entities(&text)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn test_parse_rich_keeps_word_gaps_across_tags() {
        // NETtext Matthew 15:8: the gap between "heart" and "is" sits between two
        // differently-styled runs, right after a removed footnote.
        let cases = [
            "&apos;<hi type=\"bold\"><hi type=\"italic\">This people honors me with their lips,</hi></hi> <l /><hi type=\"bold\"><hi type=\"italic\">but their heart</hi></hi><note osisRef=\"Matt.15.8\" n=\"13\">13</note> <hi type=\"bold\"><hi type=\"italic\">is far from me,</hi></hi> ",
            // NETtext Matthew 13:14 (nesting order of the two <hi> tags differs).
            "<hi type=\"bold\"><hi type=\"italic\">yet will never understand,</hi></hi> <l /><hi type=\"bold\"><hi type=\"italic\">you will look closely</hi></hi><note osisRef=\"Matt.13.14\" n=\"20\">20</note> <hi type=\"italic\"><hi type=\"bold\">yet will never comprehend</hi>.</hi>",
            // engRV1895eb Habakkuk 3:3: Selah line, then the stanza ends and prose resumes.
            "<w lemma=\"strong:H2022\">mount</w> <w lemma=\"strong:H6290\">Paran</w>. <div eID=\"gen3676\" type=\"x-p\"/> <lg sID=\"gen3677\"/><l level=\"1\"/><l sID=\"gen3678\" type=\"selah\"/><w lemma=\"strong:H5542\">Selah</w><l eID=\"gen3678\" type=\"selah\"/> <lg eID=\"gen3677\"/><div sID=\"gen3679\" type=\"x-p\"/><w lemma=\"strong:H4390\">His</w> <w lemma=\"strong:H1935\">glory</w>",
            // Structural tags with no whitespace around them must still separate words.
            "<l level=\"1\"/>first line<l level=\"2\"/>second<lb/>third<milestone type=\"line\"/>fourth",
            // NASB1995 Song 1:15: a formatting milestone between the quote and the word.
            "<milestone type=\"x-Poetry\"/>\u{201c}<note n=\"1\" type=\"explanation\">BRIDEGROOM</note><milestone type=\"x-superiorComma\"/><w lemma=\"strong:H2009\">How</w> <w lemma=\"strong:H3303\">beautiful</w> you are, <milestone subType=\"x-Poetry\" type=\"line\"/>Your eyes",
        ];
        for raw in cases {
            let mut state = ChapterMarkupState::default();
            let parsed = parse_sword_verse_rich(raw, 15, 8, &mut state);
            assert_eq!(
                display_words(&parsed.display_html),
                parsed.plain_text,
                "display_html words must match plain text for raw: {raw}\nhtml: {}",
                parsed.display_html
            );
            assert!(!parsed.plain_text.contains("\u{201c} "), "no stray space after an opening quote: {}", parsed.plain_text);
        }
    }

    #[test]
    fn test_parse_rich_sanitizes_untrusted_tags_and_attrs() {
        let mut state = ChapterMarkupState::default();
        let dirty = "<script>alert(1)</script><img src=x onerror=\"alert(2)\"/><hi type=\"bold\" onclick=\"evil()\">Safe &amp; 5 &lt; 6 &gt; 3</hi>";
        let parsed = parse_sword_verse_rich(dirty, 1, 1, &mut state);
        assert!(!parsed.display_html.contains("<script"));
        assert!(!parsed.display_html.contains("<img"));
        assert!(!parsed.display_html.contains("onclick"));
        assert!(!parsed.display_html.contains("onerror"));
        assert!(parsed.display_html.contains("<strong>Safe &amp; 5 &lt; 6 &gt; 3</strong>"));
    }

    #[test]
    fn test_kjv_rich_formatting_and_plain_search_isolation() {
        let _ = BibleDb::ensure_search_index("KJV", &[]);
        let db = BibleDb::for_module("KJV").expect("KJV BibleDb must open");

        // Matthew 5:3 has red-letter Jesus speech + italic transChange
        let matt5_disp = db.get_chapter_display_verses("Matthew", 5);
        let v3 = matt5_disp.iter().find(|v| v.verse == 3).expect("Matt 5:3 display");
        assert!(v3.html.contains("<span class=\"words-of-christ\">"));
        assert!(v3.html.contains("<em class=\"trans-added\">are</em>"));

        let matt5_plain = db.get_chapter_verses("Matthew", 5);
        let v3_plain = &matt5_plain.iter().find(|(v, _)| *v == 3).unwrap().1;
        assert!(!v3_plain.contains('<'));
        assert!(v3_plain.contains("Blessed are the poor in spirit"));

        // Psalms 23:1 has Divine Name small caps and psalm heading, while plain text stays pure
        let ps23_disp = db.get_chapter_display_verses("Psalms", 23);
        let p1 = ps23_disp.iter().find(|v| v.verse == 1).expect("Ps 23:1 display");
        assert!(p1.html.contains("<span class=\"divine-name\">Lord</span>"));
        let ps23_heads = db.get_chapter_headings("Psalms", 23);
        assert!(ps23_heads.iter().any(|h| h.kind == "psalm" && h.text.contains("David")));

        let ps23_plain = db.get_chapter_verses("Psalms", 23);
        let p1_plain = &ps23_plain.iter().find(|(v, _)| *v == 1).unwrap().1;
        assert!(!p1_plain.contains('<'));
        assert!(!p1_plain.contains("Psalm of David"));

        // If local NETtext is installed, verify v5 auto-migration, poetry & small-caps normalization
        let sword_dir = glib::user_data_dir().join("sword");
        if find_sword_module_data("NETtext", &[sword_dir.clone()]).is_some() {
            BibleDb::ensure_search_index("NETtext", &[sword_dir]).expect("NETtext v5 index");
            let net_db = BibleDb::for_module("NETtext").expect("NETtext BibleDb");
            let net_ps23 = net_db.get_chapter_display_verses("Psalms", 23);
            let net_v1 = net_ps23.iter().find(|v| v.verse == 1).unwrap();
            assert!(net_v1.poetry_level >= 1);
            assert!(net_v1.html.contains("<span class=\"divine-name\">Lord</span>"));
            assert!(net_v1.html.contains("<em>A psalm of David.</em>"));
            assert!(net_v1.html.contains("poetry-subline"));
        }
    }
}
