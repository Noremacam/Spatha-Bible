use rusqlite::{params, Connection, Result};
use std::fs;
use std::path::PathBuf;
use tracing::{error, info};

use super::backup::{BackupBookmark, BackupError, BackupFile, BackupNote, BACKUP_FORMAT, BACKUP_VERSION};
use super::verse_key::VerseKey;

pub const BOOKMARK_COLORS: &[(&str, &str)] = &[
    ("yellow", "Yellow"),
    ("cyan", "Cyan"),
    ("purple", "Purple"),
    ("red", "Red"),
    ("green", "Green"),
];

pub fn normalize_bookmark_color(color: &str) -> &'static str {
    match color.trim().to_lowercase().as_str() {
        "cyan" => "cyan",
        "purple" => "purple",
        "red" => "red",
        "green" => "green",
        _ => "yellow",
    }
}

pub fn next_bookmark_color(current: Option<&str>) -> Option<&'static str> {
    match current {
        None => BOOKMARK_COLORS.first().map(|(id, _)| *id),
        Some(color) => {
            let norm = normalize_bookmark_color(color);
            match BOOKMARK_COLORS.iter().position(|(id, _)| *id == norm) {
                Some(idx) if idx + 1 < BOOKMARK_COLORS.len() => Some(BOOKMARK_COLORS[idx + 1].0),
                _ => None,
            }
        }
    }
}

pub fn parse_bookmark_year_month(created_at: &str) -> (i32, u32, String) {
    let date_part = created_at
        .split(|c: char| c.is_whitespace() || c == 'T')
        .next()
        .unwrap_or(created_at);
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.len() >= 2 {
        if let (Ok(year), Ok(month)) = (parts[0].parse::<i32>(), parts[1].parse::<u32>()) {
            if let Some(label) = crate::i18n::format_month_year(month, year) {
                return (year, month, label);
            }
        }
    }
    (0, 0, crate::i18n::tr("Unknown Date"))
}

pub fn format_bookmark_short_date(created_at: &str) -> String {
    let date_part = created_at
        .split(|c: char| c.is_whitespace() || c == 'T')
        .next()
        .unwrap_or(created_at)
        .trim();
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.len() >= 3 {
        if let (Ok(year), Ok(month), Ok(day)) = (
            parts[0].parse::<i32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            if (1..=31).contains(&day) {
                if let Some(label) = crate::i18n::format_short_date(day, month, year) {
                    return label;
                }
            }
        }
    }
    if !date_part.is_empty() {
        date_part.to_string()
    } else {
        crate::i18n::tr("Unknown Date")
    }
}

#[derive(Debug, Clone)]
pub struct Bookmark {
    pub id: i64,
    pub name: String,
    pub verse_key: VerseKey,
    pub color: String,
    pub created_at: String,
}

pub fn strip_markup(markup: &str) -> String {
    let mut plain = String::with_capacity(markup.len());
    let mut in_tag = false;
    let mut chars = markup.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            in_tag = true;
        } else if c == '>' && in_tag {
            in_tag = false;
        } else if !in_tag {
            if c == '&' {
                let mut entity = String::new();
                while let Some(&next_c) = chars.peek() {
                    if next_c == ';' {
                        chars.next();
                        break;
                    } else if next_c.is_alphanumeric() || next_c == '#' {
                        entity.push(chars.next().unwrap());
                    } else {
                        break;
                    }
                }
                match entity.as_str() {
                    "amp" => plain.push('&'),
                    "lt" => plain.push('<'),
                    "gt" => plain.push('>'),
                    "quot" => plain.push('"'),
                    "apos" => plain.push('\''),
                    _ => {
                        plain.push('&');
                        plain.push_str(&entity);
                    }
                }
            } else {
                plain.push(c);
            }
        }
    }
    plain
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct VerseNote {
    pub id: i64,
    pub verse_key: VerseKey,
    pub content: String,
    pub plain_text: String,
    pub updated_at: String,
}

/// What importing a backup would do, before anything is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportPreview {
    /// Items for verses that have no existing bookmark / note.
    pub new_items: usize,
    /// Items that would replace a different existing bookmark / note.
    pub conflicts: usize,
    /// Items identical to what already exists.
    pub unchanged: usize,
}

/// How many items an import actually wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportSummary {
    pub bookmarks: usize,
    pub notes: usize,
}

#[derive(Debug)]
pub struct UserDataManager {
    db_path: PathBuf,
}

impl Default for UserDataManager {
    fn default() -> Self {
        Self::new()
    }
}

impl UserDataManager {
    pub fn new() -> Self {
        let base_dir = glib::user_data_dir().join("spatha");
        let _ = fs::create_dir_all(&base_dir);
        Self::new_with_path(base_dir.join("userdata.db"))
    }

    pub fn new_with_path(db_path: PathBuf) -> Self {
        let mgr = Self { db_path };
        mgr.init_db();
        mgr
    }

    fn get_connection(&self) -> Result<Connection> {
        Connection::open(&self.db_path)
    }

    fn init_db(&self) {
        if let Ok(conn) = self.get_connection() {
            let res = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS bookmarks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    book TEXT NOT NULL,
                    chapter INTEGER NOT NULL,
                    verse INTEGER NOT NULL,
                    color TEXT NOT NULL DEFAULT 'yellow',
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
                );

                -- Clean up existing duplicate bookmarks on startup, keeping the newest entry (highest id)
                DELETE FROM bookmarks
                WHERE id NOT IN (
                    SELECT MAX(id)
                    FROM bookmarks
                    GROUP BY book, chapter, verse
                );

                -- Enforce unique constraint so duplicate bookmarks cannot be created
                CREATE UNIQUE INDEX IF NOT EXISTS idx_bookmarks_unique_verse
                ON bookmarks (book, chapter, verse);

                CREATE TABLE IF NOT EXISTS notes (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    book TEXT NOT NULL,
                    chapter INTEGER NOT NULL,
                    verse INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    plain_text TEXT NOT NULL DEFAULT '',
                    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    UNIQUE(book, chapter, verse)
                );

                CREATE TABLE IF NOT EXISTS highlights (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    book TEXT NOT NULL,
                    chapter INTEGER NOT NULL,
                    verse INTEGER NOT NULL,
                    color TEXT NOT NULL,
                    UNIQUE(book, chapter, verse)
                );

                CREATE TABLE IF NOT EXISTS history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    book TEXT NOT NULL,
                    chapter INTEGER NOT NULL,
                    verse INTEGER NOT NULL,
                    viewed_at DATETIME DEFAULT CURRENT_TIMESTAMP
                );

                CREATE TABLE IF NOT EXISTS navigation_history (
                    pane TEXT NOT NULL,
                    position INTEGER NOT NULL,
                    book TEXT NOT NULL,
                    chapter INTEGER NOT NULL,
                    verse INTEGER NOT NULL,
                    PRIMARY KEY (pane, position)
                );

