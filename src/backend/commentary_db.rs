//! SQLite-backed SWORD Commentary decoder, sanitizer, and reader store.
//!
//! Decodes real SWORD commentary modules (`RawCom`, `RawCom4`, `zCom`, `zCom4`)
//! directly from on-disk SWORD data directories into sanitized HTML cached
//! in per-module SQLite databases under `$XDG_DATA_HOME/spatha/commentary_<mod>.db`.

use crate::backend::bible_db::{
    decode_sword_bytes, find_compressed_triplet, find_sword_module_data,
};
use crate::backend::cipher::SWCipher;
use crate::backend::verse_key::{find_book, BibleBook, VerseKey, BIBLE_BOOKS};
use crate::backend::versification::{ChapterSpec, Versification};
use once_cell::sync::Lazy;
use rusqlite::{params, Connection, OpenFlags};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::{debug, info};

const DB_USER_VERSION: u32 = 3;

const MAX_ZCOM_BZS_SIZE: u64 = 4 * 1024 * 1024; // 4 MB
const MAX_ZCOM_BZV_SIZE: u64 = 8 * 1024 * 1024; // 8 MB
const MAX_ZCOM_BZZ_SIZE: u64 = 100 * 1024 * 1024; // 100 MB
const MAX_ZCOM_BLOCK_UNCOMPRESSED_SIZE: u64 = 8 * 1024 * 1024; // 8 MB
const MAX_ZCOM_TOTAL_UNCOMPRESSED_SIZE: usize = 256 * 1024 * 1024; // 256 MB
const MAX_RAWCOM_VSS_SIZE: u64 = 8 * 1024 * 1024; // 8 MB
const MAX_SINGLE_ENTRY_BYTES: usize = 512 * 1024; // 512 KB

/// Global connection cache: module name (lowercase) -> Arc<CommentaryDb>.
static COMMENTARY_DB_CACHE: Lazy<Mutex<HashMap<String, Arc<CommentaryDb>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// A single rendered commentary entry for a chapter (either a chapter overview
/// with `start_verse == 0, end_verse == 0`, or commentary covering `start_verse..=end_verse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentaryEntry {
    pub start_verse: u32,
    pub end_verse: u32,
    pub html: String,
}

/// Thread-safe handle to an indexed SWORD commentary SQLite database.
pub struct CommentaryDb {
    conn: Mutex<Connection>,
}

/// Raw slot descriptor used to collapse linked SWORD verse entries into ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawSlotKey {
    ZCom { block_idx: u32, offset: u32, len: u32 },
    RawCom { offset: u32, len: u32 },
}

/// Raw decoded testament entry before range grouping / SQLite insertion.
struct DecodedSlot {
    book: String,
    chapter: u32,
    verse: u32,
    book_order: u32,
    key: RawSlotKey,
    raw_text: String,
}

/// Indexed chapter entry ready to persist in SQLite.
struct IndexedEntry {
    book: String,
    chapter: u32,
    start_verse: u32,
    end_verse: u32,
    html: String,
    book_order: u32,
}

impl CommentaryDb {
    /// Returns the per-module SQLite cache path (`commentary_<mod>.db`).
    pub fn db_path_for_module(module: &str) -> PathBuf {
        glib::user_data_dir()
            .join("spatha")
            .join(format!("commentary_{}.db", module.to_ascii_lowercase()))
    }

    /// Removes any cached connection handle for `module` (called on uninstall/re-index).
    pub fn invalidate_cache(module: &str) {
        if let Ok(mut cache) = COMMENTARY_DB_CACHE.lock() {
            cache.remove(&module.to_ascii_lowercase());
        }
    }

