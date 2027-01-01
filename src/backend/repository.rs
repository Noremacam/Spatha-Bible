//! Remote SWORD repository access (CrossWire): catalog fetching, module
//! package download with progress reporting, and extraction.

use gio::prelude::*;
use serde::{Deserialize, Serialize};
use soup::prelude::*;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::module::ModuleType;
use crate::i18n::{tr, tr_fmt};

pub const CROSSWIRE_NAME: &str = "CrossWire";
pub const CROSSWIRE_BASE: &str = "https://crosswire.org/ftpmirror/pub/sword";

#[derive(Debug, Clone)]
pub struct RepositorySource {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub catalog_url: &'static str,
    pub package_base_url: &'static str,
}

impl RepositorySource {
    /// Subtitle with its parenthesized description in the UI language.
    pub fn localized_subtitle(&self) -> String {
        match self.subtitle.strip_suffix(')').and_then(|s| s.split_once(" (")) {
            Some((address, description)) => format!("{} ({})", address, tr(description)),
            None => self.subtitle.to_string(),
        }
    }

    pub fn package_url_for(&self, module_name: &str) -> String {
        format!("{}/{}.zip", self.package_base_url.trim_end_matches('/'), module_name)
    }
}

pub const REPOSITORY_SOURCES: &[RepositorySource] = &[
    RepositorySource {
        id: "crosswire",
        name: CROSSWIRE_NAME,
        subtitle: "crosswire.org/ftpmirror/pub/sword/raw (Main Repository)",
        catalog_url: "https://crosswire.org/ftpmirror/pub/sword/raw/mods.d.tar.gz",
        package_base_url: "https://crosswire.org/ftpmirror/pub/sword/packages/rawzip",
    },
    RepositorySource {
        id: "lockman",
        name: "Lockman Foundation",
        subtitle: "crosswire.org/ftpmirror/pub/sword/lockmanraw (NASB, NASB 1995, LBLA, NBLA)",
        catalog_url: "https://crosswire.org/ftpmirror/pub/sword/lockmanraw/mods.d.tar.gz",
        package_base_url: "https://crosswire.org/ftpmirror/pub/sword/lockmanraw/packages",
    },
    RepositorySource {
        id: "ebible",
        name: "eBible.org",
        subtitle: "ebible.org/sword (1,500+ Global Translations)",
        catalog_url: "https://ebible.org/sword/mods.d.tar.gz",
        package_base_url: "https://ebible.org/sword/zip",
    },
    RepositorySource {
        id: "bible_org",
        name: "Bible.org",
        subtitle: "crosswire.org/ftpmirror/pub/bible.org/sword (NET Bible & Study Notes)",
        catalog_url: "https://crosswire.org/ftpmirror/pub/bible.org/sword/mods.d.tar.gz",
        package_base_url: "https://crosswire.org/ftpmirror/pub/bible.org/sword/packages",
    },
    RepositorySource {
        id: "wycliffe",
        name: "CrossWire Wycliffe",
        subtitle: "crosswire.org/ftpmirror/pub/sword/wyclifferaw (Wycliffe Translations)",
        catalog_url: "https://crosswire.org/ftpmirror/pub/sword/wyclifferaw/mods.d.tar.gz",
        package_base_url: "https://crosswire.org/ftpmirror/pub/sword/wycliffepackages/rawzip",
    },
    RepositorySource {
        id: "dbg",
        name: "German Bible Society (DBG)",
        subtitle: "crosswire.org/ftpmirror/pub/sword/dbgraw (Scholarly & German Texts)",
        catalog_url: "https://crosswire.org/ftpmirror/pub/sword/dbgraw/mods.d.tar.gz",
        package_base_url: "https://crosswire.org/ftpmirror/pub/sword/dbgraw/packages",
    },
    RepositorySource {
        id: "crosswire_beta",
        name: "CrossWire Beta",
        subtitle: "crosswire.org/ftpmirror/pub/sword/betaraw (Pre-Release & Testing Modules)",
        catalog_url: "https://crosswire.org/ftpmirror/pub/sword/betaraw/mods.d.tar.gz",
        package_base_url: "https://crosswire.org/ftpmirror/pub/sword/betapackages/rawzip",
    },
    RepositorySource {
        id: "ibt",
        name: "Institute for Bible Translation (IBT)",
        subtitle: "ibt.org.ru/sword (Languages of Eastern Europe & Central Asia)",
        catalog_url: "https://ibt.org.ru/sword/mods.d.tar.gz",
        package_base_url: "https://ibt.org.ru/sword/packages/rawzip",
    },
];

pub fn find_repository_source(repo_name_or_id: &str) -> Option<&'static RepositorySource> {
    REPOSITORY_SOURCES.iter().find(|r| {
        r.id.eq_ignore_ascii_case(repo_name_or_id) || r.name.eq_ignore_ascii_case(repo_name_or_id)
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteModule {
    pub name: String,
    pub description: String,
    pub module_type: ModuleType,
    pub language: String,
    pub version: String,
    pub install_size: Option<u64>,
    pub repository: String,
    pub is_locked: bool,
    pub unlock_info: Option<String>,
}

impl RemoteModule {
    pub fn package_url(&self) -> String {
        if let Some(source) = find_repository_source(&self.repository) {
            source.package_url_for(&self.name)
        } else {
            format!("{}/packages/rawzip/{}.zip", CROSSWIRE_BASE, self.name)
        }
    }
}

/// Maps a SWORD `ModDrv` value to our module category.
pub fn module_type_from_driver(driver: &str) -> Option<ModuleType> {
    match driver {
        "RawText" | "zText" | "RawText4" | "zText4" => Some(ModuleType::Bible),
        "RawCom" | "zCom" | "RawCom4" | "zCom4" | "HREFCom" | "RawFiles" => Some(ModuleType::Commentary),
        "RawLD" | "zLD" | "RawLD4" => Some(ModuleType::LexiconDict),
        "RawGenBook" | "GenBook" => Some(ModuleType::GenBook),
        _ => None,
    }
}

pub const MAX_PACKAGE_DOWNLOAD_SIZE: u64 = 100 * 1024 * 1024; // 100 MB max .zip download
pub const MAX_CATALOG_DOWNLOAD_SIZE: u64 = 15 * 1024 * 1024; // 15 MB max catalog archive download
pub const MAX_ZIP_ENTRIES: usize = 500;
pub const MAX_SINGLE_FILE_SIZE: u64 = 50 * 1024 * 1024; // 50 MB
pub const MAX_TOTAL_UNCOMPRESSED_SIZE: u64 = 150 * 1024 * 1024; // 150 MB

pub const MAX_CATALOG_ENTRIES: usize = 3_000;
pub const MAX_CONF_ENTRY_SIZE: u64 = 256 * 1024; // 256 KB max for a single .conf
pub const MAX_CATALOG_UNCOMPRESSED_TOTAL: u64 = 25 * 1024 * 1024; // 25 MB max total
pub const MAX_CATALOG_CACHE_SIZE: u64 = 15 * 1024 * 1024; // 15 MB max cached catalog JSON

/// Default on-disk cache path for previously fetched remote SWORD catalogs.
pub fn catalog_cache_path() -> PathBuf {
    glib::user_cache_dir()
        .join("spatha")
        .join("catalog_cache.json")
}

/// Loads cached remote modules from `path`, returning an empty list if missing,
/// oversized, or invalid.
pub fn load_catalog_cache_from(path: &Path) -> Vec<RemoteModule> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > MAX_CATALOG_CACHE_SIZE {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let Ok(mut modules) = serde_json::from_slice::<Vec<RemoteModule>>(&bytes) else {
        return Vec::new();
    };
    modules.retain(|m| is_valid_sword_module_name(&m.name));
    modules.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| {
                a.repository
                    .to_ascii_lowercase()
                    .cmp(&b.repository.to_ascii_lowercase())
            })
    });
    modules
}

/// Atomically writes fetched remote modules to the JSON cache at `path`.
pub fn save_catalog_cache_to(path: &Path, modules: &[RemoteModule]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create cache dir: {}", e))?;
    }
    let json = serde_json::to_vec(modules)
        .map_err(|e| format!("Failed to serialize catalog cache: {}", e))?;
    if json.len() as u64 > MAX_CATALOG_CACHE_SIZE {
        return Err("Catalog cache exceeds maximum permitted size".to_string());
    }
    let seq = STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.tmp-{}-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("catalog_cache.json"),
        std::process::id(),
        seq
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, &json)
        .map_err(|e| format!("Failed to write catalog cache: {}", e))?;
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("Failed to finalize catalog cache: {}", e));
    }
    Ok(())
}

/// Deletes the cached catalog file at `path` if it exists.
pub fn delete_catalog_cache_at(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Replaces all cached/loaded entries belonging to `repo_name` with `fresh`,
/// preserving modules from other repositories and returning a deterministically sorted list.
pub fn replace_repository_modules(
    mut existing: Vec<RemoteModule>,
    repo_name: &str,
    fresh: Vec<RemoteModule>,
) -> Vec<RemoteModule> {
    existing.retain(|m| !m.repository.eq_ignore_ascii_case(repo_name));
    existing.extend(fresh);
    existing.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| {
                a.repository
                    .to_ascii_lowercase()
                    .cmp(&b.repository.to_ascii_lowercase())
            })
    });
    existing
}

/// Strict whitelist of permissible file extensions in SWORD module packages.
const ALLOWED_SWORD_EXTENSIONS: &[&str] = &[
    // SWORD module config, versification & annotations
    "conf", "v11", "ver", "ann",
    // Compressed verse/commentary triplets: book (bz*), chapter (cz*), verse (vz*)
    "bzs", "bzv", "bzz",
    "czs", "czv", "czz",
    "vzs", "vzv", "vzz",
    // Raw verse/commentary/lexicon/genbook storage & index files
    "dat", "idx", "nt", "ot", "vss", "swd", "bdt", "zdt", "zdx",
    // Documentation, markup & bundled commentary assets
    "txt", "md", "css", "xml", "osis", "thml", "imp", "htm", "html", "xhtml",
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico",
];

/// Validates that a relative file path inside a SWORD package archive has either a
/// permitted SWORD extension or an allowed extensionless SWORD data/doc filename.
fn is_allowed_sword_package_entry(rel: &Path) -> bool {
    match rel.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let ext_lower = ext.to_ascii_lowercase();
            ALLOWED_SWORD_EXTENSIONS.contains(&ext_lower.as_str())
        }
        None => {
            let name_lower = rel
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            matches!(
                name_lower.as_str(),
                "ot" | "nt"
                    | "append"
                    | "readme"
                    | "install"
                    | "license"
                    | "copying"
                    | "authors"
                    | "changelog"
            ) || (!name_lower.is_empty() && name_lower.bytes().all(|b| b.is_ascii_digit()))
        }
    }
}

/// Validates that a SWORD module name contains only safe ASCII characters
/// and cannot be used for path traversal, control injection, or filesystem escapes.
pub fn is_valid_sword_module_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return false;
    }
    let first = trimmed.chars().next().unwrap();
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && !trimmed.contains("..")
}