                CREATE TABLE IF NOT EXISTS navigation_history_state (
                    pane TEXT PRIMARY KEY,
                    cursor INTEGER NOT NULL
                );"
            );

            // Migrate existing databases that were created before the color column was added
            let _ = conn.execute(
                "ALTER TABLE bookmarks ADD COLUMN color TEXT NOT NULL DEFAULT 'yellow'",
                [],
            );

            // Migrate existing notes table to add plain_text column if missing
            let _ = conn.execute(
                "ALTER TABLE notes ADD COLUMN plain_text TEXT NOT NULL DEFAULT ''",
                [],
            );
            let _ = conn.execute(
                "UPDATE notes SET plain_text = content WHERE plain_text = '' AND length(trim(content)) > 0",
                [],
            );

            if let Err(e) = res {
                error!("Failed to initialize UserData SQLite tables: {}", e);
            } else {
                info!("UserData SQLite database initialized at {:?}", self.db_path);
            }
        }
    }

    pub fn add_bookmark(&self, name: &str, vk: &VerseKey) -> bool {
        self.add_bookmark_with_color(name, vk, "yellow")
    }

    pub fn add_bookmark_with_color(&self, name: &str, vk: &VerseKey, color: &str) -> bool {
        let normalized = normalize_bookmark_color(color);
        if let Ok(conn) = self.get_connection() {
            let res = conn.execute(
                "INSERT INTO bookmarks (name, book, chapter, verse, color) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(book, chapter, verse) DO UPDATE SET name = excluded.name, color = excluded.color, created_at = CURRENT_TIMESTAMP",
                params![name, vk.book, vk.chapter, vk.verse, normalized],
            );
            res.is_ok()
        } else {
            false
        }
    }

    pub fn add_bookmark_with_date(&self, name: &str, vk: &VerseKey, color: &str, created_at: &str) -> bool {
        let normalized = normalize_bookmark_color(color);
        if let Ok(conn) = self.get_connection() {
            let res = conn.execute(
                "INSERT INTO bookmarks (name, book, chapter, verse, color, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(book, chapter, verse) DO UPDATE SET name = excluded.name, color = excluded.color, created_at = excluded.created_at",
                params![name, vk.book, vk.chapter, vk.verse, normalized, created_at],
            );
            res.is_ok()
        } else {
            false
        }
    }

    pub fn update_bookmark_color(&self, id: i64, color: &str) -> bool {
        let normalized = normalize_bookmark_color(color);
        if let Ok(conn) = self.get_connection() {
            conn.execute(
                "UPDATE bookmarks SET color = ?1 WHERE id = ?2",
                params![normalized, id],
            )
            .is_ok()
        } else {
            false
        }
    }

    pub fn get_bookmarks(&self) -> Vec<Bookmark> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare("SELECT id, name, book, chapter, verse, color, created_at FROM bookmarks ORDER BY id DESC") {
                let rows = stmt.query_map([], |row| {
                    let id: i64 = row.get(0)?;
                    let name: String = row.get(1)?;
                    let book: String = row.get(2)?;
                    let chapter: u32 = row.get(3)?;
                    let verse: u32 = row.get(4)?;
                    let raw_color: String = row.get::<_, String>(5).unwrap_or_else(|_| "yellow".to_string());
                    let created_at: String = row.get(6)?;
                    Ok(Bookmark {
                        id,
                        name,
                        verse_key: VerseKey::new(&book, chapter, verse),
                        color: normalize_bookmark_color(&raw_color).to_string(),
                        created_at,
                    })
                });

                if let Ok(rows) = rows {
                    for b in rows.flatten() {
                        list.push(b);
                    }
                }
            }
        }
        list
    }

    pub fn delete_bookmark(&self, id: i64) -> bool {
        if let Ok(conn) = self.get_connection() {
            conn.execute("DELETE FROM bookmarks WHERE id = ?1", params![id]).is_ok()
        } else {
            false
        }
    }

    pub fn get_bookmark_for_verse(&self, vk: &VerseKey) -> Option<Bookmark> {
        let conn = self.get_connection().ok()?;
        conn.query_row(
            "SELECT id, name, book, chapter, verse, color, created_at
             FROM bookmarks
             WHERE book = ?1 AND chapter = ?2 AND verse = ?3
             ORDER BY id DESC LIMIT 1",
            params![vk.book, vk.chapter, vk.verse],
            |row| {
                let id: i64 = row.get(0)?;
                let name: String = row.get(1)?;
                let book: String = row.get(2)?;
                let chapter: u32 = row.get(3)?;
                let verse: u32 = row.get(4)?;
                let raw_color: String =
                    row.get::<_, String>(5).unwrap_or_else(|_| "yellow".to_string());
                let created_at: String = row.get(6)?;
                Ok(Bookmark {
                    id,
                    name,
                    verse_key: VerseKey::new(&book, chapter, verse),
                    color: normalize_bookmark_color(&raw_color).to_string(),
                    created_at,
                })
            },
        )
        .ok()
    }

    pub fn delete_bookmark_for_verse(&self, vk: &VerseKey) -> bool {
        if let Some(bm) = self.get_bookmark_for_verse(vk) {
            self.delete_bookmark(bm.id)
        } else {
            false
        }
    }

    pub fn save_note(&self, vk: &VerseKey, content: &str) -> bool {
        let plain_text = strip_markup(content);
        if let Ok(conn) = self.get_connection() {
            let res = conn.execute(
                "INSERT INTO notes (book, chapter, verse, content, plain_text, updated_at) 
                 VALUES (?1, ?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)
                 ON CONFLICT(book, chapter, verse) 
                 DO UPDATE SET content = excluded.content, plain_text = excluded.plain_text, updated_at = CURRENT_TIMESTAMP",
                params![vk.book, vk.chapter, vk.verse, content, plain_text],
            );
            res.is_ok()
        } else {
            false
        }
    }

    pub fn save_note_with_timestamp(&self, vk: &VerseKey, content: &str, updated_at: &str) -> bool {
        let plain_text = strip_markup(content);
        if let Ok(conn) = self.get_connection() {
            let res = conn.execute(
                "INSERT INTO notes (book, chapter, verse, content, plain_text, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(book, chapter, verse)
                 DO UPDATE SET content = excluded.content, plain_text = excluded.plain_text, updated_at = excluded.updated_at",
                params![vk.book, vk.chapter, vk.verse, content, plain_text, updated_at],
            );
            res.is_ok()
        } else {
            false
        }
    }

    pub fn delete_note(&self, vk: &VerseKey) -> bool {
        if let Ok(conn) = self.get_connection() {
            conn.execute(
                "DELETE FROM notes WHERE book = ?1 AND chapter = ?2 AND verse = ?3",
                params![vk.book, vk.chapter, vk.verse],
            )
            .is_ok()
        } else {
            false
        }
    }

    pub fn get_note(&self, vk: &VerseKey) -> Option<String> {
        if let Ok(conn) = self.get_connection() {
            conn.query_row(
                "SELECT content FROM notes WHERE book = ?1 AND chapter = ?2 AND verse = ?3",
                params![vk.book, vk.chapter, vk.verse],
                |row| row.get(0),
            ).ok()
        } else {
            None
        }
    }

    pub fn get_note_detailed(&self, vk: &VerseKey) -> Option<VerseNote> {
        let conn = self.get_connection().ok()?;
        conn.query_row(
            "SELECT id, book, chapter, verse, content, plain_text, updated_at
             FROM notes
             WHERE book = ?1 AND chapter = ?2 AND verse = ?3 AND length(trim(content)) > 0",
            params![vk.book, vk.chapter, vk.verse],
            |row| {
                let id: i64 = row.get(0)?;
                let book_str: String = row.get(1)?;
                let ch: u32 = row.get(2)?;
                let verse: u32 = row.get(3)?;
                let content: String = row.get(4)?;
                let raw_plain: String = row.get::<_, String>(5).unwrap_or_default();
                let updated_at: String = row.get(6)?;
                let plain_text = if raw_plain.is_empty() {
                    strip_markup(&content)
                } else {
                    raw_plain
                };
                Ok(VerseNote {
                    id,
                    verse_key: VerseKey::new(&book_str, ch, verse),
                    content,
                    plain_text,
                    updated_at,
                })
            },
        )
        .ok()
    }

    pub fn get_bookmarked_verses(&self, book: &str, chapter: u32) -> Vec<u32> {
        self.get_bookmarked_verses_with_colors(book, chapter)
            .into_iter()
            .map(|(v, _)| v)
            .collect()
    }

    pub fn get_bookmarked_verses_with_colors(&self, book: &str, chapter: u32) -> Vec<(u32, String)> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare("SELECT verse, color FROM bookmarks WHERE book = ?1 AND chapter = ?2 ORDER BY verse ASC") {
                let rows = stmt.query_map(params![book, chapter], |row| {
                    let v: u32 = row.get(0)?;
                    let c: String = row.get::<_, String>(1).unwrap_or_else(|_| "yellow".to_string());
                    Ok((v, normalize_bookmark_color(&c).to_string()))
                });
                if let Ok(rows) = rows {
                    for item in rows.flatten() {
                        list.push(item);
                    }
                }
            }
        }
        list
    }

    pub fn get_verses_with_notes(&self, book: &str, chapter: u32) -> Vec<u32> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare("SELECT verse FROM notes WHERE book = ?1 AND chapter = ?2 AND length(trim(content)) > 0 ORDER BY verse ASC") {
                let rows = stmt.query_map(params![book, chapter], |row| row.get(0));
                if let Ok(rows) = rows {
                    for v in rows.flatten() {
                        list.push(v);
                    }
                }
            }
        }
        list
    }

    pub fn get_chapter_notes(&self, book: &str, chapter: u32) -> Vec<(u32, String)> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT verse, content FROM notes WHERE book = ?1 AND chapter = ?2 AND length(trim(content)) > 0 ORDER BY verse ASC",
            ) {
                let rows = stmt.query_map(params![book, chapter], |row| {
                    let verse: u32 = row.get(0)?;
                    let content: String = row.get(1)?;
                    Ok((verse, content))
                });
                if let Ok(rows) = rows {
                    for item in rows.flatten() {
                        list.push(item);
                    }
                }
            }
        }
        list
    }

    pub fn get_book_notes(&self, book: &str) -> Vec<(u32, u32, String)> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT chapter, verse, content FROM notes WHERE book = ?1 AND length(trim(content)) > 0 ORDER BY chapter ASC, verse ASC",
            ) {
                let rows = stmt.query_map(params![book], |row| {
                    let chapter: u32 = row.get(0)?;
                    let verse: u32 = row.get(1)?;
                    let content: String = row.get(2)?;
                    Ok((chapter, verse, content))
                });
                if let Ok(rows) = rows {
                    for item in rows.flatten() {
                        list.push(item);
                    }
                }
            }
        }
        list
    }

    pub fn get_total_note_count(&self) -> usize {
        if let Ok(conn) = self.get_connection() {
            if let Ok(count) = conn.query_row(
                "SELECT COUNT(*) FROM notes WHERE length(trim(content)) > 0",
                [],
                |row| row.get::<_, i64>(0),
            ) {
                return count.max(0) as usize;
            }
        }
        0
    }

    pub fn get_books_with_notes(&self) -> Vec<(String, u32)> {
        let mut counts = std::collections::HashMap::<String, u32>::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT book, COUNT(*) FROM notes WHERE length(trim(content)) > 0 GROUP BY book",
            ) {
                let rows = stmt.query_map([], |row| {
                    let book: String = row.get(0)?;
                    let count: u32 = row.get(1)?;
                    Ok((book, count))
                });
                if let Ok(rows) = rows {
                    for (book, count) in rows.flatten() {
                        counts.insert(book, count);
                    }
                }
            }
        }

        let mut ordered = Vec::new();
        for b in super::verse_key::BIBLE_BOOKS {
            if let Some(count) = counts.remove(b.name) {
                ordered.push((b.name.to_string(), count));
            }
        }
        // Any remaining custom book names sorted alphabetically
        let mut extra: Vec<(String, u32)> = counts.into_iter().collect();
        extra.sort_by(|a, b| a.0.cmp(&b.0));
        ordered.extend(extra);
        ordered
    }

    pub fn get_chapters_with_notes(&self, book: &str) -> Vec<(u32, u32)> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT chapter, COUNT(*) FROM notes WHERE book = ?1 AND length(trim(content)) > 0 GROUP BY chapter ORDER BY chapter ASC",
            ) {
                let rows = stmt.query_map(params![book], |row| {
                    let chapter: u32 = row.get(0)?;
                    let count: u32 = row.get(1)?;
                    Ok((chapter, count))
                });
                if let Ok(rows) = rows {
                    for item in rows.flatten() {
                        list.push(item);
                    }
                }
            }
        }
        list
    }

    pub fn get_chapter_notes_detailed(&self, book: &str, chapter: u32) -> Vec<VerseNote> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, book, chapter, verse, content, plain_text, updated_at FROM notes WHERE book = ?1 AND chapter = ?2 AND length(trim(content)) > 0 ORDER BY verse ASC",
            ) {
                let rows = stmt.query_map(params![book, chapter], |row| {
                    let id: i64 = row.get(0)?;
                    let book_str: String = row.get(1)?;
                    let ch: u32 = row.get(2)?;
                    let verse: u32 = row.get(3)?;
                    let content: String = row.get(4)?;
                    let raw_plain: String = row.get::<_, String>(5).unwrap_or_default();
                    let updated_at: String = row.get(6)?;
                    let plain_text = if raw_plain.is_empty() {
                        strip_markup(&content)
                    } else {
                        raw_plain
                    };
                    Ok(VerseNote {
                        id,
                        verse_key: VerseKey::new(&book_str, ch, verse),
                        content,
                        plain_text,
                        updated_at,
                    })
                });
                if let Ok(rows) = rows {
                    for item in rows.flatten() {
                        list.push(item);
                    }
                }
            }
        }
        list
    }

    pub fn get_all_notes_by_date(&self, ascending: bool) -> Vec<VerseNote> {
        let mut list = Vec::new();
        let sql = if ascending {
            "SELECT id, book, chapter, verse, content, plain_text, updated_at FROM notes WHERE length(trim(content)) > 0 ORDER BY updated_at ASC, id ASC"
        } else {
            "SELECT id, book, chapter, verse, content, plain_text, updated_at FROM notes WHERE length(trim(content)) > 0 ORDER BY updated_at DESC, id DESC"
        };
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare(sql) {
                let rows = stmt.query_map([], |row| {
                    let id: i64 = row.get(0)?;
                    let book_str: String = row.get(1)?;
                    let ch: u32 = row.get(2)?;
                    let verse: u32 = row.get(3)?;
                    let content: String = row.get(4)?;
                    let raw_plain: String = row.get::<_, String>(5).unwrap_or_default();
                    let updated_at: String = row.get(6)?;
                    let plain_text = if raw_plain.is_empty() {
                        strip_markup(&content)
                    } else {
                        raw_plain
                    };
                    Ok(VerseNote {
                        id,
                        verse_key: VerseKey::new(&book_str, ch, verse),
                        content,
                        plain_text,
                        updated_at,
                    })
                });
                if let Ok(rows) = rows {
                    for item in rows.flatten() {
                        list.push(item);
                    }
                }
            }
        }
        list
    }

    pub fn search_notes(&self, query: &str, sort_by_date: bool, date_ascending: bool) -> Vec<VerseNote> {
        let q = query.trim().to_lowercase();
        let all_notes = self.get_all_notes_by_date(date_ascending);
        let mut matched: Vec<VerseNote> = if q.is_empty() {
            all_notes
        } else {
            let terms: Vec<&str> = q.split_whitespace().collect();
            all_notes
                .into_iter()
                .filter(|n| {
                    let text_lower = if !n.plain_text.is_empty() {
                        n.plain_text.to_lowercase()
                    } else {
                        strip_markup(&n.content).to_lowercase()
                    };
                    let ref_lower =
                        format!("{} {}", n.verse_key, n.verse_key.display_label()).to_lowercase();
                    terms
                        .iter()
                        .all(|t| text_lower.contains(t) || ref_lower.contains(t))
                })
                .collect()
        };

        if !sort_by_date {
            matched.sort_by(|a, b| {
                let idx_a = super::verse_key::BIBLE_BOOKS
                    .iter()
                    .position(|bk| bk.name == a.verse_key.book)
                    .unwrap_or(usize::MAX);
                let idx_b = super::verse_key::BIBLE_BOOKS
                    .iter()
                    .position(|bk| bk.name == b.verse_key.book)
                    .unwrap_or(usize::MAX);
                idx_a
                    .cmp(&idx_b)
                    .then_with(|| a.verse_key.book.cmp(&b.verse_key.book))
                    .then_with(|| a.verse_key.chapter.cmp(&b.verse_key.chapter))
                    .then_with(|| a.verse_key.verse.cmp(&b.verse_key.verse))
            });
        }
        matched
    }

    pub fn add_history(&self, vk: &VerseKey) {
        if let Ok(conn) = self.get_connection() {
            let _ = conn.execute(
                "INSERT INTO history (book, chapter, verse) VALUES (?1, ?2, ?3)",
                params![vk.book, vk.chapter, vk.verse],
            );
        }
    }

    pub fn get_recent_history(&self, limit: usize) -> Vec<VerseKey> {
        let mut list = Vec::new();
        if let Ok(conn) = self.get_connection() {
            if let Ok(mut stmt) = conn.prepare("SELECT DISTINCT book, chapter, verse FROM history ORDER BY id DESC LIMIT ?1") {
                let rows = stmt.query_map(params![limit as i64], |row| {
                    let book: String = row.get(0)?;
                    let chapter: u32 = row.get(1)?;
                    let verse: u32 = row.get(2)?;
                    Ok(VerseKey::new(&book, chapter, verse))
                });

                if let Ok(rows) = rows {
                    for vk in rows.flatten() {
                        list.push(vk);
                    }
                }
            }
        }
        list
    }

    pub fn save_navigation_history(&self, pane: &str, entries: &[VerseKey], cursor: usize) -> bool {
        let Ok(mut conn) = self.get_connection() else {
            return false;
        };
        let Ok(tx) = conn.transaction() else {
            return false;
        };

        if tx
            .execute("DELETE FROM navigation_history WHERE pane = ?1", params![pane])
            .is_err()
        {
            return false;
        }

        {
            let Ok(mut stmt) = tx.prepare(
                "INSERT INTO navigation_history (pane, position, book, chapter, verse) VALUES (?1, ?2, ?3, ?4, ?5)",
            ) else {
                return false;
            };
            for (idx, vk) in entries.iter().enumerate() {
                if stmt
                    .execute(params![pane, idx as i64, &vk.book, vk.chapter, vk.verse])
                    .is_err()
                {
                    return false;
                }
            }
        }

        let clamped_cursor = if entries.is_empty() {
            0i64
        } else {
            cursor.min(entries.len() - 1) as i64
        };
        if tx
            .execute(
                "INSERT INTO navigation_history_state (pane, cursor) VALUES (?1, ?2)
                 ON CONFLICT(pane) DO UPDATE SET cursor = excluded.cursor",
                params![pane, clamped_cursor],
            )
            .is_err()
        {
            return false;
        }

        tx.commit().is_ok()
    }

    pub fn load_navigation_history(&self, pane: &str) -> Option<(Vec<VerseKey>, usize)> {
        let conn = self.get_connection().ok()?;
        let mut stmt = conn
            .prepare(
                "SELECT book, chapter, verse FROM navigation_history WHERE pane = ?1 ORDER BY position ASC",
            )
            .ok()?;
        let rows = stmt
            .query_map(params![pane], |row| {
                let book: String = row.get(0)?;
                let chapter: u32 = row.get(1)?;
                let verse: u32 = row.get(2)?;
                Ok(VerseKey::new(&book, chapter, verse))
            })
            .ok()?;

        let mut entries = Vec::new();
        for vk in rows.flatten() {
            entries.push(vk);
        }
        if entries.is_empty() {
            return None;
        }

        let raw_cursor: i64 = conn
            .query_row(
                "SELECT cursor FROM navigation_history_state WHERE pane = ?1",
                params![pane],
                |row| row.get(0),
            )
            .unwrap_or((entries.len() - 1) as i64);

        let cursor = raw_cursor.max(0) as usize;
        let clamped_cursor = cursor.min(entries.len() - 1);
        Some((entries, clamped_cursor))
    }

    pub fn clear_navigation_history(&self) -> bool {
        let Ok(mut conn) = self.get_connection() else {
            return false;
        };
        let Ok(tx) = conn.transaction() else {
            return false;
        };
        if tx.execute("DELETE FROM navigation_history", []).is_err() {
            return false;
        }
        if tx.execute("DELETE FROM navigation_history_state", []).is_err() {
            return false;
        }
        if tx.execute("DELETE FROM history", []).is_err() {
            return false;
        }
        tx.commit().is_ok()
    }
    /// Builds a backup of every bookmark and every non-empty study note.
    /// Fails rather than returning a partial backup if anything cannot be read.
    pub fn export_backup(&self, app_version: &str, exported_at: &str) -> Result<BackupFile, BackupError> {
        let db_err = |e: rusqlite::Error| BackupError::Database(e.to_string());
        let conn = self.get_connection().map_err(db_err)?;

        let mut stmt = conn
            .prepare("SELECT book, chapter, verse, name, color, created_at FROM bookmarks ORDER BY id ASC")
            .map_err(db_err)?;
        let bookmarks = stmt
            .query_map([], |row| {
                let raw_color: Option<String> = row.get(4)?;
                Ok(BackupBookmark {
                    book: row.get(0)?,
                    chapter: row.get(1)?,
                    verse: row.get(2)?,
                    name: row.get(3)?,
                    color: normalize_bookmark_color(raw_color.as_deref().unwrap_or("")).to_string(),
                    created_at: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                })
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>>>()
            .map_err(db_err)?;

        let mut stmt = conn
            .prepare(
                "SELECT book, chapter, verse, content, updated_at FROM notes
                 WHERE length(trim(content)) > 0 ORDER BY id ASC",
            )
            .map_err(db_err)?;
        let notes = stmt
            .query_map([], |row| {
                Ok(BackupNote {
                    book: row.get(0)?,
                    chapter: row.get(1)?,
                    verse: row.get(2)?,
                    content: row.get(3)?,
                    updated_at: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                })
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>>>()
            .map_err(db_err)?;

        Ok(BackupFile {
            format: BACKUP_FORMAT.to_string(),
            version: BACKUP_VERSION,
            app_version: app_version.to_string(),
            exported_at: exported_at.to_string(),
            bookmarks,
            notes,
        })
    }

    /// Reports what importing `backup` would add, replace, or leave alone, without writing.
    pub fn preview_import(&self, backup: &BackupFile) -> ImportPreview {
        let mut preview = ImportPreview::default();
        let Ok(conn) = self.get_connection() else {
            return preview;
        };
        let Ok(plan) = plan_import(&conn, backup) else {
            return preview;
        };
        for action in plan
            .bookmarks
            .iter()
            .map(|(_, a)| *a)
            .chain(plan.notes.iter().map(|(_, a)| *a))
        {
            match action {
                ImportAction::New => preview.new_items += 1,
                ImportAction::Conflict => preview.conflicts += 1,
                ImportAction::Unchanged => preview.unchanged += 1,
            }
        }
        preview
    }

    /// Merges `backup` into the library in a single transaction. New items are always
    /// added; items that differ from an existing bookmark/note on the same verse are written
    /// only when `replace_existing` is true. On any error nothing is changed.
    pub fn import_backup(&self, backup: &BackupFile, replace_existing: bool) -> Result<ImportSummary, BackupError> {
        let db_err = |e: rusqlite::Error| BackupError::Database(e.to_string());
        let mut conn = self.get_connection().map_err(db_err)?;
        let tx = conn.transaction().map_err(db_err)?;
        let plan = plan_import(&tx, backup).map_err(db_err)?;
        let should_write = |a: ImportAction| match a {
            ImportAction::New => true,
            ImportAction::Conflict => replace_existing,
            ImportAction::Unchanged => false,
        };

        let mut summary = ImportSummary::default();
        for (b, action) in &plan.bookmarks {
            if !should_write(*action) {
                continue;
            }
            tx.execute(
                "INSERT INTO bookmarks (name, book, chapter, verse, color, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, COALESCE(NULLIF(?6, ''), CURRENT_TIMESTAMP))
                 ON CONFLICT(book, chapter, verse) DO UPDATE SET
                    name = excluded.name, color = excluded.color, created_at = excluded.created_at",
                params![
                    b.name,
                    b.book,
                    b.chapter,
                    b.verse,
                    normalize_bookmark_color(&b.color),
                    b.created_at
                ],
            )
            .map_err(db_err)?;
            summary.bookmarks += 1;
        }
        for (n, action) in &plan.notes {
            if !should_write(*action) {
                continue;
            }
            tx.execute(
                "INSERT INTO notes (book, chapter, verse, content, plain_text, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, COALESCE(NULLIF(?6, ''), CURRENT_TIMESTAMP))
                 ON CONFLICT(book, chapter, verse) DO UPDATE SET
                    content = excluded.content, plain_text = excluded.plain_text,
                    updated_at = excluded.updated_at",
                params![
                    n.book,
                    n.chapter,
                    n.verse,
                    n.content,
                    strip_markup(&n.content),
                    n.updated_at
                ],
            )
            .map_err(db_err)?;
            summary.notes += 1;
        }

        tx.commit().map_err(db_err)?;
        info!(
            "Imported backup: {} bookmarks, {} notes (replace_existing = {})",
            summary.bookmarks, summary.notes, replace_existing
        );
        Ok(summary)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportAction {
    New,
    Conflict,
    Unchanged,
}

struct ImportPlan<'a> {
    bookmarks: Vec<(&'a BackupBookmark, ImportAction)>,
    notes: Vec<(&'a BackupNote, ImportAction)>,
}

/// Keeps only the last entry for each verse, preserving the position of that last entry.
fn last_per_verse<T>(items: &[T], key: impl Fn(&T) -> (&str, u32, u32)) -> Vec<&T> {
    let mut last_index = std::collections::HashMap::new();
    for (i, item) in items.iter().enumerate() {
        last_index.insert(key(item), i);
    }
    items
        .iter()
        .enumerate()
        .filter(|(i, item)| last_index.get(&key(item)) == Some(i))
        .map(|(_, item)| item)
        .collect()
}

/// Decides, for every item in the backup, whether it is new, conflicts with an existing
/// bookmark/note on the same verse, or is identical to what is already stored.
/// Imported notes with no content are dropped.
fn plan_import<'a>(conn: &Connection, backup: &'a BackupFile) -> Result<ImportPlan<'a>> {
    let mut plan = ImportPlan {
        bookmarks: Vec::new(),
        notes: Vec::new(),
    };

    for b in last_per_verse(&backup.bookmarks, |b| (b.book.as_str(), b.chapter, b.verse)) {
        let existing: Option<(String, String)> = match conn.query_row(
            "SELECT name, color FROM bookmarks WHERE book = ?1 AND chapter = ?2 AND verse = ?3",
            params![b.book, b.chapter, b.verse],
            |row| Ok((row.get(0)?, row.get::<_, String>(1).unwrap_or_default())),
        ) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e),
        };
        let action = match existing {
            None => ImportAction::New,
            Some((name, color))
                if name == b.name
                    && normalize_bookmark_color(&color) == normalize_bookmark_color(&b.color) =>
            {
                ImportAction::Unchanged
            }
            Some(_) => ImportAction::Conflict,
        };
        plan.bookmarks.push((b, action));
    }

    for n in last_per_verse(&backup.notes, |n| (n.book.as_str(), n.chapter, n.verse)) {
        if n.content.trim().is_empty() {
            continue;
        }
        let existing: Option<String> = match conn.query_row(
            "SELECT content FROM notes WHERE book = ?1 AND chapter = ?2 AND verse = ?3",
            params![n.book, n.chapter, n.verse],
            |row| row.get(0),
        ) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e),
        };
        let action = match existing {
            Some(content) if content == n.content => ImportAction::Unchanged,
            Some(content) if !content.trim().is_empty() => ImportAction::Conflict,
            _ => ImportAction::New,
        };
        plan.notes.push((n, action));
    }

    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_mgr() -> (UserDataManager, PathBuf) {
        let temp_dir = std::env::temp_dir();
        let db_file = temp_dir.join(format!("spatha_test_{}.db", glib::random_int()));
        let mgr = UserDataManager::new_with_path(db_file.clone());
        (mgr, db_file)
    }

    #[test]
    fn test_bookmarks_crud() {
        let (mgr, db_file) = temp_test_mgr();
        let vk = VerseKey::new("John", 3, 16);

        assert!(mgr.add_bookmark("For God so loved the world", &vk));
        let bms = mgr.get_bookmarks();
        assert_eq!(bms.len(), 1);
        assert_eq!(bms[0].name, "For God so loved the world");
        assert_eq!(bms[0].verse_key.book, "John");
        assert_eq!(bms[0].verse_key.chapter, 3);
        assert_eq!(bms[0].verse_key.verse, 16);

        assert!(mgr.delete_bookmark(bms[0].id));
        let bms_after = mgr.get_bookmarks();
        assert_eq!(bms_after.len(), 0);

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_notes_upsert() {
        let (mgr, db_file) = temp_test_mgr();
        let vk = VerseKey::new("Romans", 8, 28);

        assert!(mgr.save_note(&vk, "My first commentary note"));
        let note = mgr.get_note(&vk);
        assert_eq!(note.as_deref(), Some("My first commentary note"));

        assert!(mgr.save_note(&vk, "Updated commentary note"));
        let note_updated = mgr.get_note(&vk);
        assert_eq!(note_updated.as_deref(), Some("Updated commentary note"));

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_strip_markup() {
        assert_eq!(
            strip_markup("<big><b><i><u><s>Formatted text</s></u></i></b></big>"),
            "Formatted text"
        );
        assert_eq!(
            strip_markup("Fish &amp; Chips &lt;great&gt; &quot;quote&quot;"),
            "Fish & Chips <great> \"quote\""
        );
        assert_eq!(
            strip_markup("Plain unformatted text"),
            "Plain unformatted text"
        );
    }

    #[test]
    fn test_rich_notes_storage_and_search() {
        let (mgr, db_file) = temp_test_mgr();
        let vk = VerseKey::new("John", 1, 1);

        let rich_note = "In the <b>beginning</b> was the <big>Word</big> and <i>God</i>";
        assert!(mgr.save_note(&vk, rich_note));

        // Stored content is intact rich text
        let loaded = mgr.get_note(&vk);
        assert_eq!(loaded.as_deref(), Some(rich_note));

        // Detailed query returns plain text populated
        let detailed = mgr.get_chapter_notes_detailed("John", 1);
        assert_eq!(detailed.len(), 1);
        assert_eq!(detailed[0].plain_text, "In the beginning was the Word and God");

        // Search for "Word" matches
        let hits = mgr.search_notes("Word", false, false);
        assert_eq!(hits.len(), 1);

        // Search for tag name "big" or "b" should NOT match tags
        let tag_hits = mgr.search_notes("big", false, false);
        assert_eq!(tag_hits.len(), 0);

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_reading_history() {
        let (mgr, db_file) = temp_test_mgr();
        let vk1 = VerseKey::new("Genesis", 1, 1);
        let vk2 = VerseKey::new("Psalms", 23, 1);

        mgr.add_history(&vk1);
        mgr.add_history(&vk2);

        let history = mgr.get_recent_history(10);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].book, "Psalms");
        assert_eq!(history[1].book, "Genesis");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_chapter_annotations_query() {
        let (mgr, db_file) = temp_test_mgr();
        let vk1 = VerseKey::new("John", 1, 1);
        let vk2 = VerseKey::new("John", 1, 14);
        let vk_other = VerseKey::new("John", 2, 1);

        mgr.add_bookmark("John 1:1", &vk1);
        mgr.add_bookmark("John 1:14", &vk2);
        mgr.add_bookmark("John 2:1", &vk_other);

        mgr.save_note(&vk1, "Word became flesh");
        mgr.save_note(&vk2, "Glory as of the only Begotten");
        mgr.save_note(&vk_other, "Wedding at Cana");

        let bms = mgr.get_bookmarked_verses("John", 1);
        assert_eq!(bms, vec![1, 14]);

        let notes = mgr.get_verses_with_notes("John", 1);
        assert_eq!(notes, vec![1, 14]);

        let chapter_notes = mgr.get_chapter_notes("John", 1);
        assert_eq!(
            chapter_notes,
            vec![
                (1, "Word became flesh".to_string()),
                (14, "Glory as of the only Begotten".to_string()),
            ]
        );

        let book_notes = mgr.get_book_notes("John");
        assert_eq!(
            book_notes,
            vec![
                (1, 1, "Word became flesh".to_string()),
                (1, 14, "Glory as of the only Begotten".to_string()),
                (2, 1, "Wedding at Cana".to_string()),
            ]
        );

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_bookmarks_deduplication() {
        let temp_dir = std::env::temp_dir();
        let db_file = temp_dir.join(format!("spatha_test_dedup_{}.db", glib::random_int()));

        // Simulate legacy database that allowed duplicate bookmarks
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.execute_batch(
                "CREATE TABLE bookmarks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    book TEXT NOT NULL,
                    chapter INTEGER NOT NULL,
                    verse INTEGER NOT NULL,
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
                );
                INSERT INTO bookmarks (id, name, book, chapter, verse) VALUES (1, 'Old John 3:16', 'John', 3, 16);
                INSERT INTO bookmarks (id, name, book, chapter, verse) VALUES (2, 'New John 3:16', 'John', 3, 16);
                INSERT INTO bookmarks (id, name, book, chapter, verse) VALUES (3, 'Romans 8:28', 'Romans', 8, 28);
                INSERT INTO bookmarks (id, name, book, chapter, verse) VALUES (4, 'Old Romans 8:28', 'Romans', 8, 28);
                INSERT INTO bookmarks (id, name, book, chapter, verse) VALUES (5, 'Newest Romans 8:28', 'Romans', 8, 28);
                "
            ).unwrap();
        }

        // Initialize UserDataManager, which triggers startup deduplication (keeping newest) and sets unique constraint
        let mgr = UserDataManager::new_with_path(db_file.clone());
        let bms = mgr.get_bookmarks();

        // Must only contain 2 bookmarks total (one for John 3:16, one for Romans 8:28)
        assert_eq!(bms.len(), 2);
        let john_bm = bms.iter().find(|b| b.verse_key.book == "John").unwrap();
        let rom_bm = bms.iter().find(|b| b.verse_key.book == "Romans").unwrap();

        assert_eq!(john_bm.id, 2);
        assert_eq!(john_bm.name, "New John 3:16");
        assert_eq!(rom_bm.id, 5);
        assert_eq!(rom_bm.name, "Newest Romans 8:28");

        // Attempt to re-add John 3:16 with updated name
        let vk_john = VerseKey::new("John", 3, 16);
        assert!(mgr.add_bookmark("Updated John 3:16", &vk_john));

        // Total count must still be 2, not 3
        let bms_after = mgr.get_bookmarks();
        assert_eq!(bms_after.len(), 2);
        let updated_john = bms_after.iter().find(|b| b.verse_key.book == "John").unwrap();
        assert_eq!(updated_john.name, "Updated John 3:16");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_notes_manager_queries() {
        let (mgr, db_file) = temp_test_mgr();
        // Save notes out of canonical order
        mgr.save_note(&VerseKey::new("Revelation", 22, 20), "Come, Lord Jesus");
        mgr.save_note(&VerseKey::new("Matthew", 5, 3), "Blessed are the poor in spirit");
        mgr.save_note(&VerseKey::new("Matthew", 5, 14), "Light of the world");
        mgr.save_note(&VerseKey::new("Matthew", 1, 21), "Save his people");
        mgr.save_note(&VerseKey::new("Genesis", 1, 1), "In the beginning");

        // Books must be returned in canonical order with accurate counts
        let books = mgr.get_books_with_notes();
        assert_eq!(
            books,
            vec![
                ("Genesis".to_string(), 1),
                ("Matthew".to_string(), 3),
                ("Revelation".to_string(), 1),
            ]
        );

        // Chapters in Matthew must be ordered by chapter ASC with counts
        let chapters = mgr.get_chapters_with_notes("Matthew");
        assert_eq!(chapters, vec![(1, 1), (5, 2)]);

        // Detailed chapter notes
        let ch5 = mgr.get_chapter_notes_detailed("Matthew", 5);
        assert_eq!(ch5.len(), 2);
        assert_eq!(ch5[0].verse_key.verse, 3);
        assert_eq!(ch5[1].verse_key.verse, 14);

        // Search notes in canonical vs date order ("the" matches Genesis 1:1 ("In the beginning") and all 3 Matthew notes via ref/content)
        let canonical_hits = mgr.search_notes("the", false, false);
        assert_eq!(canonical_hits.len(), 4);
        assert_eq!(canonical_hits[0].verse_key.book, "Genesis");
        assert_eq!(canonical_hits[1].verse_key, VerseKey::new("Matthew", 1, 21));
        assert_eq!(canonical_hits[2].verse_key, VerseKey::new("Matthew", 5, 3));
        assert_eq!(canonical_hits[3].verse_key, VerseKey::new("Matthew", 5, 14));

        let _ = fs::remove_file(db_file);
    }

    fn backup_with(bookmarks: Vec<BackupBookmark>, notes: Vec<BackupNote>) -> BackupFile {
        BackupFile {
            format: BACKUP_FORMAT.to_string(),
            version: BACKUP_VERSION,
            app_version: "test".to_string(),
            exported_at: "2026-12-13 00:00:00".to_string(),
            bookmarks,
            notes,
        }
    }

    fn bb(book: &str, ch: u32, v: u32, name: &str, color: &str) -> BackupBookmark {
        BackupBookmark {
            book: book.to_string(),
            chapter: ch,
            verse: v,
            name: name.to_string(),
            color: color.to_string(),
            created_at: "2026-01-10 10:00:00".to_string(),
        }
    }

    fn bn(book: &str, ch: u32, v: u32, content: &str) -> BackupNote {
        BackupNote {
            book: book.to_string(),
            chapter: ch,
            verse: v,
            content: content.to_string(),
            updated_at: "2026-02-02 08:00:00".to_string(),
        }
    }

    #[test]
    fn test_export_backup_contents() {
        let (mgr, db_file) = temp_test_mgr();
        mgr.add_bookmark_with_date("John 3:16", &VerseKey::new("John", 3, 16), "purple", "2026-01-10 10:00:00");
        mgr.save_note(&VerseKey::new("Romans", 8, 28), "<b>All</b>");
        mgr.save_note(&VerseKey::new("Genesis", 1, 1), "   ");

        let b = mgr.export_backup("9.9.9", "2026-12-13 00:00:00").unwrap();
        assert_eq!(b.format, "spatha-backup");
        assert_eq!(b.version, 1);
        assert_eq!(b.app_version, "9.9.9");
        assert_eq!(b.exported_at, "2026-12-13 00:00:00");
        assert_eq!(b.bookmarks.len(), 1);
        assert_eq!(b.bookmarks[0].name, "John 3:16");
        assert_eq!(b.bookmarks[0].color, "purple");
        assert_eq!(b.bookmarks[0].created_at, "2026-01-10 10:00:00");
        assert_eq!(b.notes.len(), 1);
        assert_eq!(b.notes[0].book, "Romans");
        assert_eq!(b.notes[0].content, "<b>All</b>");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_export_backup_reports_database_error() {
        let mgr = UserDataManager::new_with_path(PathBuf::from(
            "/nonexistent-spatha-dir/definitely/missing.db",
        ));
        assert!(matches!(
            mgr.export_backup("t", "t"),
            Err(BackupError::Database(_))
        ));
    }

    #[test]
    fn test_import_into_empty_library() {
        let (a, a_file) = temp_test_mgr();
        let (b, b_file) = temp_test_mgr();
        a.add_bookmark_with_date("John 3:16", &VerseKey::new("John", 3, 16), "purple", "2026-01-10 10:00:00");
        a.save_note(&VerseKey::new("Romans", 8, 28), "<i>All things</i>");
        let backup = a.export_backup("t", "t").unwrap();

        assert_eq!(b.preview_import(&backup), ImportPreview { new_items: 2, conflicts: 0, unchanged: 0 });
        assert_eq!(b.import_backup(&backup, false), Ok(ImportSummary { bookmarks: 1, notes: 1 }));

        let bm = b.get_bookmark_for_verse(&VerseKey::new("John", 3, 16)).unwrap();
        assert_eq!(bm.color, "purple");
        assert_eq!(bm.created_at, "2026-01-10 10:00:00");
        assert_eq!(b.get_note(&VerseKey::new("Romans", 8, 28)).as_deref(), Some("<i>All things</i>"));
        let detailed = b.get_chapter_notes_detailed("Romans", 8);
        assert_eq!(detailed[0].plain_text, "All things");

        let _ = fs::remove_file(a_file);
        let _ = fs::remove_file(b_file);
    }

    fn seed_conflict_library(mgr: &UserDataManager) {
        mgr.add_bookmark_with_color("Mine", &VerseKey::new("John", 3, 16), "yellow");
        mgr.save_note(&VerseKey::new("Romans", 8, 28), "mine");
    }

    fn conflict_backup() -> BackupFile {
        backup_with(
            vec![bb("John", 3, 16, "Theirs", "red"), bb("Psalms", 23, 1, "Shepherd", "green")],
            vec![bn("Romans", 8, 28, "theirs")],
        )
    }

    #[test]
    fn test_import_conflicts_keep_vs_replace() {
        let (keep, keep_file) = temp_test_mgr();
        seed_conflict_library(&keep);
        let backup = conflict_backup();
        assert_eq!(keep.preview_import(&backup), ImportPreview { new_items: 1, conflicts: 2, unchanged: 0 });

        assert_eq!(keep.import_backup(&backup, false), Ok(ImportSummary { bookmarks: 1, notes: 0 }));
        let john = keep.get_bookmark_for_verse(&VerseKey::new("John", 3, 16)).unwrap();
        assert_eq!(john.name, "Mine");
        assert_eq!(john.color, "yellow");
        assert_eq!(keep.get_note(&VerseKey::new("Romans", 8, 28)).as_deref(), Some("mine"));
        assert!(keep.get_bookmark_for_verse(&VerseKey::new("Psalms", 23, 1)).is_some());

        let (repl, repl_file) = temp_test_mgr();
        seed_conflict_library(&repl);
        assert_eq!(repl.import_backup(&backup, true), Ok(ImportSummary { bookmarks: 2, notes: 1 }));
        let john = repl.get_bookmark_for_verse(&VerseKey::new("John", 3, 16)).unwrap();
        assert_eq!(john.name, "Theirs");
        assert_eq!(john.color, "red");
        assert_eq!(repl.get_note(&VerseKey::new("Romans", 8, 28)).as_deref(), Some("theirs"));
        assert_eq!(repl.get_bookmarks().len(), 2);

        let _ = fs::remove_file(keep_file);
        let _ = fs::remove_file(repl_file);
    }

    #[test]
    fn test_reimport_same_backup_is_noop() {
        let (mgr, db_file) = temp_test_mgr();
        mgr.add_bookmark_with_color("John 3:16", &VerseKey::new("John", 3, 16), "cyan");
        mgr.save_note(&VerseKey::new("Romans", 8, 28), "note");
        let backup = mgr.export_backup("t", "t").unwrap();

        assert_eq!(mgr.preview_import(&backup), ImportPreview { new_items: 0, conflicts: 0, unchanged: 2 });
        assert_eq!(mgr.import_backup(&backup, true), Ok(ImportSummary { bookmarks: 0, notes: 0 }));

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_empty_existing_note_is_not_conflict() {
        let (mgr, db_file) = temp_test_mgr();
        mgr.save_note(&VerseKey::new("Romans", 8, 28), "");
        let backup = backup_with(vec![], vec![bn("Romans", 8, 28, "x")]);

        assert_eq!(mgr.preview_import(&backup), ImportPreview { new_items: 1, conflicts: 0, unchanged: 0 });
        assert_eq!(mgr.import_backup(&backup, false), Ok(ImportSummary { bookmarks: 0, notes: 1 }));
        assert_eq!(mgr.get_note(&VerseKey::new("Romans", 8, 28)).as_deref(), Some("x"));

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_empty_imported_note_is_ignored() {
        let (mgr, db_file) = temp_test_mgr();
        mgr.save_note(&VerseKey::new("Romans", 8, 28), "keep me");
        let backup = backup_with(vec![], vec![bn("Romans", 8, 28, "  ")]);

        assert_eq!(mgr.preview_import(&backup), ImportPreview::default());
        assert_eq!(mgr.import_backup(&backup, true), Ok(ImportSummary::default()));
        assert_eq!(mgr.get_note(&VerseKey::new("Romans", 8, 28)).as_deref(), Some("keep me"));

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_duplicate_verse_in_file_last_wins() {
        let (mgr, db_file) = temp_test_mgr();
        let backup = backup_with(
            vec![bb("John", 1, 1, "first", "cyan"), bb("John", 1, 1, "second", "green")],
            vec![],
        );

        assert_eq!(mgr.preview_import(&backup), ImportPreview { new_items: 1, conflicts: 0, unchanged: 0 });
        assert_eq!(mgr.import_backup(&backup, false), Ok(ImportSummary { bookmarks: 1, notes: 0 }));
        let bm = mgr.get_bookmark_for_verse(&VerseKey::new("John", 1, 1)).unwrap();
        assert_eq!(bm.name, "second");
        assert_eq!(bm.color, "green");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_import_normalizes_unknown_color() {
        let (mgr, db_file) = temp_test_mgr();
        let backup = backup_with(vec![bb("John", 1, 1, "x", "magenta")], vec![]);
        mgr.import_backup(&backup, false).unwrap();
        assert_eq!(mgr.get_bookmark_for_verse(&VerseKey::new("John", 1, 1)).unwrap().color, "yellow");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_import_blank_timestamp_uses_now() {
        let (mgr, db_file) = temp_test_mgr();
        let mut b = bb("John", 1, 1, "x", "red");
        b.created_at = String::new();
        mgr.import_backup(&backup_with(vec![b], vec![]), false).unwrap();
        let bm = mgr.get_bookmark_for_verse(&VerseKey::new("John", 1, 1)).unwrap();
        assert!(bm.created_at.starts_with("20"), "got {:?}", bm.created_at);

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_bookmark_colors() {
        let (mgr, db_file) = temp_test_mgr();
        let v1 = VerseKey::new("John", 1, 1);
        let v2 = VerseKey::new("John", 1, 5);
        let v3 = VerseKey::new("John", 1, 14);

        mgr.add_bookmark("John 1:1", &v1);
        mgr.add_bookmark_with_color("John 1:5", &v2, "purple");
        mgr.add_bookmark_with_color("John 1:14", &v3, "cyan");

        let ch_bms = mgr.get_bookmarked_verses_with_colors("John", 1);
        assert_eq!(
            ch_bms,
            vec![
                (1, "yellow".to_string()),
                (5, "purple".to_string()),
                (14, "cyan".to_string()),
            ]
        );

        let bm1 = mgr.get_bookmark_for_verse(&v1).expect("expected bookmark");
        assert_eq!(bm1.color, "yellow");

        mgr.update_bookmark_color(bm1.id, "green");
        let bm1_after = mgr.get_bookmark_for_verse(&v1).expect("expected bookmark");
        assert_eq!(bm1_after.color, "green");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_parse_bookmark_year_month() {
        assert_eq!(
            parse_bookmark_year_month("2026-01-15 14:22:00"),
            (2026, 1, "January 2026".to_string())
        );
        assert_eq!(
            parse_bookmark_year_month("2026-02-28 23:59:59"),
            (2026, 2, "February 2026".to_string())
        );
        assert_eq!(
            parse_bookmark_year_month("2026-11-06T17:08:22Z"),
            (2026, 11, "November 2026".to_string())
        );
        assert_eq!(
            parse_bookmark_year_month("2025-12-25"),
            (2025, 12, "December 2025".to_string())
        );
        assert_eq!(
            parse_bookmark_year_month("invalid"),
            (0, 0, "Unknown Date".to_string())
        );
    }

    #[test]
    fn test_add_bookmark_with_date() {
        let (mgr, db_file) = temp_test_mgr();
        let v1 = VerseKey::new("Genesis", 1, 1);
        let v2 = VerseKey::new("Psalms", 23, 1);

        mgr.add_bookmark_with_date("Genesis 1:1", &v1, "cyan", "2026-01-10 10:00:00");
        mgr.add_bookmark_with_date("Psalms 23:1", &v2, "purple", "2026-03-15 12:00:00");

        let bms = mgr.get_bookmarks();
        assert_eq!(bms.len(), 2);
        let gen = bms.iter().find(|b| b.name == "Genesis 1:1").unwrap();
        assert_eq!(gen.color, "cyan");
        assert_eq!(gen.created_at, "2026-01-10 10:00:00");

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_next_bookmark_color_cycle() {
        assert_eq!(next_bookmark_color(None), Some("yellow"));
        assert_eq!(next_bookmark_color(Some("yellow")), Some("cyan"));
        assert_eq!(next_bookmark_color(Some("cyan")), Some("purple"));
        assert_eq!(next_bookmark_color(Some("purple")), Some("red"));
        assert_eq!(next_bookmark_color(Some("red")), Some("green"));
        assert_eq!(next_bookmark_color(Some("green")), None);

        // Case-insensitive and whitespace-normalized, unknown falls back to yellow -> cyan
        assert_eq!(next_bookmark_color(Some("  YELLOW ")), Some("cyan"));
        assert_eq!(next_bookmark_color(Some("Cyan")), Some("purple"));
        assert_eq!(next_bookmark_color(Some("GREEN")), None);
        assert_eq!(next_bookmark_color(Some("unknown")), Some("cyan"));

        // Verify get_bookmark_for_verse across add/update/delete
        let (mgr, db_file) = temp_test_mgr();
        let vk = VerseKey::new("John", 3, 16);
        assert!(mgr.get_bookmark_for_verse(&vk).is_none());

        assert!(mgr.add_bookmark_with_color("John 3:16", &vk, "purple"));
        let bm = mgr.get_bookmark_for_verse(&vk).expect("expected bookmark");
        assert_eq!(bm.color, "purple");
        assert_eq!(bm.verse_key, vk);

        assert!(mgr.update_bookmark_color(bm.id, "red"));
        let bm_updated = mgr
            .get_bookmark_for_verse(&vk)
            .expect("expected updated bookmark");
        assert_eq!(bm_updated.color, "red");

        assert!(mgr.delete_bookmark(bm.id));
        assert!(mgr.get_bookmark_for_verse(&vk).is_none());

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_navigation_history_persistence_crud() {
        let (mgr, db_file) = temp_test_mgr();

        assert!(mgr.load_navigation_history("primary").is_none());
        assert!(mgr.load_navigation_history("secondary").is_none());

        let pri_entries = vec![
            VerseKey::new("John", 1, 1),
            VerseKey::new("Romans", 8, 28),
            VerseKey::new("Psalms", 23, 1),
        ];
        let sec_entries = vec![
            VerseKey::new("Genesis", 1, 1),
            VerseKey::new("Isaiah", 53, 5),
        ];

        assert!(mgr.save_navigation_history("primary", &pri_entries, 1));
        assert!(mgr.save_navigation_history("secondary", &sec_entries, 0));

        mgr.add_history(&VerseKey::new("John", 1, 1));
        assert_eq!(mgr.get_recent_history(10).len(), 1);

        let (loaded_pri, pri_cursor) = mgr
            .load_navigation_history("primary")
            .expect("primary history should exist");
        assert_eq!(loaded_pri, pri_entries);
        assert_eq!(pri_cursor, 1);

        let (loaded_sec, sec_cursor) = mgr
            .load_navigation_history("secondary")
            .expect("secondary history should exist");
        assert_eq!(loaded_sec, sec_entries);
        assert_eq!(sec_cursor, 0);

        // Overwrite primary without affecting secondary
        let pri_updated = vec![
            VerseKey::new("Matthew", 5, 3),
            VerseKey::new("Hebrews", 11, 1),
        ];
        assert!(mgr.save_navigation_history("primary", &pri_updated, 1));

        let (loaded_pri_2, pri_cursor_2) = mgr
            .load_navigation_history("primary")
            .expect("updated primary history should exist");
        assert_eq!(loaded_pri_2, pri_updated);
        assert_eq!(pri_cursor_2, 1);

        let (loaded_sec_2, sec_cursor_2) = mgr
            .load_navigation_history("secondary")
            .expect("secondary history should remain intact");
        assert_eq!(loaded_sec_2, sec_entries);
        assert_eq!(sec_cursor_2, 0);

        // Clear all history tables
        assert!(mgr.clear_navigation_history());
        assert!(mgr.load_navigation_history("primary").is_none());
        assert!(mgr.load_navigation_history("secondary").is_none());
        assert!(mgr.get_recent_history(10).is_empty());

        let _ = fs::remove_file(db_file);
    }

    #[test]
    fn test_note_detailed_delete_and_save_with_timestamp() {
        let (mgr, db_file) = temp_test_mgr();
        let vk = VerseKey::new("Romans", 8, 28);

        assert!(mgr.get_note_detailed(&vk).is_none());
        assert!(mgr.save_note_with_timestamp(
            &vk,
            "<b>All</b> things work together",
            "2026-05-14 09:30:00",
        ));

        let loaded = mgr.get_note_detailed(&vk).expect("note should exist");
        assert_eq!(loaded.verse_key, vk);
        assert_eq!(loaded.content, "<b>All</b> things work together");
        assert_eq!(loaded.plain_text, "All things work together");
        assert_eq!(loaded.updated_at, "2026-05-14 09:30:00");

        assert!(mgr.delete_note(&vk));
        assert!(mgr.get_note_detailed(&vk).is_none());
        assert!(mgr.get_note(&vk).is_none());

        // Restoring with the saved timestamp keeps the exact updated_at
        assert!(mgr.save_note_with_timestamp(&vk, &loaded.content, &loaded.updated_at));
        let restored = mgr.get_note_detailed(&vk).expect("note should be restored");
        assert_eq!(restored.content, loaded.content);
        assert_eq!(restored.updated_at, "2026-05-14 09:30:00");

        // Whitespace-only content is treated as absent by get_note_detailed
        assert!(mgr.save_note(&vk, "   "));
        assert!(mgr.get_note_detailed(&vk).is_none());

        let _ = fs::remove_file(db_file);
    }
}