    /// Checks whether the indexed SQLite database for `module` exists and has the current schema version.
    pub fn is_module_ready(module: &str) -> bool {
        let path = Self::db_path_for_module(module);
        if !path.exists() {
            return false;
        }
        match Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(conn) => {
                let v: u32 = conn
                    .query_row("PRAGMA user_version", [], |r| r.get(0))
                    .unwrap_or(0);
                v >= DB_USER_VERSION
            }
            Err(_) => false,
        }
    }

    /// Opens (and caches) a read-only connection to an already-indexed commentary module.
    pub fn for_module(module: &str) -> Option<Arc<CommentaryDb>> {
        let mod_lower = module.to_ascii_lowercase();
        {
            if let Ok(cache) = COMMENTARY_DB_CACHE.lock() {
                if let Some(db) = cache.get(&mod_lower) {
                    return Some(Arc::clone(db));
                }
            }
        }

        if !Self::is_module_ready(module) {
            return None;
        }

        let db_path = Self::db_path_for_module(module);
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let db = Arc::new(CommentaryDb {
            conn: Mutex::new(conn),
        });

        if let Ok(mut cache) = COMMENTARY_DB_CACHE.lock() {
            cache.insert(mod_lower, Arc::clone(&db));
        }

        Some(db)
    }

    /// Returns an open handle to `module`, indexing its SWORD data files on demand if not cached yet.
    pub fn for_module_or_index(
        module: &str,
        data_paths: &[PathBuf],
    ) -> Result<Arc<CommentaryDb>, String> {
        if let Some(db) = Self::for_module(module) {
            return Ok(db);
        }
        Self::index_module(module, data_paths)?;
        Self::for_module(module)
            .ok_or_else(|| format!("Failed to open indexed database for commentary '{}'", module))
    }

    /// Returns all commentary entries for a given `book` and `chapter`, sorted by `start_verse`.
    pub fn get_chapter_entries(&self, book: &str, chapter: u32) -> Vec<CommentaryEntry> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT start_verse, end_verse, html
             FROM entries
             WHERE book = ?1 AND chapter = ?2
             ORDER BY start_verse ASC, end_verse ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        stmt.query_map(params![book, chapter], |row| {
            Ok(CommentaryEntry {
                start_verse: row.get(0)?,
                end_verse: row.get(1)?,
                html: row.get(2)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Checks whether the indexed commentary contains any entries for `book`.
    #[allow(dead_code)]
    pub fn has_book(&self, book: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM entries WHERE book = ?1 LIMIT 1",
                params![book],
                |r| r.get(0),
            )
            .unwrap_or(0);
        count > 0
    }

    /// Rebuilds the SQLite database for a commentary module from scratch (e.g. after unlocking).
    pub fn reindex_module(module: &str, data_paths: &[PathBuf]) -> Result<(), String> {
        let db_path = Self::db_path_for_module(module);
        if db_path.exists() {
            let _ = fs::remove_file(&db_path);
        }
        Self::invalidate_cache(module);
        Self::index_module(module, data_paths)
    }

    /// Parses and indexes a SWORD commentary module (`zCom`, `zCom4`, `RawCom`, `RawCom4`) into SQLite.
    pub fn index_module(module: &str, data_paths: &[PathBuf]) -> Result<(), String> {
        if Self::is_module_ready(module) {
            return Ok(());
        }

        let mod_data = find_sword_module_data(module, data_paths)
            .ok_or_else(|| format!("SWORD data directory not found for commentary '{}'", module))?;

        if mod_data.is_encrypted && mod_data.cipher_key.is_none() {
            return Err(format!(
                "Commentary module '{}' is locked and requires an unlock key",
                module
            ));
        }

        let drv_lower = mod_data.driver.to_ascii_lowercase();
        if !matches!(drv_lower.as_str(), "zcom" | "zcom4" | "rawcom" | "rawcom4") {
            return Err(format!(
                "Commentary driver '{}' for '{}' is not supported",
                mod_data.driver, module
            ));
        }

        let v11n = Versification::resolve(&mod_data.versification, &mod_data.data_dir, &mod_data.driver);
        info!(
            "Indexing commentary '{}' from {:?} (driver: {}, v11n: {}, source: {})",
            module, mod_data.data_dir, mod_data.driver, v11n.name, mod_data.source_type
        );

        let ot_chapters = v11n.ot_chapters();
        let nt_chapters = v11n.nt_chapters();

        let cipher = mod_data.cipher_key.as_deref().map(SWCipher::new);
        let mut indexed: Vec<IndexedEntry> = Vec::new();
        for (prefix, chapters) in [("ot", &ot_chapters), ("nt", &nt_chapters)] {
            if chapters.is_empty() || !has_testament_files(&mod_data.data_dir, prefix, &drv_lower) {
                continue;
            }
            let slots = match drv_lower.as_str() {
                "zcom" => decode_zcom_testament(
                    &mod_data.data_dir,
                    prefix,
                    chapters,
                    false,
                    cipher.as_ref(),
                )?,
                "zcom4" => decode_zcom_testament(
                    &mod_data.data_dir,
                    prefix,
                    chapters,
                    true,
                    cipher.as_ref(),
                )?,
                "rawcom" => decode_rawcom_testament(
                    &mod_data.data_dir,
                    prefix,
                    chapters,
                    false,
                    cipher.as_ref(),
                )?,
                "rawcom4" => decode_rawcom_testament(
                    &mod_data.data_dir,
                    prefix,
                    chapters,
                    true,
                    cipher.as_ref(),
                )?,
                _ => Vec::new(),
            };
            indexed.extend(group_and_sanitize_slots(slots, &mod_data.source_type));
        }

        if indexed.is_empty() {
            return Err(format!(
                "No commentary entries found to index for module '{}'",
                module
            ));
        }

        let user_data = glib::user_data_dir().join("spatha");
        fs::create_dir_all(&user_data).map_err(|e| e.to_string())?;

        let db_path = Self::db_path_for_module(module);
        let tmp_path = user_data.join(format!(
            "commentary_{}.db.tmp.{}",
            module.to_ascii_lowercase(),
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp_path);

        let mut conn = Connection::open(&tmp_path).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA synchronous = OFF;
             PRAGMA journal_mode = MEMORY;
             CREATE TABLE entries (
                 book TEXT NOT NULL,
                 chapter INTEGER NOT NULL,
                 start_verse INTEGER NOT NULL,
                 end_verse INTEGER NOT NULL,
                 html TEXT NOT NULL,
                 book_order INTEGER NOT NULL
             );
             CREATE INDEX idx_commentary_book_chap ON entries(book, chapter, start_verse);",
        )
        .map_err(|e| e.to_string())?;

        {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO entries (book, chapter, start_verse, end_verse, html, book_order)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    )
                    .map_err(|e| e.to_string())?;

                for entry in &indexed {
                    stmt.execute(params![
                        entry.book,
                        entry.chapter,
                        entry.start_verse,
                        entry.end_verse,
                        entry.html,
                        entry.book_order,
                    ])
                    .map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        }

        conn.execute_batch(&format!("PRAGMA user_version = {};", DB_USER_VERSION))
            .map_err(|e| e.to_string())?;
        drop(conn);

        if db_path.exists() {
            let _ = fs::remove_file(&db_path);
        }
        fs::rename(&tmp_path, &db_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            e.to_string()
        })?;

        Self::invalidate_cache(module);
        debug!("Indexed {} commentary entries for '{}'", indexed.len(), module);
        Ok(())
    }
}

fn has_testament_files(base_dir: &Path, prefix: &str, drv_lower: &str) -> bool {
    match drv_lower {
        "zcom" | "zcom4" => find_compressed_triplet(base_dir, prefix).is_some(),
        "rawcom" | "rawcom4" => {
            base_dir.join(prefix).exists() && base_dir.join(format!("{}.vss", prefix)).exists()
        }
        _ => false,
    }
}

/// Decodes a compressed SWORD commentary testament (`zCom` = 10B `.bzv`, `zCom4` = 12B `.bzv`)
/// using a small sliding LRU block cache so large commentaries stay memory-bounded.
fn decode_zcom_testament(
    base_dir: &Path,
    prefix: &str,
    chapters: &[ChapterSpec],
    is_4byte_len: bool,
    cipher: Option<&SWCipher>,
) -> Result<Vec<DecodedSlot>, String> {
    let (bzs_path, bzv_path, bzz_path) = find_compressed_triplet(base_dir, prefix)
        .ok_or_else(|| format!("Compressed SWORD commentary files missing for '{}'", prefix))?;

    for (path, max_sz, desc) in [
        (&bzs_path, MAX_ZCOM_BZS_SIZE, "block index .bzs"),
        (&bzv_path, MAX_ZCOM_BZV_SIZE, "verse index .bzv"),
        (&bzz_path, MAX_ZCOM_BZZ_SIZE, "compressed data .bzz"),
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

    let num_blocks = bzs_bytes.len() / 12;
    let record_size = if is_4byte_len { 12 } else { 10 };
    let num_entries = bzv_bytes.len() / record_size;

    let mut block_cache: VecDeque<(u32, Vec<u8>)> = VecDeque::with_capacity(4);
    let mut total_decompressed_bytes = 0usize;

    let mut get_block = |b_idx: u32| -> Result<Option<Vec<u8>>, String> {
        if let Some((_, data)) = block_cache.iter().find(|(id, _)| *id == b_idx) {
            return Ok(Some(data.clone()));
        }
        let idx = b_idx as usize;
        if idx >= num_blocks {
            return Ok(None);
        }
        let chunk = &bzs_bytes[idx * 12..(idx + 1) * 12];
        let offset = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize;
        let uc_size = u32::from_le_bytes(chunk[8..12].try_into().unwrap()) as usize;
        if size == 0 || offset.saturating_add(size) > bzz_bytes.len() {
            return Ok(None);
        }

        let comp_slice = &bzz_bytes[offset..offset + size];
        let decrypted_buf;
        let zlib_input = if let Some(c) = cipher {
            decrypted_buf = c.decrypt_block(comp_slice);
            &decrypted_buf[..]
        } else {
            comp_slice
        };

        let mut decoder = flate2::read::ZlibDecoder::new(zlib_input);
        let safe_alloc = std::cmp::min(uc_size, 1024 * 1024);
        let mut uncomp = Vec::with_capacity(safe_alloc);
        let mut bounded_reader =
            Read::take(&mut decoder, MAX_ZCOM_BLOCK_UNCOMPRESSED_SIZE + 1);
        bounded_reader.read_to_end(&mut uncomp).map_err(|e| {
            if cipher.is_some() {
                format!(
                    "Invalid unlock key: failed to decrypt commentary block {}: {}",
                    b_idx, e
                )
            } else {
                format!("Failed decompressing zCom block {}: {}", b_idx, e)
            }
        })?;
        if uncomp.len() as u64 > MAX_ZCOM_BLOCK_UNCOMPRESSED_SIZE {
            return Err("Security violation: SWORD zCom block uncompressed size exceeded limit".into());
        }
        total_decompressed_bytes = total_decompressed_bytes.saturating_add(uncomp.len());
        if total_decompressed_bytes > MAX_ZCOM_TOTAL_UNCOMPRESSED_SIZE {
            return Err("Security violation: Cumulative uncompressed SWORD zCom size exceeded limit".into());
        }
        if block_cache.len() >= 4 {
            block_cache.pop_front();
        }
        block_cache.push_back((b_idx, uncomp.clone()));
        Ok(Some(uncomp))
    };

    // Remember the last raw key resolved so linked consecutive verses don't re-decode bytes
    let mut last_resolved: Option<(RawSlotKey, String)> = None;
    let mut slots = Vec::new();
    let mut entry_idx = 2usize; // skip module + testament headings
    let mut cur_book = "";

    for spec in chapters {
        if cur_book != spec.book_name {
            cur_book = spec.book_name;
            entry_idx += 1; // book heading
        }

        // verse 0 (chapter overview) sits at entry_idx; verses 1..=spec.verse_count follow
        for verse_num in 0..=spec.verse_count {
            let cur_idx = entry_idx;
            entry_idx += 1;
            if cur_idx >= num_entries {
                continue;
            }
            let chunk = &bzv_bytes[cur_idx * record_size..(cur_idx + 1) * record_size];
            let b_idx = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
            let v_off = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
            let v_len = if is_4byte_len {
                u32::from_le_bytes(chunk[8..12].try_into().unwrap())
            } else {
                u16::from_le_bytes(chunk[8..10].try_into().unwrap()) as u32
            };

            if v_len == 0 || (v_len as usize) > MAX_SINGLE_ENTRY_BYTES {
                continue;
            }

            let key = RawSlotKey::ZCom {
                block_idx: b_idx,
                offset: v_off,
                len: v_len,
            };

            let raw_text = if let Some((prev_key, ref prev_text)) = last_resolved {
                if prev_key == key {
                    prev_text.clone()
                } else if let Some(block) = get_block(b_idx)? {
                    let start = v_off as usize;
                    let end = start.saturating_add(v_len as usize);
                    if end <= block.len() {
                        decode_sword_bytes(&block[start..end])
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                }
            } else if let Some(block) = get_block(b_idx)? {
                let start = v_off as usize;
                let end = start.saturating_add(v_len as usize);
                if end <= block.len() {
                    decode_sword_bytes(&block[start..end])
                } else {
                    String::new()
                }
            } else {
                String::new()
            };

            if !raw_text.trim().is_empty() {
                last_resolved = Some((key, raw_text.clone()));
                slots.push(DecodedSlot {
                    book: spec.book_name.to_string(),
                    chapter: spec.chapter,
                    verse: verse_num,
                    book_order: spec.book_order,
                    key,
                    raw_text,
                });
            }
        }
    }

    Ok(slots)
}

/// Decodes an uncompressed SWORD commentary testament (`RawCom` = 6B `.vss`, `RawCom4` = 8B `.vss`).
fn decode_rawcom_testament(
    base_dir: &Path,
    prefix: &str,
    chapters: &[ChapterSpec],
    is_4byte_len: bool,
    cipher: Option<&SWCipher>,
) -> Result<Vec<DecodedSlot>, String> {
    let data_path = base_dir.join(prefix);
    let vss_path = base_dir.join(format!("{}.vss", prefix));

    if let Ok(meta) = fs::metadata(&vss_path) {
        if meta.len() > MAX_RAWCOM_VSS_SIZE {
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

    let mut last_resolved: Option<(RawSlotKey, String)> = None;
    let mut slots = Vec::new();
    let mut entry_idx = 2usize; // skip module + testament headings
    let mut cur_book = "";

    for spec in chapters {
        if cur_book != spec.book_name {
            cur_book = spec.book_name;
            entry_idx += 1; // book heading
        }

        for verse_num in 0..=spec.verse_count {
            let cur_idx = entry_idx;
            entry_idx += 1;
            if cur_idx >= num_entries {
                continue;
            }
            let chunk = &vss_bytes[cur_idx * record_size..(cur_idx + 1) * record_size];
            let v_off = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
            let v_len = if is_4byte_len {
                u32::from_le_bytes(chunk[4..8].try_into().unwrap())
            } else {
                u16::from_le_bytes(chunk[4..6].try_into().unwrap()) as u32
            };

            if v_len == 0 || (v_len as usize) > MAX_SINGLE_ENTRY_BYTES {
                continue;
            }
            let end_pos = (v_off as u64).saturating_add(v_len as u64);
            if end_pos > data_len {
                continue;
            }

            let key = RawSlotKey::RawCom {
                offset: v_off,
                len: v_len,
            };

            let raw_text = if let Some((prev_key, ref prev_text)) = last_resolved {
                if prev_key == key {
                    prev_text.clone()
                } else {
                    read_raw_slice(&mut reader, v_off as u64, v_len as usize, cipher)?
                }
            } else {
                read_raw_slice(&mut reader, v_off as u64, v_len as usize, cipher)?
            };

            if !raw_text.trim().is_empty() {
                last_resolved = Some((key, raw_text.clone()));
                slots.push(DecodedSlot {
                    book: spec.book_name.to_string(),
                    chapter: spec.chapter,
                    verse: verse_num,
                    book_order: spec.book_order,
                    key,
                    raw_text,
                });
            }
        }
    }

    Ok(slots)
}

fn read_raw_slice(
    reader: &mut BufReader<File>,
    offset: u64,
    len: usize,
    cipher: Option<&SWCipher>,
) -> Result<String, String> {
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
    if let Some(c) = cipher {
        let dec = c.decrypt_block(&buf);
        Ok(decode_sword_bytes(&dec))
    } else {
        Ok(decode_sword_bytes(&buf))
    }
}

/// Groups linked consecutive verses (same `(book, chapter, RawSlotKey)`) into single
/// `(start_verse, end_verse)` entries and converts raw SWORD markup into sanitized HTML.
fn group_and_sanitize_slots(slots: Vec<DecodedSlot>, source_type: &str) -> Vec<IndexedEntry> {
    let mut grouped: Vec<IndexedEntry> = Vec::new();
    let mut current: Option<(DecodedSlot, u32)> = None;

    let flush = |pair: (DecodedSlot, u32), out: &mut Vec<IndexedEntry>| {
        let (slot, end_verse) = pair;
        let html = sanitize_commentary_markup_with_context(
            &slot.raw_text,
            source_type,
            Some((&slot.book, slot.chapter)),
        );
        if !html.trim().is_empty() {
            out.push(IndexedEntry {
                book: slot.book,
                chapter: slot.chapter,
                start_verse: slot.verse,
                end_verse,
                html,
                book_order: slot.book_order,
            });
        }
    };

    for slot in slots {
        match current.take() {
            Some((prev_slot, prev_end))
                if prev_slot.book == slot.book
                    && prev_slot.chapter == slot.chapter
                    && prev_slot.key == slot.key
                    // Only collapse adjacent non-zero verses (keep chapter overview 0 separate unless same key starts at 1)
                    && prev_slot.verse >= 1 =>
            {
                current = Some((prev_slot, slot.verse.max(prev_end)));
            }
            Some((prev_slot, prev_end)) => {
                // Skip duplicate identical text if chapter overview (v=0) shared key with v=1..
                if !(prev_slot.verse == 0
                    && prev_slot.book == slot.book
                    && prev_slot.chapter == slot.chapter
                    && prev_slot.key == slot.key)
                {
                    flush((prev_slot, prev_end), &mut grouped);
                }
                let end_v = slot.verse;
                current = Some((slot, end_v));
            }
            None => {
                let end_v = slot.verse;
                current = Some((slot, end_v));
            }
        }
    }

    if let Some(last) = current {
        flush(last, &mut grouped);
    }

    grouped
}

/// Parses a scripture reference string (OSIS `osisRef`, human-readable citation,
/// or relative `v. 16` / `ch. 3:16` with optional chapter context) into a validated `VerseKey`.
pub fn parse_scripture_reference(input: &str, context: Option<(&str, u32)>) -> Option<VerseKey> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(vk) = parse_osis_ref_inner(trimmed, false) {
        return Some(vk);
    }
    parse_human_ref(trimmed, context)
}

fn parse_strict_positive_u32(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let val = t.parse::<u32>().ok()?;
    (val > 0).then_some(val)
}

fn parse_verse_number_token(s: &str) -> Option<u32> {
    let t = s.trim();
    let digit_end = t
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, c)| i + c.len_utf8())?;
    let val = t[..digit_end].parse::<u32>().ok()?;
    if val == 0 {
        return None;
    }
    let suffix = t[digit_end..].trim().to_ascii_lowercase();
    if matches!(suffix.as_str(), "" | "a" | "b" | "c" | "d" | "f" | "ff") {
        Some(val)
    } else {
        None
    }
}

fn to_roman_lower(mut n: u32) -> String {
    const TABLE: &[(u32, &str)] = &[
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for &(val, sym) in TABLE {
        while n >= val {
            out.push_str(sym);
            n -= val;
        }
    }
    out
}

fn parse_strict_roman_numeral(s: &str) -> Option<u32> {
    let lower = s.trim().to_ascii_lowercase();
    if lower.is_empty() || !lower.bytes().all(|b| matches!(b, b'i' | b'v' | b'x' | b'l' | b'c')) {
        return None;
    }
    let mut total: i32 = 0;
    let mut prev: i32 = 0;
    for b in lower.bytes().rev() {
        let val = match b {
            b'i' => 1,
            b'v' => 5,
            b'x' => 10,
            b'l' => 50,
            b'c' => 100,
            _ => return None,
        };
        if val < prev {
            total -= val;
        } else {
            total += val;
            prev = val;
        }
    }
    if !(1..=150).contains(&total) {
        return None;
    }
    let u = total as u32;
    (to_roman_lower(u) == lower).then_some(u)
}

fn parse_arabic_or_roman_num(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(n) = parse_strict_positive_u32(t) {
        return Some(n);
    }
    parse_strict_roman_numeral(t)
}

fn parse_osis_ref(osis_ref: &str) -> Option<VerseKey> {
    parse_osis_ref_inner(osis_ref, true)
}

fn parse_osis_ref_inner(osis_ref: &str, allow_bare_book: bool) -> Option<VerseKey> {
    let trimmed = osis_ref.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return None;
    }
    let has_whitespace = trimmed.chars().any(char::is_whitespace);

    for raw_tok in trimmed.split(|c: char| c.is_whitespace() || c == ';') {
        let mut tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }

        // Strip optional OSIS work prefix (e.g., Bible:John.3.16 or Bible.KJV:Ps.23.1)
        // without misinterpreting chapter:verse colons like 3:16 or Gen1:1.
        let mut had_work_prefix = false;
        if let Some(colon_idx) = tok.find(':') {
            let prefix = &tok[..colon_idx];
            let after = &tok[colon_idx + 1..];
            let prefix_is_digits = !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit());
            let after_looks_osis = after.contains('.')
                || after.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
            if !prefix.is_empty() && !prefix_is_digits && !after.is_empty() && after_looks_osis {
                tok = after;
                had_work_prefix = true;
            }
        }

        let range_start = tok
            .split(['-', '–', '—'])
            .next()
            .unwrap_or(tok)
            .trim();
        let no_grain = range_start.split('!').next().unwrap_or(range_start).trim();
        if no_grain.is_empty() {
            continue;
        }

        let parts: Vec<&str> = no_grain.split('.').collect();
        if parts.len() >= 3 {
            let Some(book) = find_book(parts[0]) else {
                continue;
            };
            let Some(chap_raw) = parse_strict_positive_u32(parts[1]) else {
                continue;
            };
            let chapter = chap_raw.clamp(1, book.chapter_count);
            let verse = parse_verse_number_token(parts[2]).unwrap_or(1).max(1);
            return Some(VerseKey::new(book.name, chapter, verse));
        } else if parts.len() == 2 {
            let Some(book) = find_book(parts[0]) else {
                continue;
            };
            if book.chapter_count == 1 {
                if let Some(n) = parse_verse_number_token(parts[1]) {
                    let verse = if n > 1 { n } else { 1 };
                    return Some(VerseKey::new(book.name, 1, verse));
                }
            } else if let Some(n) = parse_strict_positive_u32(parts[1]) {
                return Some(VerseKey::new(book.name, n.clamp(1, book.chapter_count), 1));
            }
        } else if parts.len() == 1 && ((allow_bare_book && !has_whitespace) || had_work_prefix) {
            if let Some(book) = BIBLE_BOOKS
                .iter()
                .find(|b| b.osis_name.eq_ignore_ascii_case(parts[0]))
            {
                return Some(VerseKey::new(book.name, 1, 1));
            }
        }
    }
    None
}