/// Sanitizes plain text from external repositories, stripping control characters and limiting length.
fn sanitize_metadata_text(text: &str, max_len: usize) -> String {
    let cleaned: String = text
        .chars()
        .filter(|&c| c == ' ' || (!c.is_control() && c != '\0'))
        .take(max_len)
        .collect();
    cleaned.trim().to_string()
}

/// Parses a SWORD `.conf` file into `(section_name, Vec<(key, value)>)`,
/// stripping UTF-8 BOMs and joining trailing `\` line continuations.
pub(crate) fn parse_conf_entries(content: &str) -> (String, Vec<(String, String)>) {
    let mut section_name = String::new();
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut lines = content.lines().peekable();

    while let Some(raw_line) = lines.next() {
        let mut line = raw_line.trim().trim_start_matches('\u{FEFF}').to_string();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        while line.ends_with('\\') {
            line.pop();
            if let Some(next_raw) = lines.next() {
                let next_trimmed = next_raw.trim();
                if !line.ends_with(' ') && !line.is_empty() && !next_trimmed.is_empty() {
                    line.push(' ');
                }
                line.push_str(next_trimmed);
            } else {
                break;
            }
        }

        if section_name.is_empty() && line.starts_with('[') && line.ends_with(']') {
            section_name = line[1..line.len() - 1].trim().to_string();
        } else if let Some((k, v)) = line.split_once('=') {
            entries.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    (section_name, entries)
}

/// Extracts unlock instructions / purchase link from `UnlockInfo`, `UnlockURL`, or an explicit
/// `**** ... LOCKED/UNLOCK ... ****` header banner inside `About` when `is_encrypted` is true.
/// General `About` descriptions/endorsements (which may contain unrelated links) are never returned.
pub(crate) fn extract_unlock_info(
    unlock_info: Option<&str>,
    unlock_url: Option<&str>,
    about: Option<&str>,
    is_encrypted: bool,
) -> Option<String> {
    let candidate = unlock_info
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            unlock_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            if !is_encrypted {
                return None;
            }
            let raw_about = about.map(str::trim).filter(|s| !s.is_empty())?;
            let after_open = raw_about.strip_prefix("****")?;
            let trimmed_open = after_open.trim_start_matches('*');
            let close_idx = trimmed_open.find("****")?;
            let banner = trimmed_open[..close_idx].trim();
            let upper = banner.to_ascii_uppercase();
            if banner.is_empty() || !(upper.contains("UNLOCK") || upper.contains("LOCKED")) {
                return None;
            }
            Some(banner.to_string())
        })?;

    let sanitized = sanitize_metadata_text(&candidate, 512);
    if sanitized.is_empty() {
        None
    } else {
        Some(sanitized)
    }
}

/// Parses a SWORD `.conf` file body into a catalog entry with strict field validation.
#[cfg(test)]
pub fn parse_remote_conf(content: &str) -> Option<RemoteModule> {
    parse_remote_conf_for_repo(content, CROSSWIRE_NAME)
}

/// Parses a SWORD `.conf` file body into a catalog entry tagged with the given `repo_name`.
pub fn parse_remote_conf_for_repo(content: &str, repo_name: &str) -> Option<RemoteModule> {
    let (name, entries) = parse_conf_entries(content);
    let mut description = String::new();
    let mut driver = String::new();
    let mut lang = String::from("en");
    let mut version = String::from("1.0");
    let mut install_size = None;
    let mut has_cipher_key = false;
    let mut cipher_key = String::new();
    let mut unlock_info_raw: Option<String> = None;
    let mut unlock_url_raw: Option<String> = None;
    let mut about_raw: Option<String> = None;

    for (k, v) in entries {
        let v = v.trim();
        match k.to_ascii_lowercase().as_str() {
            "description" => description = sanitize_metadata_text(v, 300),
            "moddrv" => driver = sanitize_metadata_text(v, 32),
            "lang" => lang = sanitize_metadata_text(v, 16),
            "version" => version = sanitize_metadata_text(v, 32),
            "installsize" => install_size = v.parse::<u64>().ok().filter(|&s| s <= MAX_PACKAGE_DOWNLOAD_SIZE * 2),
            "cipherkey" => {
                has_cipher_key = true;
                cipher_key = v.to_string();
            }
            "unlockinfo" => unlock_info_raw = Some(v.to_string()),
            "unlockurl" => unlock_url_raw = Some(v.to_string()),
            "about" => about_raw = Some(v.to_string()),
            _ => {}
        }
    }

    if !is_valid_sword_module_name(&name) {
        return None;
    }

    let is_locked = has_cipher_key && cipher_key.trim().is_empty();
    let unlock_info = extract_unlock_info(
        unlock_info_raw.as_deref(),
        unlock_url_raw.as_deref(),
        about_raw.as_deref(),
        is_locked,
    );

    Some(RemoteModule {
        name,
        description,
        module_type: module_type_from_driver(&driver)?,
        language: if lang.is_empty() { "en".to_string() } else { lang },
        version: if version.is_empty() { "1.0".to_string() } else { version },
        install_size,
        repository: repo_name.to_string(),
        is_locked,
        unlock_info,
    })
}

/// Parses the repository's `mods.d.tar.gz` catalog with bounds checking to resist decompression bombs.
#[cfg(test)]
pub fn parse_catalog_tar_gz(bytes: &[u8]) -> Result<Vec<RemoteModule>, String> {
    parse_catalog_tar_gz_for_repo(bytes, CROSSWIRE_NAME)
}

/// Parses a repository's `mods.d.tar.gz` catalog and tags each entry with `repo_name`.
pub fn parse_catalog_tar_gz_for_repo(bytes: &[u8], repo_name: &str) -> Result<Vec<RemoteModule>, String> {
    if bytes.len() as u64 > MAX_CATALOG_DOWNLOAD_SIZE {
        return Err("Catalog archive exceeds maximum download size limit".to_string());
    }

    let gz = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(gz);
    let mut modules = Vec::new();
    let mut total_uncompressed: u64 = 0;
    let mut entry_count: usize = 0;

    let entries = archive.entries().map_err(|e| format!("Invalid catalog archive: {}", e))?;
    for entry in entries {
        entry_count += 1;
        if entry_count > MAX_CATALOG_ENTRIES {
            return Err("Catalog archive exceeds maximum entry count limit".to_string());
        }

        let mut entry = entry.map_err(|e| format!("Invalid catalog entry: {}", e))?;

        // Reject non-regular files (symlinks, hardlinks, devices)
        if !entry.header().entry_type().is_file() {
            continue;
        }

        let size = entry.header().size().unwrap_or(0);
        if size > MAX_CONF_ENTRY_SIZE {
            continue; // Skip abnormally large .conf files
        }

        let path = match entry.path() {
            Ok(p) => p.to_path_buf(),
            Err(_) => continue,
        };

        // Path validation: must be mods.d/*.conf without directory traversal
        let path_str = path.to_string_lossy();
        if path_str.contains("..") || path_str.contains('\0') {
            continue;
        }
        let is_conf = path.starts_with("mods.d")
            && path.extension().map_or(false, |ext| ext.eq_ignore_ascii_case("conf"));
        if !is_conf {
            continue;
        }

        let mut raw = Vec::new();
        if std::io::Read::take(&mut entry, MAX_CONF_ENTRY_SIZE + 1).read_to_end(&mut raw).is_err() {
            continue;
        }
        if raw.len() as u64 > MAX_CONF_ENTRY_SIZE {
            continue;
        }

        total_uncompressed += raw.len() as u64;
        if total_uncompressed > MAX_CATALOG_UNCOMPRESSED_TOTAL {
            return Err("Catalog archive uncompressed size exceeds security threshold".to_string());
        }

        let content = super::bible_db::decode_sword_bytes(&raw);
        if let Some(m) = parse_remote_conf_for_repo(&content, repo_name) {
            modules.push(m);
        }
    }

    modules.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(modules)
}

/// Supported local SWORD module archive formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPackageFormat {
    Zip,
    TarGz,
}

/// A validated SWORD module package extracted into a temporary staging directory.
/// If dropped without being committed, its staging directory is removed automatically.
pub struct StagedModulePackage {
    pub module: RemoteModule,
    pub conf_rel_path: PathBuf,
    staging_dir: PathBuf,
    relative_files: Vec<PathBuf>,
    committed: bool,
}

impl Drop for StagedModulePackage {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_dir_all(&self.staging_dir);
        }
    }
}

/// A committed package install that can be rolled back cleanly if post-install indexing fails.
pub struct CommittedPackage {
    pub conf_path: PathBuf,
    dest: PathBuf,
    backup_dir: Option<PathBuf>,
    backed_up_files: Vec<PathBuf>,
    newly_created_files: Vec<PathBuf>,
    finalized: bool,
}

impl CommittedPackage {
    /// Marks the installation as finalized and deletes any temporary backup of overwritten files.
    pub fn finish(mut self) {
        self.finalized = true;
        if let Some(ref backup) = self.backup_dir {
            let _ = std::fs::remove_dir_all(backup);
        }
    }

    /// Reverts the installation, restoring overwritten files and deleting newly created files.
    pub fn rollback(mut self) {
        self.rollback_inner();
    }

    fn rollback_inner(&mut self) {
        if self.finalized {
            return;
        }
        self.finalized = true;

        for rel in &self.newly_created_files {
            let path = self.dest.join(rel);
            let _ = std::fs::remove_file(&path);
        }

        if let Some(ref backup) = self.backup_dir {
            for rel in &self.backed_up_files {
                let backed_up = backup.join(rel);
                let target = self.dest.join(rel);
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if std::fs::rename(&backed_up, &target).is_err() {
                    let _ = std::fs::copy(&backed_up, &target);
                }
            }
            let _ = std::fs::remove_dir_all(backup);
        }
    }
}

impl Drop for CommittedPackage {
    fn drop(&mut self) {
        if !self.finalized {
            self.rollback_inner();
        }
    }
}

static STAGING_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn unique_temp_dir(dest: &Path, prefix: &str) -> PathBuf {
    let seq = STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dest.join(format!(".{}-{}-{}-{}", prefix, std::process::id(), nanos, seq))
}

/// Detects the archive format of a local SWORD module package from its filename.
pub fn detect_local_package_format(path: &Path) -> Result<LocalPackageFormat, String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".zip") {
        Ok(LocalPackageFormat::Zip)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Ok(LocalPackageFormat::TarGz)
    } else {
        Err(tr("Unsupported package format. Please select a .zip, .tar.gz, or .tgz SWORD module archive."))
    }
}

