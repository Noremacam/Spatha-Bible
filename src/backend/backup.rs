//! Versioned backup file format for exporting and importing bookmarks and study notes.

use serde::{Deserialize, Serialize};

/// Value of the `format` field that identifies a Spatha backup file.
pub const BACKUP_FORMAT: &str = "spatha-backup";

/// Newest backup format version this build can read and the one it writes.
pub const BACKUP_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupBookmark {
    pub book: String,
    pub chapter: u32,
    pub verse: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupNote {
    pub book: String,
    pub chapter: u32,
    pub verse: u32,
    pub content: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupFile {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub exported_at: String,
    #[serde(default)]
    pub bookmarks: Vec<BackupBookmark>,
    #[serde(default)]
    pub notes: Vec<BackupNote>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackupError {
    /// The file is not a Spatha backup at all.
    NotABackup,
    /// The file was written by a newer Spatha using this format version.
    NewerVersion(u32),
    /// The file claims to be a backup but is damaged or contains invalid entries.
    Invalid(String),
    /// The file could not be read or written.
    Io(String),
    /// The user library could not be updated.
    Database(String),
}

impl BackupError {
    /// A translated message suitable for showing to the user.
    pub fn user_message(&self) -> String {
        use crate::i18n::{tr, tr_fmt};
        match self {
            BackupError::NotABackup => tr("This file is not a Spatha backup."),
            BackupError::NewerVersion(_) => tr(
                "This backup was made by a newer version of Spatha. Update Spatha to import it.",
            ),
            BackupError::Invalid(_) => {
                tr("This backup file is damaged and could not be imported.")
            }
            BackupError::Io(e) => tr_fmt("Could not access the file: {}", &[e.as_str()]),
            BackupError::Database(e) => {
                tr_fmt("Could not save to the library: {}", &[e.as_str()])
            }
        }
    }
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackupError::NotABackup => write!(f, "not a Spatha backup"),
            BackupError::NewerVersion(v) => write!(f, "unsupported newer backup version {}", v),
            BackupError::Invalid(e) => write!(f, "invalid backup: {}", e),
            BackupError::Io(e) => write!(f, "I/O error: {}", e),
            BackupError::Database(e) => write!(f, "database error: {}", e),
        }
    }
}

fn validate_location(kind: &str, index: usize, book: &str, chapter: u32, verse: u32) -> Result<(), BackupError> {
    if book.trim().is_empty() {
        return Err(BackupError::Invalid(format!("{} {}: book is empty", kind, index + 1)));
    }
    if chapter == 0 || verse == 0 {
        return Err(BackupError::Invalid(format!(
            "{} {}: chapter and verse must be at least 1",
            kind,
            index + 1
        )));
    }
    Ok(())
}

/// Parses and validates a backup file. Unknown fields are ignored; files from a newer
/// format version are refused rather than partially imported.
pub fn parse_backup(json: &str) -> Result<BackupFile, BackupError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| BackupError::Invalid(e.to_string()))?;

    let obj = value.as_object().ok_or(BackupError::NotABackup)?;
    if obj.get("format").and_then(|f| f.as_str()) != Some(BACKUP_FORMAT) {
        return Err(BackupError::NotABackup);
    }

    let version = obj
        .get("version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| BackupError::Invalid("missing or invalid version".into()))?;
    if version > BACKUP_VERSION as u64 {
        return Err(BackupError::NewerVersion(version.min(u32::MAX as u64) as u32));
    }

    // Upgrades from older format versions go here, rewriting `value` into the
    // current layout before deserializing. Version 1 is the first format.

    let file: BackupFile =
        serde_json::from_value(value).map_err(|e| BackupError::Invalid(e.to_string()))?;

    for (i, b) in file.bookmarks.iter().enumerate() {
        validate_location("bookmark", i, &b.book, b.chapter, b.verse)?;
    }
    for (i, n) in file.notes.iter().enumerate() {
        validate_location("note", i, &n.book, n.chapter, n.verse)?;
    }

    Ok(file)
}