fn parse_thml_parsed_attr(val: &str) -> Option<VerseKey> {
    for seg in val.split(';') {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        let parts: Vec<&str> = seg.split('|').collect();
        if parts.len() < 3 {
            continue;
        }
        let Some(book) = find_book(parts[1].trim()) else {
            continue;
        };
        let raw_chap = parts[2].trim().parse::<u32>().unwrap_or(0);
        let raw_verse = parts
            .get(3)
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        if raw_chap == 0 && raw_verse == 0 {
            continue;
        }
        let (chapter, verse) = if book.chapter_count == 1 && raw_verse == 0 && raw_chap > 1 {
            (1, raw_chap)
        } else {
            (raw_chap.max(1).clamp(1, book.chapter_count), raw_verse.max(1))
        };
        return Some(VerseKey::new(book.name, chapter, verse));
    }
    None
}

fn percent_decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => {
                bytes.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < raw.len() => {
                if let (Some(h), Some(l)) = (
                    (raw[i + 1] as char).to_digit(16),
                    (raw[i + 2] as char).to_digit(16),
                ) {
                    bytes.push(((h << 4) | l) as u8);
                    i += 3;
                    continue;
                }
                bytes.push(b'%');
                i += 1;
            }
            b => {
                bytes.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_scripture_href(href: &str, context: Option<(&str, u32)>) -> Option<VerseKey> {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ftp://")
        || lower.starts_with("javascript:")
        || lower.starts_with('#')
    {
        return None;
    }

    if lower.contains("passagestudy.jsp") {
        if let Some(q_idx) = trimmed.find('?') {
            let query = &trimmed[q_idx + 1..];
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("value") {
                        let decoded = percent_decode(v.trim());
                        return parse_scripture_reference(&decoded, context);
                    }
                }
            }
        }
        return None;
    }

    for prefix in ["bible://", "osis://"] {
        if lower.starts_with(prefix) {
            let rest = trimmed[prefix.len()..].trim_start_matches('/');
            let decoded = percent_decode(rest);
            return parse_scripture_reference(&decoded, context);
        }
    }

    if lower.starts_with("sword://") {
        let rest = trimmed["sword://".len()..].trim_start_matches('/');
        if let Some((_mod_name, ref_part)) = rest.split_once('/') {
            if !ref_part.is_empty() {
                let decoded = percent_decode(ref_part);
                if let Some(vk) = parse_scripture_reference(&decoded, context) {
                    return Some(vk);
                }
            }
        }
        let decoded = percent_decode(rest);
        return parse_scripture_reference(&decoded, context);
    }

    None
}