/// Normalizes and validates an archive entry path, ensuring it stays strictly under
/// `mods.d/` or `modules/` without traversal, backslashes, or non-normal components.
/// Leading `./` prefixes (common in `.tar.gz` archives) are stripped safely.
/// Returns `Ok(None)` for a bare `.` root directory entry.
fn normalize_archive_entry_path(raw_name: &str, raw_path: &Path) -> Result<Option<PathBuf>, String> {
    if raw_name.contains('\0') || raw_name.contains('\\') {
        return Err(format!(
            "Security violation: Invalid or unsafe path in package: {:?}",
            raw_name
        ));
    }

    let mut normalized = PathBuf::new();
    let mut saw_non_curdir = false;
    for component in raw_path.components() {
        match component {
            std::path::Component::CurDir if !saw_non_curdir => {
                // Allow leading "./" prefix (common in tarballs created with `tar -czf mod.tar.gz .`)
                continue;
            }
            std::path::Component::Normal(s) => {
                saw_non_curdir = true;
                let s_str = s.to_string_lossy();
                if s_str.contains("..") || s_str.contains('\0') {
                    return Err(format!(
                        "Security violation: Suspicious path component {:?}",
                        s
                    ));
                }
                normalized.push(s);
            }
            _ => {
                return Err(format!(
                    "Security violation: Non-normal path component in {:?}",
                    raw_path
                ));
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Ok(None);
    }

    if !normalized.starts_with("mods.d") && !normalized.starts_with("modules") {
        return Err(format!(
            "Security violation: Package contains unauthorized path outside mods.d/modules: {:?}",
            normalized
        ));
    }

    Ok(Some(normalized))
}

fn validate_conf_data_path(raw_data_path: &str) -> Result<PathBuf, String> {
    let trimmed = raw_data_path.trim();
    if trimmed.is_empty() {
        return Err("Module configuration (.conf) is missing a DataPath entry.".to_string());
    }
    if trimmed.contains('\0') || trimmed.contains('\\') {
        return Err(format!(
            "Security violation: Invalid DataPath in module configuration: {:?}",
            trimmed
        ));
    }

    let mut normalized = PathBuf::new();
    let mut saw_non_curdir = false;
    for component in Path::new(trimmed).components() {
        match component {
            std::path::Component::CurDir if !saw_non_curdir => continue,
            std::path::Component::Normal(s) => {
                saw_non_curdir = true;
                let s_str = s.to_string_lossy();
                if s_str.contains("..") || s_str.contains('\0') {
                    return Err(format!(
                        "Security violation: Unsafe DataPath in module configuration: {:?}",
                        trimmed
                    ));
                }
                normalized.push(s);
            }
            _ => {
                return Err(format!(
                    "Security violation: Non-relative DataPath in module configuration: {:?}",
                    trimmed
                ));
            }
        }
    }

    if !normalized.starts_with("modules") || normalized == Path::new("modules") {
        return Err(format!(
            "Security violation: DataPath must point inside modules/: {:?}",
            trimmed
        ));
    }

    Ok(normalized)
}

fn write_bounded_staged_file<R: Read>(
    reader: R,
    staging_dir: &Path,
    rel: &Path,
    declared_size: u64,
    total_uncompressed: &mut u64,
) -> Result<(), String> {
    if declared_size > MAX_SINGLE_FILE_SIZE {
        return Err(format!(
            "Security violation: File {:?} exceeds max single file limit ({} bytes)",
            rel, declared_size
        ));
    }

    let staging_out = staging_dir.join(rel);
    if let Some(parent) = staging_out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut out = std::fs::File::create(&staging_out).map_err(|e| e.to_string())?;
    let mut take_reader = std::io::Read::take(reader, MAX_SINGLE_FILE_SIZE + 1);
    let copied = std::io::copy(&mut take_reader, &mut out).map_err(|e| e.to_string())?;

    if copied > MAX_SINGLE_FILE_SIZE {
        return Err(format!(
            "Security violation: Decompression bomb detected in {:?}",
            rel
        ));
    }

    *total_uncompressed += copied;
    if *total_uncompressed > MAX_TOTAL_UNCOMPRESSED_SIZE {
        return Err(format!(
            "Security violation: Cumulative package size exceeded limit ({} MB)",
            MAX_TOTAL_UNCOMPRESSED_SIZE / (1024 * 1024)
        ));
    }

    Ok(())
}

fn extract_zip_reader_to_staging<R: Read + std::io::Seek>(
    reader: R,
    staging_dir: &Path,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| tr_fmt("Invalid module package: {}", &[&e.to_string()]))?;

    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!(
            "Security violation: Package contains too many entries ({} > {})",
            archive.len(),
            MAX_ZIP_ENTRIES
        ));
    }

    let mut total_uncompressed: u64 = 0;
    let mut extracted_relative_files: Vec<PathBuf> = Vec::new();
    let mut conf_rel_paths: Vec<PathBuf> = Vec::new();

    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| tr_fmt("Corrupt module package: {}", &[&e.to_string()]))?;

        let raw_name = file
            .name()
            .map_err(|e| tr_fmt("Corrupt module package: {}", &[&e.to_string()]))?
            .into_owned();
        if file.enclosed_name().is_none() {
            return Err(format!(
                "Security violation: Invalid or unsafe path in package: {:?}",
                raw_name
            ));
        }

        // Check the stored name, not `enclosed_name()`, which strips roots and resolves `..`.
        let Some(rel) = normalize_archive_entry_path(&raw_name, Path::new(&raw_name))? else {
            if file.is_dir() {
                continue;
            }
            return Err(format!(
                "Security violation: Invalid or unsafe path in package: {:?}",
                raw_name
            ));
        };

        // Reject symbolic links and special Unix file types (FIFOs, sockets, devices)
        if let Some(mode) = file.unix_mode() {
            let file_type = mode & 0o170000;
            if file_type == 0o120000 {
                return Err(format!(
                    "Security violation: Symbolic link forbidden in package: {:?}",
                    rel
                ));
            }
            if !file.is_dir() && file_type != 0 && file_type != 0o100000 {
                return Err(format!(
                    "Security violation: Special file forbidden in package: {:?}",
                    rel
                ));
            }
        }

        // Skip directory entries (standard zip directory entries have 0755 permissions).
        if file.is_dir() {
            continue;
        }

        // Reject executable permissions on regular files
        if let Some(mode) = file.unix_mode() {
            if mode & 0o111 != 0 {
                return Err(format!(
                    "Security violation: Executable permissions forbidden in package: {:?}",
                    rel
                ));
            }
        }

        if !is_allowed_sword_package_entry(&rel) {
            let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
            return Err(format!(
                "Security violation: Prohibited file extension '.{}' in package: {:?}",
                ext, rel
            ));
        }

        let declared_size = file.size();
        write_bounded_staged_file(
            file,
            staging_dir,
            &rel,
            declared_size,
            &mut total_uncompressed,
        )?;

        if rel
            .extension()
            .map_or(false, |e| e.eq_ignore_ascii_case("conf"))
        {
            conf_rel_paths.push(rel.clone());
        }
        extracted_relative_files.push(rel);
    }

    Ok((extracted_relative_files, conf_rel_paths))
}

fn extract_tar_gz_reader_to_staging<R: Read>(
    reader: R,
    staging_dir: &Path,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let gz = flate2::read::GzDecoder::new(reader);
    let mut archive = tar::Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| tr_fmt("Invalid module package: {}", &[&e.to_string()]))?;

    let mut total_uncompressed: u64 = 0;
    let mut entry_count: usize = 0;
    let mut extracted_relative_files: Vec<PathBuf> = Vec::new();
    let mut conf_rel_paths: Vec<PathBuf> = Vec::new();

    for entry in entries {
        entry_count += 1;
        if entry_count > MAX_ZIP_ENTRIES {
            return Err(format!(
                "Security violation: Package contains too many entries (> {})",
                MAX_ZIP_ENTRIES
            ));
        }

        let entry = entry.map_err(|e| tr_fmt("Corrupt module package: {}", &[&e.to_string()]))?;
        let entry_type = entry.header().entry_type();

        let raw_path = entry
            .path()
            .map_err(|e| format!("Invalid path in module archive: {}", e))?
            .to_path_buf();
        let raw_name = raw_path.to_string_lossy().to_string();

        if entry_type.is_dir() {
            // Still validate directory path so traversal dirs cannot sneak in
            let _ = normalize_archive_entry_path(&raw_name, &raw_path)?;
            continue;
        }

        if !entry_type.is_file() {
            return Err(format!(
                "Security violation: Symlink or special file forbidden in package: {:?}",
                raw_path
            ));
        }

        let Some(rel) = normalize_archive_entry_path(&raw_name, &raw_path)? else {
            return Err(format!(
                "Security violation: Invalid or unsafe path in package: {:?}",
                raw_name
            ));
        };

        if let Ok(mode) = entry.header().mode() {
            if mode & 0o111 != 0 {
                return Err(format!(
                    "Security violation: Executable permissions forbidden in package: {:?}",
                    rel
                ));
            }
        }

        if !is_allowed_sword_package_entry(&rel) {
            let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
            return Err(format!(
                "Security violation: Prohibited file extension '.{}' in package: {:?}",
                ext, rel
            ));
        }

        let declared_size = entry.header().size().unwrap_or(0);
        write_bounded_staged_file(
            entry,
            staging_dir,
            &rel,
            declared_size,
            &mut total_uncompressed,
        )?;

        if rel
            .extension()
            .map_or(false, |e| e.eq_ignore_ascii_case("conf"))
        {
            conf_rel_paths.push(rel.clone());
        }
        extracted_relative_files.push(rel);
    }

    Ok((extracted_relative_files, conf_rel_paths))
}

fn validate_staged_module_metadata(
    staging_dir: &Path,
    conf_rel_paths: &[PathBuf],
    relative_files: &[PathBuf],
) -> Result<(RemoteModule, PathBuf), String> {
    let top_level_confs: Vec<&PathBuf> = conf_rel_paths
        .iter()
        .filter(|p| p.parent() == Some(Path::new("mods.d")))
        .collect();

    if top_level_confs.is_empty() {
        return Err(
            tr("Package archive contains no module configuration (.conf) file in mods.d/.")
        );
    }
    if top_level_confs.len() > 1 {
        return Err(tr_fmt(
            "Package contains multiple module configuration (.conf) files ({}). Please install one module at a time.",
            &[&top_level_confs.len().to_string()],
        ));
    }

    let conf_rel = top_level_confs[0].clone();
    let conf_abs = staging_dir.join(&conf_rel);
    let conf_meta = std::fs::metadata(&conf_abs).map_err(|e| e.to_string())?;
    if conf_meta.len() > MAX_CONF_ENTRY_SIZE {
        return Err(format!(
            "Security violation: Configuration file {:?} exceeds maximum size limit ({} KB)",
            conf_rel,
            MAX_CONF_ENTRY_SIZE / 1024
        ));
    }

    let raw = std::fs::read(&conf_abs).map_err(|e| e.to_string())?;
    let content = super::bible_db::decode_sword_bytes(&raw);
    let (name, entries) = parse_conf_entries(&content);

    if !is_valid_sword_module_name(&name) {
        return Err(format!(
            "Invalid module name {:?} in configuration file.",
            name
        ));
    }

    let driver = entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("moddrv"))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    if driver.is_empty() {
        return Err("Module configuration (.conf) is missing a ModDrv entry.".to_string());
    }

    let mod_type = module_type_from_driver(&driver).ok_or_else(|| {
        tr_fmt(
            "Unsupported SWORD module driver '{}'. Only Bible and Commentary modules are supported.",
            &[&driver],
        )
    })?;
    if !matches!(mod_type, ModuleType::Bible | ModuleType::Commentary) {
        return Err(tr_fmt(
            "Unsupported module type ({}). Only Bible and Commentary SWORD modules can be installed.",
            &[&format!("{:?}", mod_type)],
        ));
    }

    let data_path_raw = entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("datapath"))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    let data_path_rel = validate_conf_data_path(&data_path_raw)?;

    let has_matching_data_file = relative_files
        .iter()
        .any(|f| f.starts_with(&data_path_rel) || f.parent().map_or(false, |p| p.starts_with(&data_path_rel)));
    if !has_matching_data_file {
        return Err(tr_fmt(
            "Package is missing module data files under '{}'.",
            &[&data_path_rel.display().to_string()],
        ));
    }

    let module = parse_remote_conf_for_repo(&content, "Local").ok_or_else(|| {
        "Failed to parse module metadata from configuration (.conf) file.".to_string()
    })?;

    Ok((module, conf_rel))
}