/// Serializes a backup as pretty-printed JSON.
pub fn serialize_backup(file: &BackupFile) -> String {
    serde_json::to_string_pretty(file).unwrap_or_default()
}

/// Default filename offered when exporting, e.g. `spatha-backup-2026-12-13.json`.
pub fn default_backup_filename(date: &glib::DateTime) -> String {
    format!(
        "spatha-backup-{:04}-{:02}-{:02}.json",
        date.year(),
        date.month(),
        date.day_of_month()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BackupFile {
        BackupFile {
            format: BACKUP_FORMAT.into(),
            version: 1,
            app_version: "0.1.0".into(),
            exported_at: "2026-12-13 10:00:00".into(),
            bookmarks: vec![BackupBookmark {
                book: "John".into(),
                chapter: 3,
                verse: 16,
                name: "John 3:16".into(),
                color: "purple".into(),
                created_at: "2026-01-01 00:00:00".into(),
            }],
            notes: vec![BackupNote {
                book: "Romans".into(),
                chapter: 8,
                verse: 28,
                content: "<b>All</b> things".into(),
                updated_at: "2026-02-02 00:00:00".into(),
            }],
        }
    }

    #[test]
    fn test_roundtrip() {
        let f = sample();
        assert_eq!(parse_backup(&serialize_backup(&f)).unwrap(), f);
    }

    #[test]
    fn test_unknown_fields_ignored() {
        let json = r#"{"format":"spatha-backup","version":1,"future":true,"bookmarks":[{"book":"John","chapter":1,"verse":1,"extra":5}]}"#;
        let f = parse_backup(json).unwrap();
        assert_eq!(f.bookmarks.len(), 1);
        assert!(f.notes.is_empty());
    }

    #[test]
    fn test_rejects_non_backup() {
        assert_eq!(parse_backup(r#"{"version":1}"#), Err(BackupError::NotABackup));
        assert_eq!(
            parse_backup(r#"{"format":"other","version":1}"#),
            Err(BackupError::NotABackup)
        );
        assert_eq!(parse_backup(r#"[1,2]"#), Err(BackupError::NotABackup));
    }

    #[test]
    fn test_rejects_newer_version() {
        assert_eq!(
            parse_backup(r#"{"format":"spatha-backup","version":2}"#),
            Err(BackupError::NewerVersion(2))
        );
    }

    #[test]
    fn test_rejects_damaged() {
        assert!(matches!(parse_backup("{not json"), Err(BackupError::Invalid(_))));
        assert!(matches!(
            parse_backup(r#"{"format":"spatha-backup"}"#),
            Err(BackupError::Invalid(_))
        ));
        assert!(matches!(
            parse_backup(r#"{"format":"spatha-backup","version":1,"bookmarks":[{"book":"John"}]}"#),
            Err(BackupError::Invalid(_))
        ));
        assert!(matches!(
            parse_backup(r#"{"format":"spatha-backup","version":1,"notes":[{"book":"","chapter":1,"verse":1,"content":"x"}]}"#),
            Err(BackupError::Invalid(_))
        ));
        assert!(matches!(
            parse_backup(r#"{"format":"spatha-backup","version":1,"notes":[{"book":"John","chapter":0,"verse":1,"content":"x"}]}"#),
            Err(BackupError::Invalid(_))
        ));
        assert!(matches!(
            parse_backup(r#"{"format":"spatha-backup","version":1,"bookmarks":[{"book":"John","chapter":1,"verse":0}]}"#),
            Err(BackupError::Invalid(_))
        ));
    }

    #[test]
    fn test_default_filename() {
        let d = glib::DateTime::from_local(2026, 12, 13, 9, 0, 0.0).unwrap();
        assert_eq!(default_backup_filename(&d), "spatha-backup-2026-12-13.json");
    }

    #[test]
    fn test_newer_version_message_mentions_update() {
        assert_eq!(
            BackupError::NewerVersion(2).user_message(),
            "This backup was made by a newer version of Spatha. Update Spatha to import it."
        );
    }
}