fn strip_lead_in_prefix(s: &str) -> &str {
    const LEAD_INS: &[&str] = &["cf. ", "cf ", "see ", "comp. ", "comp ", "compare "];
    let mut cur = s.trim_start();
    loop {
        let lower = cur.to_ascii_lowercase();
        let mut matched = false;
        for &p in LEAD_INS {
            if lower.starts_with(p) {
                cur = cur[p.len()..].trim_start();
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    cur
}

fn match_relative_prefix<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let lower = s.to_ascii_lowercase();
    for &p in prefixes {
        if lower.starts_with(p) {
            let rest = &s[p.len()..];
            let next_ch = rest.chars().next()?;
            if next_ch.is_whitespace() || (p.ends_with('.') && next_ch.is_ascii_digit()) {
                return Some(rest.trim_start());
            }
        }
    }
    None
}

fn parse_chapter_verse_tail(tail: &str, book: &BibleBook) -> Option<(u32, u32)> {
    let range_start = tail.split(['-', '–', '—']).next().unwrap_or(tail).trim();
    if range_start.is_empty() {
        return None;
    }

    let parts: Vec<&str> = range_start
        .split([':', '.', ','])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();

    if parts.is_empty() {
        return None;
    }

    if parts.len() >= 2 {
        let chap = parse_arabic_or_roman_num(parts[0])?;
        let v_tok = parts[1].split_whitespace().next().unwrap_or(parts[1]);
        let verse = parse_verse_number_token(v_tok)?;
        return Some((chap.clamp(1, book.chapter_count), verse));
    }

    let single = parts[0];
    if single.chars().any(char::is_whitespace) {
        let ws: Vec<&str> = single.split_whitespace().collect();
        if ws.len() >= 2 {
            let chap = parse_arabic_or_roman_num(ws[0])?;
            if let Some(verse) = parse_verse_number_token(ws[1]) {
                return Some((chap.clamp(1, book.chapter_count), verse));
            }
            if book.chapter_count == 1 && chap > 1 {
                return Some((1, chap));
            }
            return Some((chap.clamp(1, book.chapter_count), 1));
        }
    }

    if book.chapter_count == 1 {
        let num = parse_verse_number_token(single).or_else(|| parse_arabic_or_roman_num(single))?;
        if num > 1 {
            return Some((1, num));
        }
        return Some((1, 1));
    }

    let chap = parse_arabic_or_roman_num(single)?;
    Some((chap.clamp(1, book.chapter_count), 1))
}

fn parse_human_ref(input: &str, context: Option<(&str, u32)>) -> Option<VerseKey> {
    let lower_full = input.trim().to_ascii_lowercase();
    if lower_full.is_empty()
        || lower_full.contains("://")
        || lower_full.starts_with("http")
        || lower_full.starts_with("mailto:")
        || lower_full.starts_with("javascript:")
        || lower_full.starts_with('#')
    {
        return None;
    }

    for raw_seg in input.split(';') {
        let trimmed = raw_seg.trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '.')
        });
        if trimmed.is_empty() {
            continue;
        }
        let seg = strip_lead_in_prefix(trimmed);
        if seg.is_empty() {
            continue;
        }

        if let Some((ctx_book, ctx_chap)) = context {
            const VERSE_PREFIXES: &[&str] = &[
                "verses", "verse", "vers.", "vers", "ver.", "ver", "vv.", "vv", "vs.", "vs", "v.", "v",
            ];
            if let Some(rest) = match_relative_prefix(seg, VERSE_PREFIXES) {
                if let Some(book) = find_book(ctx_book) {
                    let v_tok = rest
                        .split(['-', '–', '—', ',', ';'])
                        .next()
                        .unwrap_or(rest)
                        .split_whitespace()
                        .next()
                        .unwrap_or("");
                    if let Some(verse) = parse_verse_number_token(v_tok) {
                        return Some(VerseKey::new(
                            book.name,
                            ctx_chap.max(1).clamp(1, book.chapter_count),
                            verse,
                        ));
                    }
                }
            }

            const CHAP_PREFIXES: &[&str] = &["chapter", "chap.", "chap", "ch.", "ch", "c."];
            if let Some(rest) = match_relative_prefix(seg, CHAP_PREFIXES) {
                if let Some(book) = find_book(ctx_book) {
                    if let Some((chap, verse)) = parse_chapter_verse_tail(rest, book) {
                        return Some(VerseKey::new(book.name, chap, verse));
                    }
                }
            }
        }

        let tokens: Vec<&str> = seg.split_whitespace().collect();
        if tokens.len() >= 2 {
            let max_k = tokens.len().saturating_sub(1).min(5);
            for k in (1..=max_k).rev() {
                let candidate = tokens[..k].join(" ");
                if let Some(book) = find_book(&candidate) {
                    let tail = tokens[k..].join(" ");
                    if let Some((chap, verse)) = parse_chapter_verse_tail(&tail, book) {
                        return Some(VerseKey::new(book.name, chap, verse));
                    }
                }
            }
        } else if tokens.len() == 1 {
            let tok = tokens[0];
            if let Some((digit_idx, _)) = tok.char_indices().skip(1).find(|(_, c)| c.is_ascii_digit()) {
                if let Some(book) = find_book(&tok[..digit_idx]) {
                    if let Some((chap, verse)) = parse_chapter_verse_tail(&tok[digit_idx..], book) {
                        return Some(VerseKey::new(book.name, chap, verse));
                    }
                }
            }
        }
    }

    None
}

fn decode_basic_entities(s: &str) -> String {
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
                    "ndash" | "mdash" => Some("-"),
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
            return Some(decode_basic_entities(val));
        }
    }
    None
}