/// Validates and extracts a local `.zip`, `.tar.gz`, or `.tgz` SWORD Bible or Commentary
/// archive into a staging directory inside `dest`, without modifying any installed files.
pub fn stage_local_module_package(
    archive_path: &Path,
    dest: &Path,
) -> Result<StagedModulePackage, String> {
    let format = detect_local_package_format(archive_path)?;

    let meta = std::fs::metadata(archive_path)
        .map_err(|e| tr_fmt("Could not read package file: {}", &[&e.to_string()]))?;
    if !meta.is_file() {
        return Err(tr("Selected path is not a regular file."));
    }
    if meta.len() == 0 {
        return Err(tr("Selected package file is empty."));
    }
    if meta.len() > MAX_PACKAGE_DOWNLOAD_SIZE {
        return Err(format!(
            "Security violation: Package size ({} bytes) exceeds limit ({} MB)",
            meta.len(),
            MAX_PACKAGE_DOWNLOAD_SIZE / (1024 * 1024)
        ));
    }

    let file = std::fs::File::open(archive_path)
        .map_err(|e| tr_fmt("Could not open package file: {}", &[&e.to_string()]))?;
    let buf_reader = std::io::BufReader::new(file);

    let staging_dir = unique_temp_dir(dest, "staging-spatha");
    let _ = std::fs::remove_dir_all(&staging_dir);
    std::fs::create_dir_all(&staging_dir).map_err(|e| e.to_string())?;

    let extraction = match format {
        LocalPackageFormat::Zip => extract_zip_reader_to_staging(buf_reader, &staging_dir),
        LocalPackageFormat::TarGz => extract_tar_gz_reader_to_staging(buf_reader, &staging_dir),
    };

    let (relative_files, conf_rel_paths) = match extraction {
        Ok(res) => res,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(e);
        }
    };

    let (module, conf_rel_path) =
        match validate_staged_module_metadata(&staging_dir, &conf_rel_paths, &relative_files) {
            Ok(res) => res,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(e);
            }
        };

    Ok(StagedModulePackage {
        module,
        conf_rel_path,
        staging_dir,
        relative_files,
        committed: false,
    })
}

/// Moves a validated staged package into `dest`, backing up any overwritten files so the
/// caller can roll back cleanly if post-install indexing fails.
pub fn commit_staged_package(
    mut staged: StagedModulePackage,
    dest: &Path,
) -> Result<CommittedPackage, String> {
    let mut backup_dir: Option<PathBuf> = None;
    let mut backed_up_files: Vec<PathBuf> = Vec::new();
    let mut newly_created_files: Vec<PathBuf> = Vec::new();

    for rel in &staged.relative_files {
        let staged_file = staged.staging_dir.join(rel);
        let final_dest = dest.join(rel);
        if let Some(parent) = final_dest.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                let mut cp = CommittedPackage {
                    conf_path: dest.join(&staged.conf_rel_path),
                    dest: dest.to_path_buf(),
                    backup_dir,
                    backed_up_files,
                    newly_created_files,
                    finalized: false,
                };
                cp.rollback_inner();
                return Err(format!("Failed to create directory for {:?}: {}", rel, e));
            }
        }

        if final_dest.exists() {
            let bdir = backup_dir.get_or_insert_with(|| unique_temp_dir(dest, "backup-spatha"));
            let backup_file = bdir.join(rel);
            if let Some(parent) = backup_file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::rename(&final_dest, &backup_file).is_err() {
                if let Err(e) = std::fs::copy(&final_dest, &backup_file) {
                    let mut cp = CommittedPackage {
                        conf_path: dest.join(&staged.conf_rel_path),
                        dest: dest.to_path_buf(),
                        backup_dir,
                        backed_up_files,
                        newly_created_files,
                        finalized: false,
                    };
                    cp.rollback_inner();
                    return Err(format!("Failed to back up existing file {:?}: {}", rel, e));
                }
            }
            backed_up_files.push(rel.clone());
        } else {
            newly_created_files.push(rel.clone());
        }

        if let Err(e) = std::fs::rename(&staged_file, &final_dest) {
            if std::fs::copy(&staged_file, &final_dest).is_err() {
                let mut cp = CommittedPackage {
                    conf_path: dest.join(&staged.conf_rel_path),
                    dest: dest.to_path_buf(),
                    backup_dir,
                    backed_up_files,
                    newly_created_files,
                    finalized: false,
                };
                cp.rollback_inner();
                return Err(format!("Failed to install module file {:?}: {}", rel, e));
            }
        }
    }

    staged.committed = true;
    let _ = std::fs::remove_dir_all(&staged.staging_dir);

    Ok(CommittedPackage {
        conf_path: dest.join(&staged.conf_rel_path),
        dest: dest.to_path_buf(),
        backup_dir,
        backed_up_files,
        newly_created_files,
        finalized: false,
    })
}

/// Extracts a SWORD module package (.zip) into a SWORD data directory with sandboxing:
/// - Rejects zip bombs (limits entry count, individual file size, and total uncompressed bytes).
/// - Rejects path traversal (Zip Slip: rejects `..`, absolute paths, symlinks, and files outside mods.d/ or modules/).
/// - Rejects prohibited file types and executable permissions.
/// - Unpacks into a temporary staging folder and only commits files atomically upon complete verification.
pub fn extract_module_zip(bytes: &[u8], dest: &Path) -> Result<Option<PathBuf>, String> {
    if bytes.len() as u64 > MAX_PACKAGE_DOWNLOAD_SIZE {
        return Err(format!(
            "Security violation: Package size ({} bytes) exceeds limit ({} MB)",
            bytes.len(),
            MAX_PACKAGE_DOWNLOAD_SIZE / (1024 * 1024)
        ));
    }

    // Create a staging directory to prevent leaving partial or malicious files on error
    let staging_dir = unique_temp_dir(dest, "staging-spatha");
    let _ = std::fs::remove_dir_all(&staging_dir);
    std::fs::create_dir_all(&staging_dir).map_err(|e| e.to_string())?;

    let reader = std::io::Cursor::new(bytes);
    let (extracted_relative_files, conf_rel_paths) =
        match extract_zip_reader_to_staging(reader, &staging_dir) {
            Ok(res) => res,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(e);
            }
        };

    // Move validated files from staging to dest atomically
    for rel in extracted_relative_files {
        let staged_file = staging_dir.join(&rel);
        let final_dest = dest.join(&rel);
        if let Some(parent) = final_dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::rename(&staged_file, &final_dest) {
            // Fallback to copy if cross-device rename fails
            if std::fs::copy(&staged_file, &final_dest).is_err() {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(format!("Failed to install module file {:?}: {}", rel, e));
            }
        }
    }

    let _ = std::fs::remove_dir_all(&staging_dir);
    Ok(conf_rel_paths.into_iter().last().map(|r| dest.join(r)))
}

/// Validates repository URLs to enforce HTTPS and trusted hosts.
pub fn validate_download_url(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err(format!("Security violation: Only HTTPS URLs are permitted (got '{}')", url));
    }

    let uri = glib::Uri::parse(url, glib::UriFlags::NONE)
        .map_err(|e| format!("Invalid URL '{}': {}", url, e))?;
    let host = uri
        .host()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| format!("Security violation: URL '{}' has no host", url))?;
    let is_trusted_host = host == "crosswire.org"
        || host.ends_with(".crosswire.org")
        || host == "ebible.org"
        || host.ends_with(".ebible.org")
        || host == "ibt.org.ru"
        || host.ends_with(".ibt.org.ru");

    if !is_trusted_host {
        return Err(format!("Security violation: Untrusted repository host '{}'", host));
    }

    Ok(host)
}