fn extract_inner_text_until_close(
    rest: &str,
    close_tag_lower: &str,
    exact_gbf_close: Option<&str>,
) -> Option<String> {
    let mut limit = rest.len().min(256);
    while limit > 0 && !rest.is_char_boundary(limit) {
        limit -= 1;
    }
    let window = &rest[..limit];
    let close_pos = if let Some(gbf_close) = exact_gbf_close {
        window.find(gbf_close)?
    } else {
        let lower = window.to_ascii_lowercase();
        let needle = format!("</{}", close_tag_lower);
        let mut search_from = 0usize;
        loop {
            let rel = lower[search_from..].find(&needle)?;
            let pos = search_from + rel;
            let after_name = pos + needle.len();
            let valid_end = lower[after_name..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_whitespace());
            if valid_end {
                break pos;
            }
            search_from = after_name;
        }
    };

    let raw_inner = &window[..close_pos];
    let mut plain = String::with_capacity(raw_inner.len());
    let mut i = 0;
    while i < raw_inner.len() {
        if let Some(rel_lt) = raw_inner[i..].find('<') {
            plain.push_str(&raw_inner[i..i + rel_lt]);
            let after_lt = &raw_inner[i + rel_lt + 1..];
            if let Some(rel_gt) = find_tag_end(after_lt) {
                i = i + rel_lt + 1 + rel_gt + 1;
            } else {
                break;
            }
        } else {
            plain.push_str(&raw_inner[i..]);
            break;
        }
    }
    let decoded = decode_basic_entities(&plain);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn strip_trailing_empty_p(out: &mut String) -> bool {
    let trimmed_len = out.trim_end().len();
    if out[..trimmed_len].ends_with("<p>") {
        out.truncate(trimmed_len - 3);
        true
    } else {
        false
    }
}

fn close_tag_onto(out: &mut String, tag: &str) {
    if tag == "p" && strip_trailing_empty_p(out) {
        return;
    }
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn close_open_paragraph(out: &mut String, open_tags: &mut Vec<&'static str>) {
    if let Some(pos) = open_tags.iter().rposition(|t| *t == "p") {
        while open_tags.len() > pos {
            if let Some(popped) = open_tags.pop() {
                close_tag_onto(out, popped);
            }
        }
    }
}

/// Sanitizes SWORD commentary text (`OSIS`, `ThML`, `HTML`/`HTMLHREF`, `GBF`, `Plain`)
/// into safe, structured HTML suitable for WebKit rendering without external requests or scripts.
#[allow(dead_code)]
pub fn sanitize_commentary_markup(raw: &str, source_type: &str) -> String {
    sanitize_commentary_markup_with_context(raw, source_type, None)
}

fn sanitize_commentary_markup_with_context(
    raw: &str,
    source_type: &str,
    context: Option<(&str, u32)>,
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Limit extreme single-entry byte sizes to keep parser bounded
    let input = if trimmed.len() > MAX_SINGLE_ENTRY_BYTES {
        let mut cut = MAX_SINGLE_ENTRY_BYTES;
        while cut > 0 && !trimmed.is_char_boundary(cut) {
            cut -= 1;
        }
        &trimmed[..cut]
    } else {
        trimmed
    };

    if source_type.eq_ignore_ascii_case("plain") {
        return plain_text_to_html(input);
    }

    // 1. Strip dangerous tag blocks (<script>...</script>, <style>...</style>, <iframe>, <svg>, etc.)
    let cleaned = strip_dangerous_blocks(input);

    // 2. Walk `<...>` tokens, translating known SWORD/ThML/GBF/HTML tags into safe allowlisted HTML
    let mut out = String::with_capacity(cleaned.len() + 32);
    let mut open_tags: Vec<&'static str> = Vec::new();
    let mut has_block_tag = false;
    let mut cursor = 0usize;

    while let Some(rel_lt) = cleaned[cursor..].find('<') {
        let text_slice = &cleaned[cursor..cursor + rel_lt];
        append_escaped_text(&mut out, text_slice);

        let tag_start = cursor + rel_lt;
        let rest = &cleaned[tag_start + 1..];
        let Some(rel_gt) = find_tag_end(rest) else {
            // Unclosed `<` — escape rest as text
            append_escaped_text(&mut out, &cleaned[tag_start..]);
            cursor = cleaned.len();
            break;
        };

        let tag_inner = rest[..rel_gt].trim();
        cursor = tag_start + 1 + rel_gt + 1;
        let rest_after_tag = &cleaned[cursor..];

        if tag_inner.starts_with('!') || tag_inner.starts_with('?') {
            continue;
        }

        // GBF special closing markers use lowercase second letter: <Fb>, <Fi>, <Fo>, <Rf>, etc.
        if let Some(mapped) = map_sword_tag(tag_inner, rest_after_tag, context) {
            match mapped {
                MappedTag::Open(tag, attrs, is_block) => {
                    if is_block {
                        has_block_tag = true;
                        close_open_paragraph(&mut out, &mut open_tags);
                    }
                    if attrs.is_empty() {
                        out.push('<');
                        out.push_str(tag);
                        out.push('>');
                    } else {
                        out.push('<');
                        out.push_str(tag);
                        out.push(' ');
                        out.push_str(&attrs);
                        out.push('>');
                    }
                    open_tags.push(tag);
                }
                MappedTag::Close(tag) => {
                    // Only emit closing tag if a matching tag is open (prevents stray </p>/</div>)
                    if let Some(pos) = open_tags.iter().rposition(|t| *t == tag) {
                        while open_tags.len() > pos {
                            if let Some(popped) = open_tags.pop() {
                                close_tag_onto(&mut out, popped);
                            }
                        }
                    }
                }
                MappedTag::CloseHi => {
                    if let Some(pos) = open_tags.iter().rposition(|t| *t == "em" || *t == "strong") {
                        while open_tags.len() > pos {
                            if let Some(popped) = open_tags.pop() {
                                close_tag_onto(&mut out, popped);
                            }
                        }
                    }
                }
                MappedTag::SelfClosing(html, is_block) => {
                    if is_block {
                        has_block_tag = true;
                        close_open_paragraph(&mut out, &mut open_tags);
                    }
                    let suppress_heading_br = html == "<br>"
                        && !open_tags.iter().any(|t| *t == "p")
                        && {
                            let trimmed = out.trim_end();
                            trimmed.ends_with("</h4>")
                                || trimmed.ends_with("</h5>")
                                || trimmed.ends_with("</h6>")
                        };
                    if !suppress_heading_br {
                        out.push_str(html);
                    }
                }
            }
        }
    }

    if cursor < cleaned.len() {
        append_escaped_text(&mut out, &cleaned[cursor..]);
    }

    // Close any unclosed safe tags cleanly
    while let Some(popped) = open_tags.pop() {
        close_tag_onto(&mut out, popped);
    }

    let final_html = out.trim().to_string();
    if final_html.is_empty() {
        return String::new();
    }

    if !has_block_tag {
        // Convert double newlines in loosely tagged text into paragraphs
        let paras: Vec<String> = final_html
            .split("\n\n")
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .map(|p| format!("<p>{}</p>", p.replace('\n', "<br>")))
            .collect();
        if paras.is_empty() {
            String::new()
        } else {
            paras.join("\n")
        }
    } else {
        final_html
    }
}

fn plain_text_to_html(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n");
    let mut out = Vec::new();
    for para in normalized.split("\n\n") {
        let p = para.trim();
        if p.is_empty() {
            continue;
        }
        let mut escaped = String::with_capacity(p.len());
        append_escaped_text(&mut escaped, p);
        out.push(format!("<p>{}</p>", escaped.replace('\n', "<br>")));
    }
    out.join("\n")
}

/// Strips `<tag ...>...</tag>` blocks for dangerous tags (`script`, `style`, `iframe`, etc.).
fn strip_dangerous_blocks(input: &str) -> String {
    const DANGEROUS: &[&str] = &[
        "script", "style", "iframe", "object", "embed", "svg", "math", "form", "noscript",
    ];
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while cursor < input.len() {
        let Some(rel_lt) = lower[cursor..].find('<') else {
            out.push_str(&input[cursor..]);
            break;
        };
        let lt_pos = cursor + rel_lt;
        out.push_str(&input[cursor..lt_pos]);

        let rest_lower = &lower[lt_pos + 1..];
        let trimmed_start = rest_lower.trim_start();
        let matched_tag = DANGEROUS.iter().find(|&&tag| {
            trimmed_start.starts_with(tag)
                && trimmed_start[tag.len()..]
                    .chars()
                    .next()
                    .map_or(true, |c| c.is_whitespace() || c == '>' || c == '/')
        });

        if let Some(&tag) = matched_tag {
            let close_pat = format!("</{}", tag);
            if let Some(close_rel) = lower[lt_pos + 1..].find(&close_pat) {
                let after_close = lt_pos + 1 + close_rel + close_pat.len();
                if let Some(gt_rel) = lower[after_close..].find('>') {
                    cursor = after_close + gt_rel + 1;
                    continue;
                }
            }
            if let Some(gt_rel) = lower[lt_pos + 1..].find('>') {
                cursor = lt_pos + 1 + gt_rel + 1;
                continue;
            }
            break;
        } else {
            out.push('<');
            cursor = lt_pos + 1;
        }
    }

    out
}

fn find_tag_end(rest: &str) -> Option<usize> {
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

enum MappedTag {
    Open(&'static str, Cow<'static, str>, bool),
    Close(&'static str),
    CloseHi,
    SelfClosing(&'static str, bool),
}

fn map_sword_tag(
    raw_tag: &str,
    rest_after_tag: &str,
    context: Option<(&str, u32)>,
) -> Option<MappedTag> {
    // Handle exact GBF markers before general lowercasing
    match raw_tag {
        "CM" | "CM/" => return Some(MappedTag::SelfClosing("<br><br>", false)),
        "CL" | "CL/" => return Some(MappedTag::SelfClosing("<br>", false)),
        "FB" => return Some(MappedTag::Open("strong", Cow::Borrowed(""), false)),
        "Fb" => return Some(MappedTag::Close("strong")),
        "FI" => return Some(MappedTag::Open("em", Cow::Borrowed(""), false)),
        "Fi" => return Some(MappedTag::Close("em")),
        "FO" => return Some(MappedTag::Open("blockquote", Cow::Borrowed(""), true)),
        "Fo" => return Some(MappedTag::Close("blockquote")),
        "RF" => return Some(MappedTag::Open("span", Cow::Borrowed("class=\"com-note\""), false)),
        "Rf" => return Some(MappedTag::Close("span")),
        "RX" => {
            let resolved = extract_inner_text_until_close(rest_after_tag, "", Some("<Rx>"))
                .and_then(|inner| parse_scripture_reference(&inner, context));
            let attrs = match resolved {
                Some(vk) => Cow::Owned(format!("class=\"scripture-ref\" data-ref=\"{}\"", vk)),
                None => Cow::Borrowed("class=\"scripture-ref\""),
            };
            return Some(MappedTag::Open("span", attrs, false));
        }
        "Rx" => return Some(MappedTag::Close("span")),
        _ => {}
    }

    let is_closing = raw_tag.starts_with('/');
    let self_closing = raw_tag.ends_with('/');
    let body = raw_tag
        .trim_start_matches('/')
        .trim_end_matches('/')
        .trim();
    if body.is_empty() {
        return None;
    }

    let (name_raw, attrs_raw) = match body.find(char::is_whitespace) {
        Some(pos) => (&body[..pos], body[pos..].trim()),
        None => (body, ""),
    };
    let name = name_raw.to_ascii_lowercase();

    if self_closing {
        return match name.as_str() {
            "div" => {
                let div_type = extract_xml_attr(attrs_raw, "type").map(|t| t.to_ascii_lowercase());
                if matches!(div_type.as_deref(), Some("x-p" | "paragraph")) {
                    if extract_xml_attr(attrs_raw, "sID").is_some() {
                        Some(MappedTag::Open("p", Cow::Borrowed(""), true))
                    } else if extract_xml_attr(attrs_raw, "eID").is_some() {
                        Some(MappedTag::Close("p"))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            "p" => {
                if extract_xml_attr(attrs_raw, "sID").is_some() {
                    Some(MappedTag::Open("p", Cow::Borrowed(""), true))
                } else if extract_xml_attr(attrs_raw, "eID").is_some() {
                    Some(MappedTag::Close("p"))
                } else {
                    None
                }
            }
            "lb" => {
                let lb_type = extract_xml_attr(attrs_raw, "type").map(|t| t.to_ascii_lowercase());
                match lb_type.as_deref() {
                    Some("x-begin-paragraph") => Some(MappedTag::Open("p", Cow::Borrowed(""), true)),
                    Some("x-end-paragraph") => Some(MappedTag::Close("p")),
                    _ => Some(MappedTag::SelfClosing("<br>", false)),
                }
            }
            "lg" => {
                if extract_xml_attr(attrs_raw, "sID").is_some() {
                    Some(MappedTag::Open("blockquote", Cow::Borrowed(""), true))
                } else if extract_xml_attr(attrs_raw, "eID").is_some() {
                    Some(MappedTag::Close("blockquote"))
                } else {
                    None
                }
            }
            "l" => {
                if extract_xml_attr(attrs_raw, "eID").is_some() {
                    Some(MappedTag::SelfClosing("<br>", false))
                } else {
                    None
                }
            }
            "list" => {
                if extract_xml_attr(attrs_raw, "sID").is_some() {
                    Some(MappedTag::Open("ul", Cow::Borrowed(""), true))
                } else if extract_xml_attr(attrs_raw, "eID").is_some() {
                    Some(MappedTag::Close("ul"))
                } else {
                    None
                }
            }
            "item" => {
                if extract_xml_attr(attrs_raw, "sID").is_some() {
                    Some(MappedTag::Open("li", Cow::Borrowed(""), true))
                } else if extract_xml_attr(attrs_raw, "eID").is_some() {
                    Some(MappedTag::Close("li"))
                } else {
                    None
                }
            }
            "br" => Some(MappedTag::SelfClosing("<br>", false)),
            "hr" => Some(MappedTag::SelfClosing("<hr>", true)),
            _ => None,
        };
    }

    if is_closing {
        return match name.as_str() {
            "p" => Some(MappedTag::Close("p")),
            "div" => Some(MappedTag::Close("div")),
            "l" => Some(MappedTag::SelfClosing("<br>", false)),
            "title" | "h1" | "h2" | "h3" | "h4" => Some(MappedTag::Close("h4")),
            "h5" => Some(MappedTag::Close("h5")),
            "h6" => Some(MappedTag::Close("h6")),
            "b" | "strong" => Some(MappedTag::Close("strong")),
            "i" | "em" => Some(MappedTag::Close("em")),
            "u" => Some(MappedTag::Close("u")),
            "sup" => Some(MappedTag::Close("sup")),
            "sub" => Some(MappedTag::Close("sub")),
            "blockquote" | "lg" => Some(MappedTag::Close("blockquote")),
            "q" => Some(MappedTag::Close("q")),
            "ul" | "list" => Some(MappedTag::Close("ul")),
            "ol" => Some(MappedTag::Close("ol")),
            "li" | "item" => Some(MappedTag::Close("li")),
            "scripref" | "reference" | "a" | "note" | "span" => Some(MappedTag::Close("span")),
            "hi" => Some(MappedTag::CloseHi),
            _ => None,
        };
    }

    match name.as_str() {
        "p" => Some(MappedTag::Open("p", Cow::Borrowed(""), true)),
        "br" | "lb" => Some(MappedTag::SelfClosing("<br>", false)),
        "hr" => Some(MappedTag::SelfClosing("<hr>", true)),
        "div" => Some(MappedTag::Open("div", Cow::Borrowed("class=\"com-section\""), true)),
        "title" | "h1" | "h2" | "h3" | "h4" => Some(MappedTag::Open("h4", Cow::Borrowed(""), true)),
        "h5" => Some(MappedTag::Open("h5", Cow::Borrowed(""), true)),
        "h6" => Some(MappedTag::Open("h6", Cow::Borrowed(""), true)),
        "b" | "strong" => Some(MappedTag::Open("strong", Cow::Borrowed(""), false)),
        "i" | "em" => Some(MappedTag::Open("em", Cow::Borrowed(""), false)),
        "u" => Some(MappedTag::Open("u", Cow::Borrowed(""), false)),
        "sup" => Some(MappedTag::Open("sup", Cow::Borrowed(""), false)),
        "sub" => Some(MappedTag::Open("sub", Cow::Borrowed(""), false)),
        "blockquote" | "lg" => Some(MappedTag::Open("blockquote", Cow::Borrowed(""), true)),
        "q" => Some(MappedTag::Open("q", Cow::Borrowed(""), false)),
        "ul" | "list" => Some(MappedTag::Open("ul", Cow::Borrowed(""), true)),
        "ol" => Some(MappedTag::Open("ol", Cow::Borrowed(""), true)),
        "li" | "item" => Some(MappedTag::Open("li", Cow::Borrowed(""), true)),
        "scripref" | "reference" => {
            let resolved = extract_xml_attr(attrs_raw, "osisRef")
                .and_then(|v| parse_osis_ref(&v).or_else(|| parse_scripture_reference(&v, context)))
                .or_else(|| {
                    extract_xml_attr(attrs_raw, "parsed")
                        .and_then(|v| parse_thml_parsed_attr(&v))
                })
                .or_else(|| {
                    extract_xml_attr(attrs_raw, "passage")
                        .and_then(|v| parse_scripture_reference(&v, context))
                })
                .or_else(|| {
                    extract_xml_attr(attrs_raw, "href")
                        .and_then(|v| parse_scripture_href(&v, context))
                })
                .or_else(|| {
                    extract_inner_text_until_close(rest_after_tag, &name, None)
                        .and_then(|inner| parse_scripture_reference(&inner, context))
                });
            let attrs = match resolved {
                Some(vk) => Cow::Owned(format!("class=\"scripture-ref\" data-ref=\"{}\"", vk)),
                None => Cow::Borrowed("class=\"scripture-ref\""),
            };
            Some(MappedTag::Open("span", attrs, false))
        }
        "a" => {
            let resolved = extract_xml_attr(attrs_raw, "osisRef")
                .and_then(|v| parse_osis_ref(&v).or_else(|| parse_scripture_reference(&v, context)))
                .or_else(|| {
                    extract_xml_attr(attrs_raw, "parsed")
                        .and_then(|v| parse_thml_parsed_attr(&v))
                })
                .or_else(|| {
                    extract_xml_attr(attrs_raw, "passage")
                        .and_then(|v| parse_scripture_reference(&v, context))
                })
                .or_else(|| {
                    extract_xml_attr(attrs_raw, "href")
                        .and_then(|v| parse_scripture_href(&v, context))
                });
            let attrs = match resolved {
                Some(vk) => Cow::Owned(format!("class=\"scripture-ref\" data-ref=\"{}\"", vk)),
                None => Cow::Borrowed(""),
            };
            Some(MappedTag::Open("span", attrs, false))
        }
        "note" => Some(MappedTag::Open("span", Cow::Borrowed("class=\"com-note\""), false)),
        "span" => Some(MappedTag::Open("span", Cow::Borrowed(""), false)),
        "hi" => {
            let lower_attrs = attrs_raw.to_ascii_lowercase();
            if lower_attrs.contains("bold") {
                Some(MappedTag::Open("strong", Cow::Borrowed(""), false))
            } else {
                Some(MappedTag::Open("em", Cow::Borrowed(""), false))
            }
        }
        _ => None,
    }
}

/// Escapes raw text while preserving valid standard XML/HTML character entities (`&amp;`, `&#123;`, etc.).
fn append_escaped_text(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = text[i..].chars().next().unwrap();
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '&' => {
                if let Some(semi) = text[i..].find(';') {
                    let candidate = &text[i + 1..i + semi];
                    if is_valid_entity_name(candidate) {
                        out.push('&');
                        out.push_str(candidate);
                        out.push(';');
                        i += semi + 1;
                        continue;
                    }
                }
                out.push_str("&amp;");
            }
            _ => out.push(ch),
        }
        i += ch.len_utf8();
    }
}

fn is_valid_entity_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 10 {
        return false;
    }
    if let Some(hex) = s.strip_prefix("#x").or_else(|| s.strip_prefix("#X")) {
        return !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    if let Some(dec) = s.strip_prefix('#') {
        return !dec.is_empty() && dec.chars().all(|c| c.is_ascii_digit());
    }
    matches!(
        s,
        "amp" | "lt" | "gt" | "quot" | "apos" | "nbsp" | "ndash" | "mdash" | "lsquo" | "rsquo" | "ldquo" | "rdquo"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_zcom_module(
        root: &Path,
        mod_name: &str,
        entries: &[(usize, &str)],
        is_4byte: bool,
        triplet_prefix: char,
    ) {
        let modsd = root.join("mods.d");
        let data_dir = root.join("modules/comments/zcom").join(mod_name.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let drv = if is_4byte { "zCom4" } else { "zCom" };
        let conf = format!(
            "[{}]\nDataPath=./modules/comments/zcom/{}/\nModDrv={}\nSourceType=OSIS\nLang=en\nDescription=Test Commentary\n",
            mod_name,
            mod_name.to_ascii_lowercase(),
            drv
        );
        fs::write(modsd.join(format!("{}.conf", mod_name.to_ascii_lowercase())), conf).unwrap();

        // Build a single zlib-compressed block for NT slots
        let mut raw_block = Vec::new();
        let max_slot = entries.iter().map(|(i, _)| *i).max().unwrap_or(0) + 1;
        let rec_size = if is_4byte { 12 } else { 10 };
        let mut bzv = vec![0u8; max_slot * rec_size];

        // Avoid redundant copies for linked slots pointing to identical strings
        let mut placed: HashMap<&str, (u32, u32)> = HashMap::new();
        for &(slot_idx, text) in entries {
            let (off, len) = if let Some(&pair) = placed.get(text) {
                pair
            } else {
                let off = raw_block.len() as u32;
                let bytes = text.as_bytes();
                raw_block.extend_from_slice(bytes);
                let len = bytes.len() as u32;
                placed.insert(text, (off, len));
                (off, len)
            };

            let base = slot_idx * rec_size;
            bzv[base..base + 4].copy_from_slice(&0u32.to_le_bytes()); // block 0
            bzv[base + 4..base + 8].copy_from_slice(&off.to_le_bytes());
            if is_4byte {
                bzv[base + 8..base + 12].copy_from_slice(&len.to_le_bytes());
            } else {
                bzv[base + 8..base + 10].copy_from_slice(&(len as u16).to_le_bytes());
            }
        }

        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw_block).unwrap();
        let compressed = enc.finish().unwrap();

        let mut bzs = Vec::with_capacity(12);
        bzs.extend_from_slice(&0u32.to_le_bytes());
        bzs.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        bzs.extend_from_slice(&(raw_block.len() as u32).to_le_bytes());

        fs::write(data_dir.join(format!("nt.{}zs", triplet_prefix)), &bzs).unwrap();
        fs::write(data_dir.join(format!("nt.{}zv", triplet_prefix)), &bzv).unwrap();
        fs::write(data_dir.join(format!("nt.{}zz", triplet_prefix)), &compressed).unwrap();
    }

    #[test]
    fn sanitize_strips_scripts_and_keeps_safe_markup() {
        let dirty = "<p onclick=\"evil()\">In the <b>beginning</b>.<script>alert(1)</script><iframe src=\"x\">bad</iframe><reference osisRef=\"John.1.1\">John 1:1</reference></p>";
        let safe = sanitize_commentary_markup(dirty, "ThML");
        assert!(!safe.contains("<script"));
        assert!(!safe.contains("alert(1)"));
        assert!(!safe.contains("onclick"));
        assert!(!safe.contains("<iframe"));
        assert!(safe.contains("<p>In the <strong>beginning</strong>."));
        assert!(safe.contains("<span class=\"scripture-ref\" data-ref=\"John 1:1\">John 1:1</span>"));
    }

    #[test]
    fn sanitize_resolves_osis_thml_htmlhref_gbf_and_rejects_external_or_xss() {
        // OSIS single, continuation range, chapter-only, work prefix, grain, single-chapter, non-English text
        let osis = "<p>\
            <reference osisRef=\"John.1.1\">Jn 1:1</reference>, \
            <reference osisRef=\"Gen.18.10-Gen.18.14\">; 10-14</reference>, \
            <reference osisRef=\"Ps.33.9\">; 9</reference>, \
            <reference osisRef=\"Ps.23\">Ps 23</reference>, \
            <reference osisRef=\"Bible.KJV:Rom.8.28\">Rom 8:28</reference>, \
            <reference osisRef=\"Rom.4.17!b\">Rom 4:17b</reference>, \
            <reference osisRef=\"Jude.10\">Jude 10</reference>, \
            <reference osisRef=\"John.3.16\">Joh 3,16</reference>\
        </p>";
        let osis_out = sanitize_commentary_markup(osis, "OSIS");
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"John 1:1\">Jn 1:1</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"Genesis 18:10\">; 10-14</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"Psalms 33:9\">; 9</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"Psalms 23:1\">Ps 23</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"Romans 8:28\">Rom 8:28</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"Romans 4:17\">Rom 4:17b</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"Jude 1:10\">Jude 10</span>"));
        assert!(osis_out.contains("<span class=\"scripture-ref\" data-ref=\"John 3:16\">Joh 3,16</span>"));

        // ThML parsed, passage, attribute-less inner text, Roman numerals, relative refs with context
        let thml = "<p>\
            <scripRef parsed=\"|Rom|8|28|8|30\" passage=\"Rom 8:28-30\">Rom. viii. 28-30</scripRef>; \
            <scripRef passage=\"1 Cor 13:4-7\">1 Cor 13:4-7</scripRef>; \
            <scripRef><i>John iii. 16</i></scripRef>; \
            <scripRef>Rom 4:24b-25</scripRef>; \
            <scripRef>v. 16</scripRef>; \
            <scripRef>ch. 3:16</scripRef>; \
            <scripRef>; 10-14</scripRef>\
        </p>";
        let thml_out = sanitize_commentary_markup_with_context(thml, "ThML", Some(("John", 5)));
        assert!(thml_out.contains("<span class=\"scripture-ref\" data-ref=\"Romans 8:28\">Rom. viii. 28-30</span>"));
        assert!(thml_out.contains("<span class=\"scripture-ref\" data-ref=\"1 Corinthians 13:4\">1 Cor 13:4-7</span>"));
        assert!(thml_out.contains("<span class=\"scripture-ref\" data-ref=\"John 3:16\"><em>John iii. 16</em></span>"));
        assert!(thml_out.contains("<span class=\"scripture-ref\" data-ref=\"Romans 4:24\">Rom 4:24b-25</span>"));
        assert!(thml_out.contains("<span class=\"scripture-ref\" data-ref=\"John 5:16\">v. 16</span>"));
        assert!(thml_out.contains("<span class=\"scripture-ref\" data-ref=\"John 3:16\">ch. 3:16</span>"));
        assert!(thml_out.contains("<span class=\"scripture-ref\">; 10-14</span>"));
        assert!(!thml_out.contains("data-ref=\"John 5:10\""));

        // HTMLHREF & external link separation
        let htmlhref = "<p>\
            <a href=\"passagestudy.jsp?action=showRef&amp;type=scripRef&amp;value=John+3%3A16\">John 3:16</a> and \
            <a href=\"bible://Gen.1.1\">Gen 1:1</a> and \
            <a href=\"https://example.com/file.pdf\">External link</a>\
        </p>";
        let href_out = sanitize_commentary_markup(htmlhref, "HTMLHREF");
        assert!(href_out.contains("<span class=\"scripture-ref\" data-ref=\"John 3:16\">John 3:16</span>"));
        assert!(href_out.contains("<span class=\"scripture-ref\" data-ref=\"Genesis 1:1\">Gen 1:1</span>"));
        assert!(href_out.contains("<span>External link</span>"));
        assert!(!href_out.contains("https://example.com"));

        // GBF <RX>...<Rx>
        let gbf = "<RX>John 3:16<Rx>";
        let gbf_out = sanitize_commentary_markup(gbf, "GBF");
        assert!(gbf_out.contains("<span class=\"scripture-ref\" data-ref=\"John 3:16\">John 3:16</span>"));

        // XSS / attribute injection safety
        let xss = "<p>\
            <reference osisRef='John.3.16\" onclick=\"alert(1)'>John 3:16</reference>\
            <scripRef passage=\"John 3:16&quot; onmouseover=&quot;evil()\">x</scripRef>\
            <a href=\"javascript:alert(1)\">click</a>\
            <a href=\"https://evil.test/John.3.16\">evil</a>\
        </p>";
        let xss_out = sanitize_commentary_markup(xss, "OSIS");
        assert!(!xss_out.contains("onclick"));
        assert!(!xss_out.contains("onmouseover"));
        assert!(!xss_out.contains("alert(1)"));
        assert!(!xss_out.contains("javascript:"));
        assert!(xss_out.contains("<span>click</span>"));
        assert!(xss_out.contains("<span>evil</span>"));
    }

    #[test]
    fn parse_scripture_reference_covers_edge_cases() {
        assert_eq!(
            parse_scripture_reference("Gen.18.10-Gen.18.14", None),
            Some(VerseKey::new("Genesis", 18, 10))
        );
        assert_eq!(
            parse_scripture_reference("v. 16", Some(("John", 3))),
            Some(VerseKey::new("John", 3, 16))
        );
        assert_eq!(
            parse_scripture_reference("ch. 5:2", Some(("John", 3))),
            Some(VerseKey::new("John", 5, 2))
        );
        assert_eq!(parse_scripture_reference("; 10-14", Some(("Genesis", 1))), None);
        assert_eq!(parse_scripture_reference("is", None), None);
        assert_eq!(parse_scripture_reference("https://example.com/Gen.1.1", None), None);
    }

    #[test]
    fn sanitize_preserves_osis_milestoned_paragraphs_and_headings() {
        let king_comments = "<div annotateRef=\"Gen.1.3-Gen.1.5\" sID=\"gen36\" type=\"section\"/>\
            <div sID=\"gen37\" type=\"x-p\"/><title>The First Day</title><div eID=\"gen37\" type=\"x-p\"/> \
            <lb/><div sID=\"gen38\" type=\"x-p\"/>First paragraph.<div eID=\"gen38\" type=\"x-p\"/>\
            <div sID=\"gen39\" type=\"x-p\"/>Second paragraph.<div eID=\"gen39\" type=\"x-p\"/>";
        let out = sanitize_commentary_markup(king_comments, "OSIS");
        assert!(out.contains("<h4>The First Day</h4>"));
        assert!(out.contains("<p>First paragraph.</p>"));
        assert!(out.contains("<p>Second paragraph.</p>"));
        assert!(!out.contains("<p></p>"));
        assert!(!out.contains("<p><h4>"));
        assert!(!out.contains("</h4> <br>"));
        assert!(!out.contains("</h4><br>"));

        let outline = "<div sID=\"g1\" type=\"x-p\"/>1. Adam <lb/> 2. Enoch<div eID=\"g1\" type=\"x-p\"/>";
        assert_eq!(
            sanitize_commentary_markup(outline, "OSIS"),
            "<p>1. Adam <br> 2. Enoch</p>"
        );

        let p_milestones = "<p sID=\"p1\"/>Alpha<p eID=\"p1\"/><p sID=\"p2\"/>Beta<p eID=\"p2\"/>";
        assert_eq!(
            sanitize_commentary_markup(p_milestones, "OSIS"),
            "<p>Alpha</p><p>Beta</p>"
        );

        let lb_paras = "<lb type=\"x-begin-paragraph\"/>One<lb type=\"x-end-paragraph\"/>";
        assert_eq!(sanitize_commentary_markup(lb_paras, "OSIS"), "<p>One</p>");

        let poetry = "<lg sID=\"lg1\"/><l sID=\"l1\"/>Line 1<l eID=\"l1\"/><l sID=\"l2\"/>Line 2<l eID=\"l2\"/><lg eID=\"lg1\"/>";
        assert_eq!(
            sanitize_commentary_markup(poetry, "OSIS"),
            "<blockquote>Line 1<br>Line 2<br></blockquote>"
        );

        let empty_p = "<div sID=\"e1\" type=\"x-p\"/>   <div eID=\"e1\" type=\"x-p\"/>";
        assert_eq!(sanitize_commentary_markup(empty_p, "OSIS"), "");
    }

    #[test]
    fn zcom4_linked_range_and_chapter_intro_decoding() {
        let tmp = std::env::temp_dir().join(format!("spatha_test_zcom_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Standard KJV NT slot offsets:
        // slot 0 = module heading, slot 1 = testament heading, slot 2 = Matthew book heading,
        // slot 3 = Matthew 1 chapter intro (verse 0), slot 4 = Matthew 1:1, slot 5 = Matthew 1:2, slot 6 = Matthew 1:3
        let mod_name = format!("TestZCom_{}", std::process::id());
        let linked_text = "<p>Genealogy note covering verses 1 through 3.</p>";
        let entries = vec![
            (3usize, "<title>Chapter Overview</title><p>Introduction to Matthew 1.</p>"),
            (4usize, linked_text),
            (5usize, linked_text),
            (6usize, linked_text),
        ];
        write_test_zcom_module(&tmp, &mod_name, &entries, true, 'b');

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&mod_name));
        CommentaryDb::index_module(&mod_name, std::slice::from_ref(&tmp)).expect("index zCom4");

        let db = CommentaryDb::for_module(&mod_name).expect("open commentary db");
        let ch1 = db.get_chapter_entries("Matthew", 1);
        assert_eq!(ch1.len(), 2, "Expected chapter intro + 1 grouped range");
        assert_eq!(ch1[0].start_verse, 0);
        assert_eq!(ch1[0].end_verse, 0);
        assert!(ch1[0].html.contains("<h4>Chapter Overview</h4>"));

        assert_eq!(ch1[1].start_verse, 1);
        assert_eq!(ch1[1].end_verse, 3);
        assert!(ch1[1].html.contains("Genealogy note covering verses 1 through 3."));

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&mod_name));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn zcom_chapter_compressed_czs_decoding() {
        let tmp = std::env::temp_dir().join(format!("spatha_test_zcom_czs_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let mod_name = format!("TestZComCzs_{}", std::process::id());
        let entries = vec![(4usize, "<p>Chapter-compressed commentary entry on Matthew 1:1.</p>")];
        write_test_zcom_module(&tmp, &mod_name, &entries, false, 'c');

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&mod_name));
        CommentaryDb::index_module(&mod_name, std::slice::from_ref(&tmp)).expect("index zCom czs");

        let db = CommentaryDb::for_module(&mod_name).expect("open czs commentary db");
        let ch1 = db.get_chapter_entries("Matthew", 1);
        assert_eq!(ch1.len(), 1);
        assert_eq!(ch1[0].start_verse, 1);
        assert!(ch1[0].html.contains("Chapter-compressed commentary entry on Matthew 1:1."));

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&mod_name));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rawcom_decoding_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("spatha_test_rawcom_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let mod_name = format!("TestRawCom_{}", std::process::id());
        let modsd = tmp.join("mods.d");
        let data_dir = tmp.join("modules/comments/rawcom").join(mod_name.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let conf = format!(
            "[{}]\nDataPath=./modules/comments/rawcom/{}/\nModDrv=RawCom\nSourceType=Plain\nLang=en\nDescription=Raw Test\n",
            mod_name,
            mod_name.to_ascii_lowercase()
        );
        fs::write(modsd.join(format!("{}.conf", mod_name.to_ascii_lowercase())), conf).unwrap();

        // Slot 4 = Matt 1:1
        let text = "Plain commentary & insight\n\nSecond paragraph.";
        let data_bytes = text.as_bytes();
        let mut vss = vec![0u8; 6 * 6];
        let base = 4 * 6;
        vss[base..base + 4].copy_from_slice(&0u32.to_le_bytes());
        vss[base + 4..base + 6].copy_from_slice(&(data_bytes.len() as u16).to_le_bytes());
        fs::write(data_dir.join("nt"), data_bytes).unwrap();
        fs::write(data_dir.join("nt.vss"), &vss).unwrap();

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&mod_name));
        CommentaryDb::index_module(&mod_name, std::slice::from_ref(&tmp)).expect("index RawCom");
        let db = CommentaryDb::for_module(&mod_name).expect("open RawCom db");
        let ch1 = db.get_chapter_entries("Matthew", 1);
        assert_eq!(ch1.len(), 1);
        assert_eq!(ch1[0].start_verse, 1);
        assert_eq!(ch1[0].end_verse, 1);
        assert!(ch1[0].html.contains("<p>Plain commentary &amp; insight</p>"));
        assert!(ch1[0].html.contains("<p>Second paragraph.</p>"));

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&mod_name));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn encrypted_zcom_and_rawcom_decryption_roundtrip() {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        let tmp = std::env::temp_dir().join(format!(
            "spatha_test_enc_com_{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = fs::remove_dir_all(&tmp);

        // 1. Encrypted chapter-compressed zCom (.czs/.czv/.czz, like NETnotes)
        let zcom_mod = format!("EncZCom_{}", std::process::id());
        let modsd = tmp.join("mods.d");
        let zcom_dir = tmp.join("modules/comments/zcom").join(zcom_mod.to_ascii_lowercase());
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&zcom_dir).unwrap();

        let base_key = "ComSecret-Key1-Key2";
        let personalized = SWCipher::personalize(&format!("SEED-{}", base_key), true);
        let cipher = SWCipher::new(base_key);

        let note_html = "<p>Note on Matthew 1:1 genealogy.</p>";
        let raw_block = note_html.as_bytes();
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw_block).unwrap();
        let compressed = enc.finish().unwrap();
        let encrypted_block = cipher.encrypt_block(&compressed);

        let mut czs = Vec::with_capacity(12);
        czs.extend_from_slice(&0u32.to_le_bytes());
        czs.extend_from_slice(&(encrypted_block.len() as u32).to_le_bytes());
        czs.extend_from_slice(&(raw_block.len() as u32).to_le_bytes());

        let mut czv = vec![0u8; 5 * 10];
        czv[4 * 10..4 * 10 + 4].copy_from_slice(&0u32.to_le_bytes());
        czv[4 * 10 + 4..4 * 10 + 8].copy_from_slice(&0u32.to_le_bytes());
        czv[4 * 10 + 8..4 * 10 + 10].copy_from_slice(&(raw_block.len() as u16).to_le_bytes());

        fs::write(zcom_dir.join("nt.czs"), &czs).unwrap();
        fs::write(zcom_dir.join("nt.czv"), &czv).unwrap();
        fs::write(zcom_dir.join("nt.czz"), &encrypted_block).unwrap();

        let zcom_conf_path = modsd.join(format!("{}.conf", zcom_mod.to_ascii_lowercase()));
        let locked_zcom_conf = format!(
            "[{}]\nDataPath=./modules/comments/zcom/{}/\nModDrv=zCom\nSourceType=ThML\nEncoding=UTF-8\nCipherKey=\nLang=en\n",
            zcom_mod,
            zcom_mod.to_ascii_lowercase()
        );
        fs::write(&zcom_conf_path, &locked_zcom_conf).unwrap();
        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&zcom_mod));

        // Locked fails
        assert!(CommentaryDb::index_module(&zcom_mod, std::slice::from_ref(&tmp)).is_err());

        // Wrong key fails
        fs::write(&zcom_conf_path, locked_zcom_conf.replace("CipherKey=", "CipherKey=BadComKey")).unwrap();
        assert!(CommentaryDb::index_module(&zcom_mod, std::slice::from_ref(&tmp)).is_err());
        assert!(!CommentaryDb::db_path_for_module(&zcom_mod).exists());

        // Valid personalized key succeeds
        fs::write(
            &zcom_conf_path,
            locked_zcom_conf.replace("CipherKey=", &format!("CipherKey={}", personalized)),
        )
        .unwrap();
        CommentaryDb::reindex_module(&zcom_mod, std::slice::from_ref(&tmp)).expect("zCom decrypts");
        let zdb = CommentaryDb::for_module(&zcom_mod).expect("open decrypted zCom db");
        let ch1 = zdb.get_chapter_entries("Matthew", 1);
        assert_eq!(ch1.len(), 1);
        assert!(ch1[0].html.contains("Note on Matthew 1:1 genealogy."));

        // 2. Encrypted RawCom
        let raw_mod = format!("EncRawCom_{}", std::process::id());
        let raw_dir = tmp.join("modules/comments/rawcom").join(raw_mod.to_ascii_lowercase());
        fs::create_dir_all(&raw_dir).unwrap();
        let raw_key = "RawCommentaryKey";
        let raw_cipher = SWCipher::new(raw_key);
        let raw_note = "Encrypted plain commentary insight.";
        let enc_raw = raw_cipher.encrypt_block(raw_note.as_bytes());
        let mut vss = vec![0u8; 5 * 6];
        vss[4 * 6..4 * 6 + 4].copy_from_slice(&0u32.to_le_bytes());
        vss[4 * 6 + 4..4 * 6 + 6].copy_from_slice(&(enc_raw.len() as u16).to_le_bytes());
        fs::write(raw_dir.join("nt"), &enc_raw).unwrap();
        fs::write(raw_dir.join("nt.vss"), &vss).unwrap();

        let raw_conf_path = modsd.join(format!("{}.conf", raw_mod.to_ascii_lowercase()));
        let locked_raw_conf = format!(
            "[{}]\nDataPath=./modules/comments/rawcom/{}/\nModDrv=RawCom\nSourceType=Plain\nEncoding=UTF-8\nCipherKey=\nLang=en\n",
            raw_mod,
            raw_mod.to_ascii_lowercase()
        );
        fs::write(&raw_conf_path, &locked_raw_conf).unwrap();
        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&raw_mod));

        let md_raw = find_sword_module_data(&raw_mod, std::slice::from_ref(&tmp)).unwrap();
        assert!(crate::backend::cipher::verify_module_cipher_key(&md_raw, "WrongRaw").is_err());
        assert!(crate::backend::cipher::verify_module_cipher_key(&md_raw, raw_key).is_ok());

        fs::write(
            &raw_conf_path,
            locked_raw_conf.replace("CipherKey=", &format!("CipherKey={}", raw_key)),
        )
        .unwrap();
        CommentaryDb::reindex_module(&raw_mod, std::slice::from_ref(&tmp)).expect("RawCom decrypts");
        let rdb = CommentaryDb::for_module(&raw_mod).expect("open decrypted RawCom db");
        let rch1 = rdb.get_chapter_entries("Matthew", 1);
        assert_eq!(rch1.len(), 1);
        assert!(rch1[0].html.contains(raw_note));

        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&zcom_mod));
        let _ = fs::remove_file(CommentaryDb::db_path_for_module(&raw_mod));
        let _ = fs::remove_dir_all(&tmp);
    }
}