static NETWORK_ACCESS_APPROVED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Returns whether the user has approved making network connections to remote repositories.
pub fn is_network_access_approved() -> bool {
    NETWORK_ACCESS_APPROVED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Updates whether the application is permitted to make network connections.
pub fn set_network_access_approved(approved: bool) {
    NETWORK_ACCESS_APPROVED.store(approved, std::sync::atomic::Ordering::SeqCst);
}

/// Fails closed unless the user has explicitly approved network access.
pub fn check_network_access_allowed(approved: bool) -> Result<(), String> {
    if approved {
        Ok(())
    } else {
        Err("Network access blocked: permission has not been granted by the user.".to_string())
    }
}

/// Downloads a URL with libsoup, reporting `(received, total)` progress.
/// Enforces explicit user approval, HTTPS, trusted host allowlisting, and strict byte limits to defend against DoS and MitM attacks.
pub async fn download_bytes<F: Fn(u64, Option<u64>)>(url: &str, on_progress: F) -> Result<Vec<u8>, String> {
    // 0. Anti-persecution gate: never open a network connection without explicit user approval
    check_network_access_allowed(is_network_access_approved())?;

    // 1. Strict protocol and host allowlist validation
    let _host = validate_download_url(url)?;

    let session = soup::Session::new();
    session.set_user_agent(concat!("Spatha/", env!("CARGO_PKG_VERSION")));

    let msg = soup::Message::new("GET", url).map_err(|e| format!("Invalid URL {}: {}", url, e))?;
    let stream = session
        .send_future(&msg, glib::Priority::DEFAULT)
        .await
        .map_err(|e| tr_fmt("Network error: {}", &[&e.to_string()]))?;

    let status = msg.status();
    if status != soup::Status::Ok {
        return Err(tr_fmt(
            "Server returned HTTP {} for {}",
            &[&format!("{:?}", status), url],
        ));
    }

    let total = msg
        .response_headers()
        .map(|h| h.content_length())
        .filter(|&len| len > 0)
        .map(|len| len as u64);

    // 3. Content-Length check against maximum download size
    if let Some(declared_total) = total {
        if declared_total > MAX_PACKAGE_DOWNLOAD_SIZE {
            return Err(format!(
                "Security violation: Content-Length {} exceeds maximum limit ({} MB)",
                declared_total,
                MAX_PACKAGE_DOWNLOAD_SIZE / (1024 * 1024)
            ));
        }
    }

    // 4. Safe buffer pre-allocation (clamp to 10 MB max initial capacity)
    let initial_cap = total.unwrap_or(0).min(10 * 1024 * 1024) as usize;
    let mut buf: Vec<u8> = Vec::with_capacity(initial_cap);
    on_progress(0, total);

    // 5. Streaming limit check
    loop {
        check_network_access_allowed(is_network_access_approved())?;

        let chunk = stream
            .read_bytes_future(64 * 1024, glib::Priority::DEFAULT)
            .await
            .map_err(|e| tr_fmt("Download interrupted: {}", &[&e.to_string()]))?;
        if chunk.is_empty() {
            break;
        }

        if buf.len() as u64 + chunk.len() as u64 > MAX_PACKAGE_DOWNLOAD_SIZE {
            return Err(format!(
                "Security violation: Download exceeded maximum permitted size of {} MB",
                MAX_PACKAGE_DOWNLOAD_SIZE / (1024 * 1024)
            ));
        }

        buf.extend_from_slice(&chunk);
        on_progress(buf.len() as u64, total);
    }
    let _ = stream.close_future(glib::Priority::DEFAULT).await;
    Ok(buf)
}

/// The user's preferred language as a SWORD/ISO language code (e.g. "en", "es", "pt").
pub fn user_language_code() -> String {
    for name in glib::language_names() {
        let name = name.as_str();
        if name == "C" || name == "POSIX" || name.starts_with("C.") {
            continue;
        }
        let code: String = name
            .split(|c| c == '_' || c == '.' || c == '@')
            .next()
            .unwrap_or("")
            .to_string();
        if !code.is_empty() {
            return code;
        }
    }
    "en".to_string()
}

/// Looks up an ISO 639-3 language name in the system's `iso-codes` translations.
fn localized_iso_language_name(name: &str) -> Option<String> {
    const DOMAIN: &str = "iso_639-3";
    static CODESET: std::sync::Once = std::sync::Once::new();
    if crate::i18n::active_language() == "en" {
        return None;
    }
    CODESET.call_once(|| {
        let _ = gettextrs::bind_textdomain_codeset(DOMAIN, "UTF-8");
    });
    Some(gettextrs::dgettext(DOMAIN, name)).filter(|translated| translated != name)
}

/// Localizes the category prefix of low-level package safety errors. The technical detail
/// after it (paths, limits) stays in English so it can be searched and reported.
pub fn localize_error(message: &str) -> String {
    match message.strip_prefix("Security violation: ") {
        Some(detail) => tr_fmt("Security violation: {}", &[detail]),
        None => message.to_string(),
    }
}

/// Human-readable name for SWORD language codes (supports ISO 639-1 2-letter and ISO 639-3 3-letter codes).
pub fn language_display_name(code: &str) -> String {
    if is_language_divider(code) {
        return LANGUAGE_DIVIDER_LABEL.to_string();
    }
    let base_raw = code.split(|c| c == '-' || c == '_').next().unwrap_or(code);
    let base_lower = base_raw.to_ascii_lowercase();
    let base = base_lower.as_str();

    // Custom display names for biblical/ancient languages and cleaner labels
    let custom_name = match base {
        "cu" | "chu" => Some("Church Slavonic"),
        "el" | "ell" => Some("Greek (Modern)"),
        "enm" => Some("Middle English"),
        "gd" | "gla" => Some("Scottish Gaelic"),
        "got" => Some("Gothic"),
        "grc" => Some("Greek (Ancient)"),
        "hbo" => Some("Hebrew (Ancient)"),
        "he" | "heb" => Some("Hebrew"),
        "ht" | "hat" => Some("Haitian Creole"),
        "mi" | "mri" => Some("Māori"),
        "nb" | "nob" => Some("Norwegian Bokmål"),
        "nn" | "nno" => Some("Norwegian Nynorsk"),
        "pes" | "prs" => Some("Persian"),
        "sml" => Some("Central Sama"),
        "syr" | "syc" => Some("Syriac"),
        "zhs" => Some("Chinese (Simplified)"),
        "zht" => Some("Chinese (Traditional)"),
        _ => None,
    };

    let iso_name = match base.len() {
        2 => isolang::Language::from_639_1(base).map(|l| l.to_name()),
        3 => isolang::Language::from_639_3(base).map(|l| l.to_name()),
        _ => None,
    };
    let resolved_name = iso_name
        .and_then(localized_iso_language_name)
        .or_else(|| custom_name.or(iso_name).map(tr));

    match resolved_name {
        Some(name) if !name.is_empty() => {
            if base_raw != code {
                format!("{} ({})", name, code)
            } else {
                name
            }
        }
        _ => code.to_string(),
    }
}

/// Special sentinel code used to represent a visual divider row in the language dropdown.
pub const LANGUAGE_DIVIDER_CODE: &str = "---";

/// Visual divider label rendered in the language selector dropdown.
pub const LANGUAGE_DIVIDER_LABEL: &str = "────────────────────";

/// The 20 most widely spoken / major world languages (by ISO 639-1 / 639-3 base code).
pub const TOP_USER_LANGUAGES: &[&str] = &[
    "en",  // English
    "zh",  // Chinese
    "zhs", // Chinese (Simplified)
    "zht", // Chinese (Traditional)
    "hi",  // Hindi
    "es",  // Spanish
    "fr",  // French
    "ar",  // Arabic
    "bn",  // Bengali
    "pt",  // Portuguese
    "ru",  // Russian
    "ur",  // Urdu
    "id",  // Indonesian
    "de",  // German
    "ja",  // Japanese
    "sw",  // Swahili
    "mr",  // Marathi
    "te",  // Telugu
    "tr",  // Turkish
    "ta",  // Tamil
    "vi",  // Vietnamese
    "ko",  // Korean
];

/// Whether a language code is the visual divider sentinel.
pub fn is_language_divider(code: &str) -> bool {
    code == LANGUAGE_DIVIDER_CODE
}

/// Whether a language code belongs to the top 20 user languages tier.
pub fn is_top_user_language(code: &str) -> bool {
    let base = code.split(|c| c == '-' || c == '_').next().unwrap_or(code);
    TOP_USER_LANGUAGES
        .iter()
        .any(|top| top.eq_ignore_ascii_case(base) || top.eq_ignore_ascii_case(code))
}

/// Distinct language codes present in a catalog for Bibles and commentaries,
/// grouped into:
/// 1. System language (at the top)
/// 2. Divider (`LANGUAGE_DIVIDER_CODE`)
/// 3. Top 20 user languages (in alphabetical order by display name)
/// 4. Divider (`LANGUAGE_DIVIDER_CODE`)
/// 5. Remaining languages (in alphabetical order by display name)
pub fn catalog_languages(modules: &[RemoteModule]) -> Vec<String> {
    catalog_languages_with_priority(modules, &user_language_code())
}

/// Distinct language codes present in a catalog, organized into three tiers separated by
/// `LANGUAGE_DIVIDER_CODE`:
/// 1. `priority_lang` (exact match first, followed by any regional variants of `priority_lang`)
/// 2. Top 20 user languages in alphabetical order
/// 3. All remaining languages in alphabetical order
pub fn catalog_languages_with_priority(modules: &[RemoteModule], priority_lang: &str) -> Vec<String> {
    let set: BTreeSet<String> = modules
        .iter()
        .filter(|m| matches!(m.module_type, ModuleType::Bible | ModuleType::Commentary))
        .map(|m| m.language.clone())
        .collect();
    let priority_base = priority_lang
        .split(|c| c == '-' || c == '_')
        .next()
        .unwrap_or(priority_lang);

    let mut system_tier: Vec<String> = Vec::new();
    let mut top_20_tier: Vec<String> = Vec::new();
    let mut rest_tier: Vec<String> = Vec::new();

    for lang in set {
        let base = lang.split(|c| c == '-' || c == '_').next().unwrap_or(&lang);
        if lang.eq_ignore_ascii_case(priority_lang)
            || lang.eq_ignore_ascii_case(priority_base)
            || base.eq_ignore_ascii_case(priority_base)
        {
            system_tier.push(lang);
        } else if is_top_user_language(&lang) {
            top_20_tier.push(lang);
        } else {
            rest_tier.push(lang);
        }
    }

    let alpha_cmp = |a: &String, b: &String| {
        language_display_name(a)
            .to_lowercase()
            .cmp(&language_display_name(b).to_lowercase())
    };

    system_tier.sort_by(|a, b| {
        let a_exact = a.eq_ignore_ascii_case(priority_lang) || a.eq_ignore_ascii_case(priority_base);
        let b_exact = b.eq_ignore_ascii_case(priority_lang) || b.eq_ignore_ascii_case(priority_base);
        if a_exact != b_exact {
            return b_exact.cmp(&a_exact);
        }
        alpha_cmp(a, b)
    });
    top_20_tier.sort_by(alpha_cmp);
    rest_tier.sort_by(alpha_cmp);

    let mut result: Vec<String> = Vec::new();
    if !system_tier.is_empty() {
        result.extend(system_tier);
    }
    if !top_20_tier.is_empty() {
        if !result.is_empty() {
            result.push(LANGUAGE_DIVIDER_CODE.to_string());
        }
        result.extend(top_20_tier);
    }
    if !rest_tier.is_empty() {
        if !result.is_empty() {
            result.push(LANGUAGE_DIVIDER_CODE.to_string());
        }
        result.extend(rest_tier);
    }

    result
}

/// Whether a module language matches the selected language code.
/// Regional variants (e.g. "en-GB") are listed as separate languages.
pub fn language_matches(module_lang: &str, selected: &str) -> bool {
    module_lang.eq_ignore_ascii_case(selected)
}

/// Normalizes a SWORD module language code into a standard BCP 47 language tag
/// suitable for HTML `lang` attributes (e.g. resolving `zhs` -> `zh-Hans`, `zht` -> `zh-Hant`
/// for accurate CJK Han unification glyph selection).
pub fn normalize_bcp47_lang(code: &str) -> String {
    let trimmed = code.trim().replace('_', "-");
    if trimmed.is_empty() {
        return "en".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "zhs" | "zh-cn" | "zh-sg" | "zh-hans" | "cmn-hans" => "zh-Hans".to_string(),
        "zht" | "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant" | "cmn-hant" => "zh-Hant".to_string(),
        "zh" | "cmn" => "zh-Hans".to_string(),
        "jpn" => "ja".to_string(),
        "kor" => "ko".to_string(),
        "hbo" | "heb" => "he".to_string(),
        "ara" | "arb" => "ar".to_string(),
        "urd" => "ur".to_string(),
        "fas" | "pes" | "prs" => "fa".to_string(),
        "syr" | "syc" => "syr".to_string(),
        _ => trimmed,
    }
}

/// Whether a SWORD language code uses a Right-to-Left (RTL) script.
pub fn is_rtl_language(code: &str) -> bool {
    let base = code
        .trim()
        .split(|c| c == '-' || c == '_')
        .next()
        .unwrap_or(code)
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "ar" | "ara"
            | "arb"
            | "ary"
            | "arz"
            | "arc"
            | "ckb"
            | "dv"
            | "div"
            | "fa"
            | "fas"
            | "pes"
            | "prs"
            | "glk"
            | "he"
            | "heb"
            | "hbo"
            | "iw"
            | "ks"
            | "kas"
            | "ku"
            | "kur"
            | "mzn"
            | "nqo"
            | "pnb"
            | "ps"
            | "pus"
            | "pbt"
            | "pbu"
            | "sd"
            | "snd"
            | "syr"
            | "syc"
            | "ug"
            | "uig"
            | "ur"
            | "urd"
            | "yi"
            | "yid"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CONF: &str = "[KJV]\nDataPath=./modules/texts/ztext/kjv/\nModDrv=zText\nLang=en\nVersion=3.1\nInstallSize=4500000\nDescription=King James Version (1769)\n";

    #[test]
    fn test_parse_remote_conf() {
        let m = parse_remote_conf(SAMPLE_CONF).expect("conf should parse");
        assert_eq!(m.name, "KJV");
        assert_eq!(m.module_type, ModuleType::Bible);
        assert_eq!(m.language, "en");
        assert_eq!(m.install_size, Some(4_500_000));
        assert!(m.package_url().ends_with("/packages/rawzip/KJV.zip"));
    }

    #[test]
    fn test_lockman_and_ebible_package_urls() {
        let nasb_conf = "[NASB]\nModDrv=zText\nLang=en\nVersion=2.0\nDescription=New American Standard Bible - NASB 2020\n";
        let nasb = parse_remote_conf_for_repo(nasb_conf, "Lockman Foundation").expect("NASB conf should parse");
        assert_eq!(
            nasb.package_url(),
            "https://crosswire.org/ftpmirror/pub/sword/lockmanraw/packages/NASB.zip"
        );

        let ebible = parse_remote_conf_for_repo(SAMPLE_CONF, "eBible.org").expect("eBible conf should parse");
        assert_eq!(ebible.package_url(), "https://ebible.org/sword/zip/KJV.zip");
    }

    #[test]
    fn test_system_language_pinned_to_top() {
        let mods = vec![
            RemoteModule {
                name: "GerBoLut".to_string(),
                description: "Luther".to_string(),
                module_type: ModuleType::Bible,
                language: "de".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
            RemoteModule {
                name: "AraSVD".to_string(),
                description: "Arabic".to_string(),
                module_type: ModuleType::Bible,
                language: "ar".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
            RemoteModule {
                name: "KJV".to_string(),
                description: "KJV".to_string(),
                module_type: ModuleType::Bible,
                language: "en".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
            RemoteModule {
                name: "SweFolk".to_string(),
                description: "Swedish".to_string(),
                module_type: ModuleType::Bible,
                language: "sv".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
            RemoteModule {
                name: "CebPinadayag".to_string(),
                description: "Cebuano".to_string(),
                module_type: ModuleType::Bible,
                language: "ceb".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
        ];

        let langs = catalog_languages_with_priority(&mods, "en");
        assert_eq!(
            langs,
            vec![
                "en".to_string(),
                LANGUAGE_DIVIDER_CODE.to_string(),
                "ar".to_string(),
                "de".to_string(),
                LANGUAGE_DIVIDER_CODE.to_string(),
                "ceb".to_string(),
                "sv".to_string(),
            ]
        );
    }

    #[test]
    fn test_unknown_driver_is_skipped() {
        assert!(parse_remote_conf("[X]\nModDrv=Mystery\n").is_none());
    }

    #[test]
    fn test_catalog_roundtrip() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_size(SAMPLE_CONF.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "mods.d/kjv.conf", SAMPLE_CONF.as_bytes())
                .unwrap();
            builder.finish().unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &tar_bytes).unwrap();
        let bytes = gz.finish().unwrap();

        let modules = parse_catalog_tar_gz(&bytes).unwrap();
        assert_eq!(modules.len(), 1);
        assert_eq!(modules[0].name, "KJV");
        assert_eq!(catalog_languages(&modules), vec!["en".to_string()]);
    }

    #[test]
    fn test_language_names() {
        assert_eq!(language_display_name("es"), "Spanish");
        assert_eq!(language_display_name("en-GB"), "English (en-GB)");
        assert_eq!(language_display_name("ceb"), "Cebuano");
        assert_eq!(language_display_name("ace"), "Achinese");
        assert_eq!(language_display_name("grc"), "Greek (Ancient)");
        assert_eq!(language_display_name("hbo"), "Hebrew (Ancient)");
        assert_eq!(language_display_name("xyz"), "xyz");
    }

    #[test]
    fn test_bcp47_and_rtl_language_helpers() {
        assert_eq!(normalize_bcp47_lang("zhs"), "zh-Hans");
        assert_eq!(normalize_bcp47_lang("zh_CN"), "zh-Hans");
        assert_eq!(normalize_bcp47_lang("zht"), "zh-Hant");
        assert_eq!(normalize_bcp47_lang("zh-TW"), "zh-Hant");
        assert_eq!(normalize_bcp47_lang("ja"), "ja");
        assert_eq!(normalize_bcp47_lang("ko"), "ko");

        assert!(is_rtl_language("ar"));
        assert!(is_rtl_language("ur"));
        assert!(is_rtl_language("he"));
        assert!(is_rtl_language("hbo"));
        assert!(is_rtl_language("fa"));
        assert!(!is_rtl_language("en"));
        assert!(!is_rtl_language("zh"));
        assert!(!is_rtl_language("hi"));
    }

    #[test]
    fn test_module_name_validation() {
        assert!(is_valid_sword_module_name("KJV"));
        assert!(is_valid_sword_module_name("NETtext"));
        assert!(is_valid_sword_module_name("ESV_2001"));
        assert!(is_valid_sword_module_name("Bible-Mod.1"));

        assert!(!is_valid_sword_module_name(""));
        assert!(!is_valid_sword_module_name("   "));
        assert!(!is_valid_sword_module_name("../escape"));
        assert!(!is_valid_sword_module_name(".."));
        assert!(!is_valid_sword_module_name("/etc/passwd"));
        assert!(!is_valid_sword_module_name("mod/sub"));
        assert!(!is_valid_sword_module_name("mod\\sub"));
        assert!(!is_valid_sword_module_name("-kjv"));
        assert!(!is_valid_sword_module_name(".kjv"));
        assert!(!is_valid_sword_module_name("KJV\0evil"));
        assert!(!is_valid_sword_module_name(&"A".repeat(65)));
    }

    #[test]
    fn test_extract_module_zip_slip_rejection() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir().join(format!("spatha-sec-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("../outside.txt", options).unwrap();
            writer.write_all(b"malicious content").unwrap();
            writer.finish().unwrap();
        }

        let res = extract_module_zip(&zip_buf, &temp_dir);
        assert!(res.is_err(), "Zip Slip with .. must be rejected");
        assert!(res.unwrap_err().contains("Security violation"));
        assert!(!temp_dir.parent().unwrap().join("outside.txt").exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_module_zip_disallowed_extension() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir().join(format!("spatha-sec-ext-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("modules/texts/ztext/kjv/payload.sh", options).unwrap();
            writer.write_all(b"#!/bin/sh\necho evil").unwrap();
            writer.finish().unwrap();
        }

        let res = extract_module_zip(&zip_buf, &temp_dir);
        assert!(res.is_err(), "Executables or unauthorized file types must be rejected");
        assert!(res.unwrap_err().contains("Security violation"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_module_zip_commentary_formats() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir().join(format!("spatha-com-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
            writer.start_file("mods.d/mhc.conf", opts).unwrap();
            writer.write_all(b"[MHC]\nDataPath=./modules/comments/zcom/mhc/\nModDrv=zCom\n").unwrap();
            // zCom chapter-compressed triplet (.czs/.czv/.czz) and verse-compressed (.vzs/.vzv/.vzz)
            writer.start_file("modules/comments/zcom/mhc/ot.czs", opts).unwrap();
            writer.write_all(b"czs").unwrap();
            writer.start_file("modules/comments/zcom/mhc/ot.czv", opts).unwrap();
            writer.write_all(b"czv").unwrap();
            writer.start_file("modules/comments/zcom/mhc/ot.czz", opts).unwrap();
            writer.write_all(b"czz").unwrap();
            writer.start_file("modules/comments/zcom/mhc/nt.vzs", opts).unwrap();
            writer.write_all(b"vzs").unwrap();
            writer.start_file("modules/comments/zcom/mhc/nt.vzv", opts).unwrap();
            writer.write_all(b"vzv").unwrap();
            writer.start_file("modules/comments/zcom/mhc/nt.vzz", opts).unwrap();
            writer.write_all(b"vzz").unwrap();
            // RawCom extensionless ot / nt data files + .vss index + commentary assets
            writer.start_file("modules/comments/rawcom/tsk/ot", opts).unwrap();
            writer.write_all(b"rawot").unwrap();
            writer.start_file("modules/comments/rawcom/tsk/nt", opts).unwrap();
            writer.write_all(b"rawnt").unwrap();
            writer.start_file("modules/comments/rawcom/tsk/ot.vss", opts).unwrap();
            writer.write_all(b"vss").unwrap();
            writer.start_file("modules/comments/zcom/mhc/README", opts).unwrap();
            writer.write_all(b"readme").unwrap();
            writer.start_file("modules/comments/zcom/mhc/style.css", opts).unwrap();
            writer.write_all(b"body{}").unwrap();
            writer.start_file("modules/comments/zcom/mhc/map.png", opts).unwrap();
            writer.write_all(b"png").unwrap();
            writer.finish().unwrap();
        }

        let res = extract_module_zip(&zip_buf, &temp_dir);
        assert!(res.is_ok(), "Commentary zCom/RawCom files must extract cleanly: {:?}", res);
        assert!(temp_dir.join("modules/comments/zcom/mhc/ot.czs").exists());
        assert!(temp_dir.join("modules/comments/rawcom/tsk/ot").exists());
        assert!(temp_dir.join("modules/comments/rawcom/tsk/nt").exists());

        // Arbitrary extensionless binary name must still be rejected
        let mut bad_zip = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut bad_zip));
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
            writer.start_file("modules/comments/zcom/mhc/evilbin", opts).unwrap();
            writer.write_all(b"\x7fELF").unwrap();
            writer.finish().unwrap();
        }
        let bad_res = extract_module_zip(&bad_zip, &temp_dir);
        assert!(bad_res.is_err(), "Unknown extensionless files must still be rejected");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_module_zip_executable_bit_rejection() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir().join(format!("spatha-sec-perm-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            writer.start_file("mods.d/kjv.conf", options).unwrap();
            writer.write_all(SAMPLE_CONF.as_bytes()).unwrap();
            writer.finish().unwrap();
        }

        let res = extract_module_zip(&zip_buf, &temp_dir);
        assert!(res.is_err(), "Files with executable bit set must be rejected");
        assert!(res.unwrap_err().to_lowercase().contains("executable permissions"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_module_zip_symlink_rejection() {
        let temp_dir = std::env::temp_dir().join(format!("spatha-sec-symlink-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            let options = zip::write::SimpleFileOptions::default();
            writer.add_symlink("mods.d/kjv.conf", "/etc/passwd", options).unwrap();
            writer.finish().unwrap();
        }

        let err = extract_module_zip(&zip_buf, &temp_dir).expect_err("Symlinks must be rejected");
        assert!(err.contains("Symbolic link forbidden"), "unexpected error: {err}");
        assert!(temp_dir.join("mods.d/kjv.conf").symlink_metadata().is_err());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    /// `ZipFile::enclosed_name` cleans up absolute and `..` names instead of refusing them, so
    /// these must be rejected based on the name stored in the archive.
    #[test]
    fn test_extract_module_zip_rejects_names_that_normalize_into_allowed_dirs() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir().join(format!("spatha-sec-names-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        for name in [
            "/mods.d/kjv.conf",
            "//server/share/mods.d/kjv.conf",
            "C:/mods.d/kjv.conf",
            "modules/../mods.d/kjv.conf",
            "other/../mods.d/kjv.conf",
        ] {
            let mut zip_buf = Vec::new();
            {
                let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
                let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
                writer.start_file(name, options).unwrap();
                writer.write_all(SAMPLE_CONF.as_bytes()).unwrap();
                writer.finish().unwrap();
            }

            // Guard against the writer cleaning up the name, which would make this test vacuous.
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip_buf)).unwrap();
            assert_eq!(archive.by_index(0).unwrap().name().unwrap(), name);

            let res = extract_module_zip(&zip_buf, &temp_dir);
            assert!(res.is_err(), "{name:?} must be rejected");
            assert!(res.unwrap_err().contains("Security violation"));
            assert!(!temp_dir.join("mods.d/kjv.conf").exists());
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_module_zip_allows_directories_with_standard_permissions() {
        use std::io::Write;
        let temp_dir = std::env::temp_dir().join(format!("spatha-sec-dir-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            // Add directory entry with 0755 permissions (standard in ZIP archives like NASB)
            let dir_opts = zip::write::SimpleFileOptions::default().unix_permissions(0o40755);
            writer.add_directory("modules/texts/ztext/nasb/", dir_opts).unwrap();

            // Add conf file with standard non-executable permissions (0644)
            let file_opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
            writer.start_file("mods.d/nasb.conf", file_opts).unwrap();
            writer.write_all(SAMPLE_CONF.as_bytes()).unwrap();

            // Add module data file
            writer.start_file("modules/texts/ztext/nasb/ot.bzs", file_opts).unwrap();
            writer.write_all(b"dummy block data").unwrap();

            writer.finish().unwrap();
        }

        let res = extract_module_zip(&zip_buf, &temp_dir);
        assert!(res.is_ok(), "Packages with standard directory permissions must succeed: {:?}", res);
        let conf_path = res.unwrap();
        assert!(conf_path.is_some());
        assert!(temp_dir.join("mods.d/nasb.conf").exists());
        assert!(temp_dir.join("modules/texts/ztext/nasb/ot.bzs").exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_parse_remote_conf_locked_prekeyed_and_unlocked() {
        let locked_conf = "\
[NET]
ModDrv=zText
Lang=en
CipherKey=
UnlockInfo=Please visit <a href=\"https://store.bible.org/store/product/108\">Bible.org</a>
Description=New English Translation
";
        let net = parse_remote_conf_for_repo(locked_conf, "Bible.org").expect("NET conf should parse");
        assert!(net.is_locked);
        assert!(net
            .unlock_info
            .as_deref()
            .unwrap()
            .contains("https://store.bible.org/store/product/108"));

        let locked_com_conf = "\
[NETnotes]
ModDrv=zCom
Lang=en
CipherKey=
UnlockInfo=Buy at https://store.bible.org/store/product/108
Description=NET Bible Notes
";
        let netnotes = parse_remote_conf_for_repo(locked_com_conf, "Bible.org").expect("NETnotes should parse");
        assert_eq!(netnotes.module_type, ModuleType::Commentary);
        assert!(netnotes.is_locked);
        assert!(netnotes.unlock_info.is_some());

        let prekeyed_conf = "\
[SpaRV1909]
ModDrv=zText
Lang=es
CipherKey=SpaRV1909
Description=Reina-Valera 1909
";
        let sparv = parse_remote_conf(prekeyed_conf).expect("SpaRV1909 should parse");
        assert!(!sparv.is_locked);
        assert_eq!(sparv.unlock_info, None);

        let free_conf = "[KJV]\nModDrv=zText\nLang=en\nDescription=KJV\n";
        let kjv = parse_remote_conf(free_conf).expect("KJV should parse");
        assert!(!kjv.is_locked);
        assert_eq!(kjv.unlock_info, None);

        // Long About= with endorsements + http:// links must NOT become UnlockInfo
        let netnotes_inner = "\
[NETnotes]
ModDrv=zCom
Lang=en
CipherKey=
Description=NET Bible Footnotes
About=The NET Bible contains over 63,000 notes. See endorsements at http://www.bible.org/endorsements and http://www.bible.org/copyright
";
        let netnotes_no_ui =
            parse_remote_conf_for_repo(netnotes_inner, "Bible.org").expect("NETnotes parses");
        assert!(netnotes_no_ui.is_locked);
        assert_eq!(netnotes_no_ui.unlock_info, None);

        // Explicit **** ... LOCKED/UNLOCK ... **** banner in About= is still extracted
        let gerhfa_conf = "\
[GerHfa2002]
ModDrv=zText
Lang=de
CipherKey=
Description=Hoffnung fuer alle
About=********************\\par * THIS MODULE IS LOCKED. TO UNLOCK VISIT:\\par * http://crosswire.org/sword/modules/registration/gerhfa2002.jsp\\par ********************\\par General description
";
        let gerhfa = parse_remote_conf(gerhfa_conf).expect("GerHfa2002 parses");
        assert!(gerhfa.is_locked);
        let hfa_ui = gerhfa.unlock_info.expect("GerHfa2002 banner extracted");
        assert!(hfa_ui.contains("gerhfa2002.jsp"));
        assert!(!hfa_ui.contains("General description"));
    }

    #[test]
    fn test_download_security_validation() {
        // Plain HTTP rejected
        let http_res = validate_download_url("http://crosswire.org/test.zip");
        assert!(http_res.is_err());
        assert!(http_res.unwrap_err().contains("Only HTTPS URLs are permitted"));

        // Untrusted domain rejected
        let evil_res = validate_download_url("https://evil-crosswire.attacker.com/test.zip");
        assert!(evil_res.is_err());
        assert!(evil_res.unwrap_err().contains("Untrusted repository host"));

        // Valid hosts accepted
        assert!(validate_download_url("https://crosswire.org/ftpmirror/pub/sword/raw/mods.d.tar.gz").is_ok());
        assert!(validate_download_url("https://sub.crosswire.org/test.zip").is_ok());
        assert!(validate_download_url("https://ebible.org/test.zip").is_ok());
        assert!(validate_download_url("https://ibt.org.ru/test.zip").is_ok());
    }

    #[test]
    fn test_network_access_gate_fails_closed() {
        let err = check_network_access_allowed(false).unwrap_err();
        assert!(err.contains("permission has not been granted"));
        assert!(check_network_access_allowed(true).is_ok());
    }

    #[test]
    fn test_catalog_cache_roundtrip_validation_and_replace() {
        let temp_dir = std::env::temp_dir().join(format!(
            "spatha-catalog-cache-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache_file = temp_dir.join("catalog_cache.json");

        // Missing file loads cleanly as empty
        assert!(load_catalog_cache_from(&cache_file).is_empty());

        let initial = vec![
            RemoteModule {
                name: "KJV".to_string(),
                description: "King James Version".to_string(),
                module_type: ModuleType::Bible,
                language: "en".to_string(),
                version: "2.10".to_string(),
                install_size: Some(5_000_000),
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
            RemoteModule {
                name: "OldMod".to_string(),
                description: "Removed module".to_string(),
                module_type: ModuleType::Bible,
                language: "en".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            },
            RemoteModule {
                name: "NASB".to_string(),
                description: "New American Standard Bible".to_string(),
                module_type: ModuleType::Bible,
                language: "en".to_string(),
                version: "2.0".to_string(),
                install_size: Some(4_570_059),
                repository: "Lockman Foundation".to_string(),
                is_locked: false,
                unlock_info: None,
            },
        ];

        save_catalog_cache_to(&cache_file, &initial).expect("save cache should succeed");
        let loaded = load_catalog_cache_from(&cache_file);
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].name, "KJV");
        assert_eq!(loaded[1].name, "NASB");
        assert_eq!(loaded[2].name, "OldMod");

        // Replacing CrossWire removes OldMod while preserving Lockman's NASB
        let refreshed_cw = vec![RemoteModule {
            name: "KJV".to_string(),
            description: "King James Version Updated".to_string(),
            module_type: ModuleType::Bible,
            language: "en".to_string(),
            version: "2.11".to_string(),
            install_size: Some(5_000_000),
            repository: "CrossWire".to_string(),
            is_locked: false,
            unlock_info: None,
        }];
        let merged = replace_repository_modules(loaded, "CrossWire", refreshed_cw);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().any(|m| m.name == "KJV" && m.version == "2.11"));
        assert!(merged.iter().any(|m| m.name == "NASB" && m.repository == "Lockman Foundation"));
        assert!(!merged.iter().any(|m| m.name == "OldMod"));

        // Invalid module names are filtered out on load
        let bad_cache = vec![RemoteModule {
            name: "../evil".to_string(),
            description: "Invalid".to_string(),
            module_type: ModuleType::Bible,
            language: "en".to_string(),
            version: "1.0".to_string(),
            install_size: None,
            repository: "CrossWire".to_string(),
            is_locked: false,
            unlock_info: None,
        }];
        save_catalog_cache_to(&cache_file, &bad_cache).unwrap();
        assert!(load_catalog_cache_from(&cache_file).is_empty());

        // Delete clears the cache file
        delete_catalog_cache_at(&cache_file);
        assert!(!cache_file.exists());
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8], u32)]) {
        use std::io::Write;
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, data, mode) in entries {
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn write_test_tar_gz(path: &Path, entries: &[(&str, &[u8], u32)]) {
        let file = std::fs::File::create(path).unwrap();
        let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(enc);
        for (name, data, mode) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(*mode);
            header.set_cksum();
            builder.append_data(&mut header, *name, *data).unwrap();
        }
        let enc = builder.into_inner().unwrap();
        enc.finish().unwrap();
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "spatha-local-{}-{}-{}",
            label,
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_stage_and_commit_local_zip_bible_and_commentary() {
        let root = unique_test_dir("zip-ok");
        let dest = root.join("sword");
        std::fs::create_dir_all(&dest).unwrap();

        let bible_zip = root.join("TestBible.zip");
        write_test_zip(
            &bible_zip,
            &[
                (
                    "mods.d/testbible.conf",
                    b"[TestBible]\nModDrv=zText\nDataPath=./modules/texts/ztext/testbible/\nLang=en\nVersion=1.2\nDescription=Test Bible\n",
                    0o644,
                ),
                ("modules/texts/ztext/testbible/ot.bzs", b"bzs", 0o644),
            ],
        );
        let staged_bible = stage_local_module_package(&bible_zip, &dest).expect("bible zip should stage");
        assert_eq!(staged_bible.module.name, "TestBible");
        assert_eq!(staged_bible.module.module_type, ModuleType::Bible);
        assert_eq!(staged_bible.module.version, "1.2");
        assert_eq!(staged_bible.module.repository, "Local");
        let committed = commit_staged_package(staged_bible, &dest).expect("commit bible should succeed");
        assert!(committed.conf_path.exists());
        assert!(dest.join("modules/texts/ztext/testbible/ot.bzs").exists());
        committed.finish();

        let com_zip = root.join("TestCom.zip");
        write_test_zip(
            &com_zip,
            &[
                (
                    "mods.d/testcom.conf",
                    b"[TestCom]\nModDrv=zCom\nDataPath=./modules/comments/zcom/testcom/\nLang=en\nVersion=2.0\nDescription=Test Commentary\n",
                    0o644,
                ),
                ("modules/comments/zcom/testcom/nt.czz", b"czz", 0o644),
            ],
        );
        let staged_com = stage_local_module_package(&com_zip, &dest).expect("commentary zip should stage");
        assert_eq!(staged_com.module.name, "TestCom");
        assert_eq!(staged_com.module.module_type, ModuleType::Commentary);
        let committed_com = commit_staged_package(staged_com, &dest).expect("commit commentary should succeed");
        assert!(committed_com.conf_path.exists());
        assert!(dest.join("modules/comments/zcom/testcom/nt.czz").exists());
        committed_com.finish();

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_stage_local_tar_gz_and_tgz_with_leading_dot() {
        let root = unique_test_dir("targz-ok");
        let dest = root.join("sword");
        std::fs::create_dir_all(&dest).unwrap();

        let bible_tgz = root.join("MyBible.tar.gz");
        write_test_tar_gz(
            &bible_tgz,
            &[
                (
                    "./mods.d/mybible.conf",
                    b"[MyBible]\nModDrv=RawText\nDataPath=./modules/texts/rawtext/mybible/\nLang=en\nDescription=Raw Bible\n",
                    0o644,
                ),
                ("./modules/texts/rawtext/mybible/ot", b"verses", 0o644),
                ("./modules/texts/rawtext/mybible/ot.vss", b"index", 0o644),
            ],
        );
        let staged = stage_local_module_package(&bible_tgz, &dest).expect("tar.gz bible should stage");
        assert_eq!(staged.module.name, "MyBible");
        assert_eq!(staged.module.module_type, ModuleType::Bible);
        let staging_dir = staged.staging_dir.clone();
        // Dropping without committing must remove the staging directory
        drop(staged);
        assert!(!staging_dir.exists(), "dropping uncommitted staged package must clean staging dir");

        let com_tgz = root.join("MyCom.tgz");
        write_test_tar_gz(
            &com_tgz,
            &[
                (
                    "mods.d/mycom.conf",
                    b"[MyCom]\nModDrv=RawCom\nDataPath=./modules/comments/rawcom/mycom/\nLang=en\nDescription=Raw Commentary\n",
                    0o644,
                ),
                ("modules/comments/rawcom/mycom/nt", b"notes", 0o644),
            ],
        );
        let staged_com = stage_local_module_package(&com_tgz, &dest).expect(".tgz commentary should stage");
        assert_eq!(staged_com.module.name, "MyCom");
        assert_eq!(staged_com.module.module_type, ModuleType::Commentary);
        drop(staged_com);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_stage_local_rejects_unsupported_formats_and_drivers() {
        let root = unique_test_dir("unsupported");
        let dest = root.join("sword");
        std::fs::create_dir_all(&dest).unwrap();

        let txt_file = root.join("bible.txt");
        std::fs::write(&txt_file, b"hello").unwrap();
        assert!(stage_local_module_package(&txt_file, &dest).is_err());

        let lex_zip = root.join("Strongs.zip");
        write_test_zip(
            &lex_zip,
            &[
                (
                    "mods.d/strongs.conf",
                    b"[Strongs]\nModDrv=RawLD\nDataPath=./modules/lexdict/rawld/strongs/strongs\nLang=en\nDescription=Lexicon\n",
                    0o644,
                ),
                ("modules/lexdict/rawld/strongs/strongs.dat", b"dat", 0o644),
            ],
        );
        let err = stage_local_module_package(&lex_zip, &dest).err().expect("lexicon must be rejected");
        assert!(err.contains("Only Bible and Commentary"));

        let genbook_zip = root.join("Book.zip");
        write_test_zip(
            &genbook_zip,
            &[
                (
                    "mods.d/book.conf",
                    b"[Book]\nModDrv=RawGenBook\nDataPath=./modules/genbook/rawgenbook/book/book\nLang=en\nDescription=GenBook\n",
                    0o644,
                ),
                ("modules/genbook/rawgenbook/book/book.bdt", b"bdt", 0o644),
            ],
        );
        assert!(stage_local_module_package(&genbook_zip, &dest).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_stage_local_rejects_invalid_conf_and_missing_data() {
        let root = unique_test_dir("badconf");
        let dest = root.join("sword");
        std::fs::create_dir_all(&dest).unwrap();

        // Missing .conf
        let no_conf = root.join("noconf.zip");
        write_test_zip(
            &no_conf,
            &[("modules/texts/ztext/foo/ot.bzs", b"data", 0o644)],
        );
        assert!(stage_local_module_package(&no_conf, &dest).is_err());

        // Multiple .conf files
        let two_confs = root.join("twoconfs.zip");
        write_test_zip(
            &two_confs,
            &[
                ("mods.d/a.conf", b"[A]\nModDrv=zText\nDataPath=./modules/texts/ztext/a/\n", 0o644),
                ("mods.d/b.conf", b"[B]\nModDrv=zText\nDataPath=./modules/texts/ztext/b/\n", 0o644),
                ("modules/texts/ztext/a/ot.bzs", b"a", 0o644),
            ],
        );
        let err = stage_local_module_package(&two_confs, &dest).err().expect("multiple confs must fail");
        assert!(err.contains("multiple"));

        // Invalid module name
        let bad_name = root.join("badname.zip");
        write_test_zip(
            &bad_name,
            &[
                ("mods.d/bad.conf", b"[../escape]\nModDrv=zText\nDataPath=./modules/texts/ztext/bad/\n", 0o644),
                ("modules/texts/ztext/bad/ot.bzs", b"a", 0o644),
            ],
        );
        assert!(stage_local_module_package(&bad_name, &dest).is_err());

        // Escaping DataPath
        let bad_datapath = root.join("baddatapath.zip");
        write_test_zip(
            &bad_datapath,
            &[
                ("mods.d/bad.conf", b"[Bad]\nModDrv=zText\nDataPath=../../etc/\n", 0o644),
                ("modules/texts/ztext/bad/ot.bzs", b"a", 0o644),
            ],
        );
        let err = stage_local_module_package(&bad_datapath, &dest).err().expect("escaping DataPath must fail");
        assert!(err.contains("Security violation"));

        // Missing data files under DataPath
        let no_data = root.join("nodata.zip");
        write_test_zip(
            &no_data,
            &[("mods.d/empty.conf", b"[Empty]\nModDrv=zText\nDataPath=./modules/texts/ztext/empty/\n", 0o644)],
        );
        let err = stage_local_module_package(&no_data, &dest).err().expect("missing data files must fail");
        assert!(err.contains("missing module data files"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_stage_local_tar_gz_security_rejections() {
        let root = unique_test_dir("targz-sec");
        let dest = root.join("sword");
        std::fs::create_dir_all(&dest).unwrap();

        // Executable permission
        let exec_tar = root.join("exec.tar.gz");
        write_test_tar_gz(
            &exec_tar,
            &[(
                "mods.d/exec.conf",
                b"[Exec]\nModDrv=zText\nDataPath=./modules/texts/ztext/exec/\n",
                0o755,
            )],
        );
        let err = stage_local_module_package(&exec_tar, &dest).err().expect("exec bit must fail");
        assert!(err.to_lowercase().contains("executable permissions"));

        // Disallowed extension
        let bad_ext = root.join("badext.tar.gz");
        write_test_tar_gz(
            &bad_ext,
            &[("modules/texts/ztext/x/run.sh", b"#!/bin/sh", 0o644)],
        );
        let err = stage_local_module_package(&bad_ext, &dest).err().expect("bad ext must fail");
        assert!(err.contains("Prohibited file extension"));

        // Symlink entry
        let sym_tar = root.join("sym.tar.gz");
        {
            let file = std::fs::File::create(&sym_tar).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_link(&mut header, "mods.d/link.conf", "/etc/passwd").unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let err = stage_local_module_package(&sym_tar, &dest).err().expect("symlink must fail");
        assert!(err.contains("Symlink or special file"));

        // Path traversal (write raw tar header because tar::Builder blocks ..)
        let trav_tar = root.join("trav.tar.gz");
        {
            let file = std::fs::File::create(&trav_tar).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut raw_tar = Vec::new();
            let mut header = tar::Header::new_gnu();
            let name = b"mods.d/../../evil.conf";
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
            header.set_size(4);
            header.set_mode(0o644);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_cksum();
            raw_tar.extend_from_slice(header.as_bytes());
            raw_tar.extend_from_slice(b"evil");
            raw_tar.resize(raw_tar.len() + (512 - 4) + 1024, 0);
            use std::io::Write;
            let mut enc = enc;
            enc.write_all(&raw_tar).unwrap();
            enc.finish().unwrap();
        }
        let err = stage_local_module_package(&trav_tar, &dest).err().expect("traversal must fail");
        assert!(err.contains("Security violation"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_commit_rollback_restores_existing_files() {
        let root = unique_test_dir("rollback");
        let dest = root.join("sword");
        std::fs::create_dir_all(dest.join("mods.d")).unwrap();
        std::fs::create_dir_all(dest.join("modules/texts/ztext/myb")).unwrap();

        let conf_path = dest.join("mods.d/myb.conf");
        let data_path = dest.join("modules/texts/ztext/myb/ot.bzs");
        std::fs::write(&conf_path, b"OLD CONF").unwrap();
        std::fs::write(&data_path, b"OLD DATA").unwrap();

        let new_zip = root.join("MyB.zip");
        write_test_zip(
            &new_zip,
            &[
                (
                    "mods.d/myb.conf",
                    b"[MyB]\nModDrv=zText\nDataPath=./modules/texts/ztext/myb/\nVersion=2.0\n",
                    0o644,
                ),
                ("modules/texts/ztext/myb/ot.bzs", b"NEW DATA", 0o644),
                ("modules/texts/ztext/myb/extra.bzv", b"EXTRA", 0o644),
            ],
        );

        let staged = stage_local_module_package(&new_zip, &dest).unwrap();
        let committed = commit_staged_package(staged, &dest).unwrap();
        assert_eq!(std::fs::read(&data_path).unwrap(), b"NEW DATA");
        assert!(dest.join("modules/texts/ztext/myb/extra.bzv").exists());

        committed.rollback();
        assert_eq!(std::fs::read(&conf_path).unwrap(), b"OLD CONF");
        assert_eq!(std::fs::read(&data_path).unwrap(), b"OLD DATA");
        assert!(
            !dest.join("modules/texts/ztext/myb/extra.bzv").exists(),
            "newly added files must be removed on rollback"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
