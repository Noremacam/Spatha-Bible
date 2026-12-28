use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{debug, info};

use super::module::{ModuleInfo, ModuleType};
use super::verse_key::VerseKey;
#[derive(Debug)]
pub struct SwordManager {
    modules: HashMap<String, ModuleInfo>,
    /// `.conf` file backing each module that exists on disk (built-ins have none).
    conf_paths: HashMap<String, PathBuf>,
    data_paths: Vec<PathBuf>,
    /// Spatha's own state directory (stores which built-in modules the user removed).
    state_dir: PathBuf,
}

impl Default for SwordManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SwordManager {
    pub fn new() -> Self {
        let mut mgr = Self {
            modules: HashMap::new(),
            conf_paths: HashMap::new(),
            data_paths: Vec::new(),
            state_dir: glib::user_data_dir().join("spatha"),
        };

        mgr.discover_data_paths();
        mgr.scan_installed_modules();
        mgr.add_built_in_fallbacks();

        mgr
    }

    #[cfg(test)]
    pub fn isolated_for_test(state_dir: PathBuf) -> Self {
        let mut mgr = Self {
            modules: HashMap::new(),
            conf_paths: HashMap::new(),
            data_paths: Vec::new(),
            state_dir,
        };
        mgr.add_built_in_fallbacks();
        mgr
    }

    #[cfg(test)]
    pub fn insert_module_for_test(&mut self, info: ModuleInfo) {
        self.modules.insert(info.name.clone(), info);
    }

    /// Directory where downloaded modules are installed (`~/.local/share/sword`).
    pub fn user_sword_dir() -> PathBuf {
        glib::user_data_dir().join("sword")
    }

    fn hidden_modules_file(&self) -> PathBuf {
        self.state_dir.join("hidden-modules")
    }

    fn hidden_modules(&self) -> Vec<String> {
        fs::read_to_string(self.hidden_modules_file())
            .map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default()
    }

    fn set_hidden(&self, name: &str, hidden: bool) {
        let mut list = self.hidden_modules();
        list.retain(|n| n != name);
        if hidden {
            list.push(name.to_string());
        }
        let _ = fs::create_dir_all(&self.state_dir);
        let _ = fs::write(self.hidden_modules_file(), list.join("\n"));
    }

    pub fn bible_count(&self) -> usize {
        self.modules.values().filter(|m| m.module_type == ModuleType::Bible).count()
    }

    pub fn unlocked_bible_count(&self) -> usize {
        self.modules
            .values()
            .filter(|m| m.module_type == ModuleType::Bible && !m.is_locked)
            .count()
    }

    pub fn commentary_count(&self) -> usize {
        self.modules.values().filter(|m| m.module_type == ModuleType::Commentary).count()
    }

    pub fn is_installed(&self, name: &str) -> bool {
        self.modules.contains_key(name)
    }

    pub fn is_module_locked(&self, name: &str) -> bool {
        self.modules.get(name).map_or(false, |m| m.is_locked)
    }

    pub fn conf_path(&self, name: &str) -> Option<&Path> {
        self.conf_paths.get(name).map(PathBuf::as_path)
    }

    pub fn conf_requires_unlock(&self, conf_path: &Path) -> bool {
        Self::parse_conf_file_with_state_dir(conf_path, &self.state_dir)
            .map_or(false, |m| m.is_locked)
    }

    /// Writes `UnlockInfo=<unlock_info>` into an extracted `.conf` file when the archive's `.conf`
    /// omitted `UnlockInfo`/`UnlockURL` (e.g. Bible.org's `NET.zip` / `NETnotes.zip`).
    pub fn persist_unlock_info_if_missing(conf_path: &Path, unlock_info: &str) {
        let Ok(raw) = fs::read(conf_path) else {
            return;
        };
        let updated = ensure_conf_unlock_info_bytes(&raw, unlock_info);
        if updated != raw {
            let _ = fs::write(conf_path, &updated);
        }
    }

    fn default_state_dir() -> PathBuf {
        glib::user_data_dir().join("spatha")
    }

    fn cipher_keys_file(state_dir: &Path) -> PathBuf {
        state_dir.join("cipher_keys.json")
    }

    fn read_cipher_keys_map(state_dir: &Path) -> HashMap<String, String> {
        let path = Self::cipher_keys_file(state_dir);
        let Ok(content) = fs::read_to_string(path) else {
            return HashMap::new();
        };
        serde_json::from_str::<HashMap<String, String>>(&content).unwrap_or_default()
    }

    fn write_cipher_keys_map(state_dir: &Path, map: &HashMap<String, String>) -> Result<(), String> {
        let path = Self::cipher_keys_file(state_dir);
        if map.is_empty() {
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
            return Ok(());
        }
        fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Loads any fallback cipher key saved in `$XDG_DATA_HOME/spatha/cipher_keys.json`
    /// (used when a module's `.conf` lives in a read-only system directory).
    pub fn load_stored_cipher_key(module_name: &str) -> Option<String> {
        Self::load_stored_cipher_key_from(&Self::default_state_dir(), module_name)
    }

    fn load_stored_cipher_key_from(state_dir: &Path, module_name: &str) -> Option<String> {
        let map = Self::read_cipher_keys_map(state_dir);
        map.into_iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(module_name))
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    fn save_stored_cipher_key_to(state_dir: &Path, name: &str, key: &str) -> Result<(), String> {
        let mut map = Self::read_cipher_keys_map(state_dir);
        map.retain(|k, _| !k.eq_ignore_ascii_case(name));
        if !key.is_empty() {
            map.insert(name.to_string(), key.to_string());
        }
        Self::write_cipher_keys_map(state_dir, &map)
    }

    fn remove_stored_cipher_key(&self, name: &str) {
        let mut map = Self::read_cipher_keys_map(&self.state_dir);
        let prev_len = map.len();
        map.retain(|k, _| !k.eq_ignore_ascii_case(name));
        if map.len() != prev_len {
            let _ = Self::write_cipher_keys_map(&self.state_dir, &map);
        }
    }

    fn discover_data_paths(&mut self) {
        if let Ok(sword_path) = std::env::var("SWORD_PATH") {
            for p in sword_path.split(':') {
                let pb = PathBuf::from(p);
                if pb.exists() {
                    self.data_paths.push(pb);
                }
            }
        }

        let user_dirs = glib::user_data_dir();
        let p = user_dirs.join("sword");
        if p.exists() {
            self.data_paths.push(p);
        }

        let home = glib::home_dir();
        let p = home.join(".sword");
        if p.exists() {
            self.data_paths.push(p);
        }

        let xiphos_p = home.join(".var/app/org.xiphos.Xiphos/.sword");
        if xiphos_p.exists() && !self.data_paths.contains(&xiphos_p) {
            self.data_paths.push(xiphos_p);
        }

        for sys_path in &[
            "/app/share/sword",
            "/usr/share/sword",
            "/usr/local/share/sword",
            "/var/lib/sword",
        ] {
            let p = PathBuf::from(sys_path);
            if p.exists() && !self.data_paths.contains(&p) {
                self.data_paths.push(p);
            }
        }

        let dev_sword = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("sword");
        if dev_sword.exists() && !self.data_paths.contains(&dev_sword) {
            self.data_paths.push(dev_sword);
        }

        info!("Discovered SWORD data paths: {:?}", self.data_paths);
    }

    pub fn data_paths(&self) -> &[PathBuf] {
        &self.data_paths
    }

    fn scan_installed_modules(&mut self) {
        let hidden = self.hidden_modules();
        // data_paths are ordered by priority (user dirs first), so the first match wins.
        for base in &self.data_paths.clone() {
            let modsd = base.join("mods.d");
            if !modsd.is_dir() {
                continue;
            }

            if let Ok(entries) = fs::read_dir(&modsd) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().map_or(false, |ext| ext == "conf") {
                        if let Some(mod_info) = Self::parse_conf_file_with_state_dir(&path, &self.state_dir) {
                            if matches!(mod_info.module_type, ModuleType::Bible | ModuleType::Commentary)
                                && !self.modules.contains_key(&mod_info.name)
                                && !hidden.contains(&mod_info.name)
                            {
                                self.conf_paths.insert(mod_info.name.clone(), path.clone());
                                self.modules.insert(mod_info.name.clone(), mod_info);
                            }
                        }
                    }
                }
            }
        }
        info!("Loaded {} SWORD modules from disk", self.modules.len());
    }

    #[allow(dead_code)]
    fn parse_conf_file(path: &Path) -> Option<ModuleInfo> {
        Self::parse_conf_file_with_state_dir(path, &Self::default_state_dir())
    }

    fn parse_conf_file_with_state_dir(path: &Path, state_dir: &Path) -> Option<ModuleInfo> {
        let meta = fs::metadata(path).ok()?;
        if meta.len() > super::repository::MAX_CONF_ENTRY_SIZE {
            tracing::warn!("Rejecting oversized .conf file {:?} ({} bytes)", path, meta.len());
            return None;
        }
        let raw = fs::read(path).ok()?;
        let content = super::bible_db::decode_sword_bytes(&raw);
        let (name, entries) = super::repository::parse_conf_entries(&content);
        let mut description = String::new();
        let mut mod_type_str = String::new();
        let mut lang = "en".to_string();
        let mut version = "1.0".to_string();
        let mut has_cipher_key = false;
        let mut cipher_key = String::new();
        let mut unlock_info_raw: Option<String> = None;
        let mut unlock_url_raw: Option<String> = None;
        let mut about_raw: Option<String> = None;

        for (k, val) in entries {
            let key = k.to_ascii_lowercase();
            let val = val.trim();
            match key.as_str() {
                "description" => description = val.to_string(),
                "moddrv" => mod_type_str = val.to_string(),
                "lang" => lang = val.to_string(),
                "version" => version = val.to_string(),
                "cipherkey" => {
                    has_cipher_key = true;
                    cipher_key = val.to_string();
                }
                "unlockinfo" => unlock_info_raw = Some(val.to_string()),
                "unlockurl" => unlock_url_raw = Some(val.to_string()),
                "about" => about_raw = Some(val.to_string()),
                _ => {}
            }
        }

        if !super::repository::is_valid_sword_module_name(&name) {
            tracing::warn!("Rejecting .conf file with invalid or suspicious module name: {:?}", name);
            return None;
        }

        let module_type =
            super::repository::module_type_from_driver(&mod_type_str).unwrap_or(ModuleType::Bible);

        let safe_desc = sanitize_conf_text(&description, 256);
        let safe_lang = sanitize_conf_text(&lang, 16);
        let safe_ver = sanitize_conf_text(&version, 32);

        let effective_key = if !cipher_key.trim().is_empty() {
            Some(cipher_key.trim().to_string())
        } else {
            Self::load_stored_cipher_key_from(state_dir, &name)
        };
        let is_locked = has_cipher_key && effective_key.is_none();
        let unlock_info = super::repository::extract_unlock_info(
            unlock_info_raw.as_deref(),
            unlock_url_raw.as_deref(),
            about_raw.as_deref(),
            has_cipher_key,
        );
        let is_encrypted = has_cipher_key
            && (is_locked
                || unlock_info.is_some()
                || effective_key
                    .as_deref()
                    .map_or(false, |k| !k.eq_ignore_ascii_case(&name)));

        Some(ModuleInfo {
            name,
            description: if safe_desc.is_empty() { "SWORD Module".to_string() } else { safe_desc },
            module_type,
            language: if safe_lang.is_empty() { "en".to_string() } else { safe_lang },
            version: if safe_ver.is_empty() { "1.0".to_string() } else { safe_ver },
            is_encrypted,
            is_locked,
            unlock_info,
            about: about_raw.map(|a| sanitize_conf_text(&a, 2048)).filter(|a| !a.is_empty()),
        })
    }

    /// Registers a module whose `.conf` was just written to disk (e.g. after a download).
    pub fn register_conf(&mut self, conf_path: &Path) -> Option<ModuleInfo> {
        let info = Self::parse_conf_file_with_state_dir(conf_path, &self.state_dir)?;
        self.set_hidden(&info.name, false);
        self.conf_paths.insert(info.name.clone(), conf_path.to_path_buf());
        self.modules.insert(info.name.clone(), info.clone());
        let user_dir = Self::user_sword_dir();
        if !self.data_paths.contains(&user_dir) {
            self.data_paths.insert(0, user_dir);
        }
        info!("Registered SWORD module {} from {:?}", info.name, conf_path);
        Some(info)
    }

    /// Persists an unlock `CipherKey` for an installed encrypted module (into its `.conf` when
    /// writable, or into Spatha's fallback `cipher_keys.json` store for read-only directories)
    /// and updates the in-memory `ModuleInfo` lock state.
    pub fn set_cipher_key(&mut self, name: &str, key: &str) -> Result<(), String> {
        if !self.modules.contains_key(name) {
            return Err(format!("Module '{}' is not installed", name));
        }
        let trimmed = key.trim();
        if trimmed.contains('\r') || trimmed.contains('\n') || trimmed.contains('\0') {
            return Err("Unlock key contains invalid control characters".to_string());
        }

        let mut wrote_conf = false;
        if let Some(conf_path) = self.conf_paths.get(name).cloned() {
            if let Ok(raw) = fs::read(&conf_path) {
                let updated = update_conf_cipher_key_bytes(&raw, trimmed);
                if fs::write(&conf_path, &updated).is_ok() {
                    wrote_conf = true;
                    self.remove_stored_cipher_key(name);
                }
            }
        }

        if !wrote_conf {
            Self::save_stored_cipher_key_to(&self.state_dir, name, trimmed)?;
        }

        if let Some(info) = self.modules.get_mut(name) {
            if trimmed.is_empty() {
                if info.is_encrypted {
                    info.is_locked = true;
                }
            } else {
                info.is_locked = false;
                if info.unlock_info.is_some() || !trimmed.eq_ignore_ascii_case(&info.name) {
                    info.is_encrypted = true;
                }
            }
        }
        Ok(())
    }

    fn add_built_in_fallbacks(&mut self) {
        debug!("Adding built-in reference modules");
        let hidden = self.hidden_modules();
        let built_ins: [(&str, &str, ModuleType, &str); 1] = [
            ("KJV", "King James Version (1769)", ModuleType::Bible, "en"),
        ];
        for (name, desc, kind, lang) in built_ins {
            if self.modules.contains_key(name) || hidden.iter().any(|h| h == name) {
                continue;
            }
            self.modules.insert(name.to_string(), ModuleInfo::new(name, desc, kind, lang));
        }

        // Never start without an unlocked Bible, even if the user hid every built-in.
        if self.unlocked_bible_count() == 0 {
            self.set_hidden("KJV", false);
            self.modules.insert(
                "KJV".to_string(),
                ModuleInfo::new("KJV", built_ins[0].1, ModuleType::Bible, "en"),
            );
        }
    }

    pub fn list_modules(&self, filter_type: Option<ModuleType>) -> Vec<ModuleInfo> {
        let mut list: Vec<ModuleInfo> = self
            .modules
            .values()
            .filter(|m| filter_type.is_none() || Some(m.module_type) == filter_type)
            .cloned()
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    pub fn get_module(&self, name: &str) -> Option<&ModuleInfo> {
        self.modules.get(name)
    }

    pub fn get_module_case_insensitive(&self, name: &str) -> Option<&ModuleInfo> {
        self.modules
            .get(name)
            .or_else(|| self.modules.values().find(|m| m.name.eq_ignore_ascii_case(name)))
    }

    /// Returns any non-empty `CipherKey` configured for an installed module (either in its
    /// `.conf` file or in Spatha's fallback `cipher_keys.json` store).
    pub fn existing_cipher_key(&self, name: &str) -> Option<String> {
        let canonical = self.get_module_case_insensitive(name)?.name.clone();
        if let Some(conf_path) = self.conf_paths.get(&canonical) {
            if let Ok(raw) = fs::read(conf_path) {
                let content = super::bible_db::decode_sword_bytes(&raw);
                let (_, entries) = super::repository::parse_conf_entries(&content);
                if let Some((_, val)) = entries
                    .into_iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("cipherkey"))
                {
                    let trimmed = val.trim().to_string();
                    if !trimmed.is_empty() {
                        return Some(trimmed);
                    }
                }
            }
        }
        Self::load_stored_cipher_key_from(&self.state_dir, &canonical)
    }

    /// Removes a stale `.conf` path for an old module name inside `user_sword_dir` when a
    /// replacement package installed its `.conf` under a different filename or name casing.
    pub fn remove_stale_user_conf(&mut self, old_name: &str, new_name: &str, new_conf_path: &Path) {
        if let Some(old_conf) = self.conf_paths.get(old_name).cloned() {
            let user_dir = Self::user_sword_dir();
            if old_conf != new_conf_path && old_conf.starts_with(&user_dir) {
                let _ = fs::remove_file(&old_conf);
            }
        }
        if old_name != new_name {
            self.modules.remove(old_name);
            self.conf_paths.remove(old_name);
        }
    }

    pub fn module_language(&self, name: &str) -> String {
        self.modules
            .get(name)
            .map(|m| m.language.clone())
            .unwrap_or_else(|| "en".to_string())
    }

    pub fn get_rendered_passage(&self, module_name: &str, key: &VerseKey) -> String {
        if self.is_module_locked(module_name) {
            let escaped_mod = glib::markup_escape_text(module_name);
            let title = crate::i18n::tr("Module Locked");
            let message = crate::i18n::tr_fmt(
                "<strong>{}</strong> is an encrypted module and requires an unlock key.",
                &[escaped_mod.as_str()],
            );
            let detail = crate::i18n::tr_fmt(
                "Open the Module Manager to enter your unlock key for {}.",
                &[escaped_mod.as_str()],
            );
            let lock_svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"48\" viewBox=\"0 0 16 16\" fill=\"currentColor\" aria-hidden=\"true\"><path d=\"M8 1C5.800781 1 4 2.800781 4 5v2c-1.109375 0-2 .890625-2 2v5c0 .554688.445312 1 1 1h10c.554688 0 1-.445312 1-1V9c0-1.109375-.890625-2-2-2V5c0-2.199219-1.800781-4-4-4m0 2c1.125 0 2 .875 2 2v2H6V5c0-1.125.875-2 2-2m0 0\"/></svg>";
            return format!(
                "<div class=\"passage-error-card\">\n  <div class=\"error-icon\">{}</div>\n  <h2 class=\"error-title\">{}</h2>\n  <p class=\"error-message\">{}</p>\n  <p class=\"error-detail\">{}</p>\n</div>",
                lock_svg, title, message, detail
            );
        }

        let headings = super::sample_data::get_chapter_headings(module_name, &key.book, key.chapter);
        let mut headings_by_verse: HashMap<u32, Vec<&super::bible_db::SectionHeading>> =
            HashMap::new();
        let mut break_verses = std::collections::HashSet::new();
        for h in &headings {
            break_verses.insert(h.verse);
            headings_by_verse.entry(h.verse).or_default().push(h);
        }

        let blocks = super::sample_data::get_chapter_display_blocks(
            module_name,
            &key.book,
            key.chapter,
            &break_verses,
        );
        if blocks.is_empty() || blocks.iter().all(|b| b.is_empty()) {
            let is_module_installed = module_name.eq_ignore_ascii_case("KJV")
                || self.is_installed(module_name)
                || super::bible_db::BibleDb::is_module_ready(module_name);

            let is_book_missing = is_module_installed && !super::bible_db::BibleDb::module_contains_book(module_name, &key.book);
            let escaped_book = glib::markup_escape_text(&crate::i18n::book_name(&key.book));
            let escaped_mod = glib::markup_escape_text(module_name);
            let chapter_str = key.chapter.to_string();
            let (title, message, detail) = if is_book_missing {
                (
                    crate::i18n::tr("Book Not Available in Translation"),
                    crate::i18n::tr_fmt(
                        "The book <strong>{}</strong> is not included in <strong>{}</strong>.",
                        &[escaped_book.as_str(), escaped_mod.as_str()],
                    ),
                    crate::i18n::tr_fmt(
                        "This translation does not contain {}. In linked view, select another translation for this pane or unlink panes to read a different book.",
                        &[escaped_book.as_str()],
                    ),
                )
            } else {
                (
                    crate::i18n::tr("Passage Unavailable"),
                    crate::i18n::tr_fmt(
                        "Could not load <strong>{} {}</strong> in translation <strong>{}</strong>.",
                        &[escaped_book.as_str(), chapter_str.as_str(), escaped_mod.as_str()],
                    ),
                    crate::i18n::tr(
                        "This translation is either not installed or does not contain text for this book and chapter. Please select another translation or install a complete module from the Module Manager.",
                    ),
                )
            };

            return format!(
                "<div class=\"passage-error-card\">\n  <div class=\"error-icon\">📖</div>\n  <h2 class=\"error-title\">{}</h2>\n  <p class=\"error-message\">{}</p>\n  <p class=\"error-detail\">{}</p>\n</div>",
                title, message, detail
            );
        }

        let mut html = String::new();
        for block in blocks {
            if let Some(first_verse) = block.first_verse() {
                if let Some(verse_headings) = headings_by_verse.get(&first_verse) {
                    for h in verse_headings {
                        let extra_class = match h.kind.as_str() {
                            "psalm" => " psalm-heading",
                            "acrostic" => " acrostic-heading",
                            _ => "",
                        };
                        let escaped = glib::markup_escape_text(&h.text);
                        html.push_str(&format!(
                            "<h3 class=\"section-heading{}\">{}</h3>\n",
                            extra_class, escaped
                        ));
                    }
                }
            }
            match block {
                super::sample_data::PassageBlock::Prose(verses) => {
                    html.push_str("<p class=\"passage-paragraph\">\n");
                    for v in verses {
                        html.push_str(&format!(
                            "<span class=\"verse\" id=\"v{}\" data-verse=\"{}\"><span class=\"verse-num\">{}</span> {}</span> ",
                            v.verse, v.verse, v.verse, v.html
                        ));
                    }
                    html.push_str("\n</p>\n");
                }
                super::sample_data::PassageBlock::Poetry(verses) => {
                    html.push_str("<div class=\"poetry-stanza\">\n");
                    for v in verses {
                        let lvl = v.poetry_level.clamp(1, 3);
                        html.push_str(&format!(
                            "<div class=\"poetry-verse poetry-level-{}\"><span class=\"verse\" id=\"v{}\" data-verse=\"{}\"><span class=\"verse-num\">{}</span> {}</span></div>\n",
                            lvl, v.verse, v.verse, v.verse, v.html
                        ));
                    }
                    html.push_str("</div>\n");
                }
            }
        }
        html
    }

    pub fn get_verse_text(&self, module_name: &str, key: &VerseKey) -> Option<String> {
        let verses = super::sample_data::get_chapter_verses(module_name, &key.book, key.chapter);
        verses
            .into_iter()
            .find(|(num, _)| *num == key.verse)
            .map(|(_, text)| super::bible_db::clean_verse_text(&text))
    }

    pub fn format_verse_for_clipboard(verse_text: &str, key: &VerseKey, translation: &str) -> String {
        format!("{} {} {}", verse_text.trim(), key, translation)
    }

    /// Retrieves cleaned text for an inclusive range of verses in a chapter, joined by single spaces.
    pub fn get_verse_range_text(
        &self,
        module_name: &str,
        book: &str,
        chapter: u32,
        start_verse: u32,
        end_verse: u32,
    ) -> Option<String> {
        let (start, end) = (start_verse.min(end_verse), start_verse.max(end_verse));
        let mut verses: Vec<(u32, String)> =
            super::sample_data::get_chapter_verses(module_name, book, chapter)
                .into_iter()
                .filter(|(num, _)| *num >= start && *num <= end)
                .map(|(num, text)| (num, super::bible_db::clean_verse_text(&text).trim().to_string()))
                .filter(|(_, text)| !text.is_empty())
                .collect();
        if verses.is_empty() {
            return None;
        }
        verses.sort_by_key(|(num, _)| *num);
        Some(
            verses
                .into_iter()
                .map(|(_, text)| text)
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    /// Like [`Self::get_verse_range_text`], but keeps the poetic layout shown in the
    /// reader: each poetic line on its own line, indented four spaces per level
    /// (relative to the least-indented line), with a blank line between stanzas and
    /// between prose and poetry. Prose verses are still joined by single spaces.
    ///
    /// The words always come from the plain `verses.text` column, so the result reads
    /// exactly like the normal copy (same `LORD` casing, no headings or notes); only
    /// the line structure is taken from the rendered `display_html`.
    ///
    /// Ranges without any poetry return the same text as `get_verse_range_text`.
    pub fn get_verse_range_text_with_poetry(
        &self,
        module_name: &str,
        book: &str,
        chapter: u32,
        start_verse: u32,
        end_verse: u32,
    ) -> Option<String> {
        let (start, end) = (start_verse.min(end_verse), start_verse.max(end_verse));
        let mut display: Vec<super::bible_db::DisplayVerse> =
            super::sample_data::get_chapter_display_verses(module_name, book, chapter)
                .into_iter()
                .filter(|v| v.verse >= start && v.verse <= end)
                .collect();
        if !display.iter().any(|v| v.poetry_level > 0) {
            return self.get_verse_range_text(module_name, book, chapter, start, end);
        }
        display.sort_by_key(|v| v.verse);

        let plain_by_verse: HashMap<u32, String> =
            super::sample_data::get_chapter_verses(module_name, book, chapter)
                .into_iter()
                .filter(|(num, _)| *num >= start && *num <= end)
                .map(|(num, text)| (num, super::bible_db::clean_verse_text(&text).trim().to_string()))
                .collect();
        // Verses that start with a section heading also start a new stanza in the reader.
        let heading_verses: std::collections::HashSet<u32> =
            super::sample_data::get_chapter_headings(module_name, book, chapter)
                .into_iter()
                .map(|h| h.verse)
                .collect();

        // `None` = blank separator line, `Some((None, text))` = prose paragraph,
        // `Some((Some(level), text))` = poetic line at an absolute indent level.
        let mut lines: Vec<Option<(Option<u8>, String)>> = Vec::new();
        let mut prev_was_poetry: Option<bool> = None;
        for v in &display {
            let Some(plain) = plain_by_verse.get(&v.verse).filter(|t| !t.is_empty()) else {
                continue;
            };
            let is_poetry = v.poetry_level > 0;
            match (prev_was_poetry, is_poetry) {
                (Some(false), false) => {
                    if let Some(Some((None, para))) = lines.last_mut() {
                        para.push(' ');
                        para.push_str(plain);
                    }
                    continue;
                }
                (Some(true), true) => {
                    if v.stanza_break || heading_verses.contains(&v.verse) {
                        lines.push(None);
                    }
                }
                (Some(_), _) => lines.push(None),
                (None, _) => {}
            }
            prev_was_poetry = Some(is_poetry);
            if is_poetry {
                for (level, text) in poetic_lines_for_verse(&v.html, v.poetry_level, plain) {
                    lines.push(Some((Some(level), text)));
                }
            } else {
                lines.push(Some((None, plain.clone())));
            }
        }
        if lines.is_empty() {
            return None;
        }

        let min_level = lines
            .iter()
            .filter_map(|l| l.as_ref().and_then(|(lvl, _)| *lvl))
            .min()
            .unwrap_or(1);
        let rendered: Vec<String> = lines
            .into_iter()
            .map(|line| match line {
                None => String::new(),
                Some((None, text)) => text,
                Some((Some(level), text)) => {
                    format!("{}{}", "    ".repeat(usize::from(level - min_level)), text)
                }
            })
            .collect();
        Some(rendered.join("\n"))
    }

    /// Formats a range of verses for the clipboard, matching
    /// `<verse1> <verse2> ... <Book> <chapter>:<start>-<end> <translation>`
    /// or falling back to single-verse formatting when `start_verse == end_verse`.
    ///
    /// Multi-line text (from [`Self::get_verse_range_text_with_poetry`]) keeps its
    /// layout and gets the reference on its own line instead.
    pub fn format_verse_range_for_clipboard(
        verses_text: &str,
        book: &str,
        chapter: u32,
        start_verse: u32,
        end_verse: u32,
        translation: &str,
    ) -> String {
        let book = &crate::i18n::book_name(book);
        let (start, end) = (start_verse.min(end_verse), start_verse.max(end_verse));
        if verses_text.trim().contains('\n') {
            let reference = if start == end {
                VerseKey::new(book, chapter, start).to_string()
            } else {
                format!("{} {}:{}-{}", book, chapter, start, end)
            };
            // Only trim the outer newlines/trailing space: leading spaces are indentation.
            let body = verses_text.trim_end().trim_start_matches(['\n', '\r']);
            return format!("{}\n{} {}", body, reference, translation);
        }
        if start == end {
            let vk = VerseKey::new(book, chapter, start);
            return Self::format_verse_for_clipboard(verses_text, &vk, translation);
        }
        format!(
            "{} {} {}:{}-{} {}",
            verses_text.trim(),
            book,
            chapter,
            start,
            end,
            translation
        )
    }

    pub fn uninstall_module(&mut self, name: &str) -> Result<(), String> {
        let info = self
            .modules
            .get(name)
            .cloned()
            .ok_or_else(|| format!("Module {} is not installed", name))?;

        if !info.is_locked && info.module_type == ModuleType::Bible && self.unlocked_bible_count() <= 1 {
            return Err("At least one Bible translation must remain installed".to_string());
        }

        if let Some(conf_path) = self.conf_paths.get(name).cloned() {
            // Find the SWORD root directory containing this conf file.
            // Check all discovered data paths, user standard paths, or parent of mods.d.
            let root = self
                .data_paths
                .iter()
                .find(|p| conf_path.starts_with(p))
                .cloned()
                .or_else(|| {
                    [Self::user_sword_dir(), glib::home_dir().join(".sword")]
                        .iter()
                        .find(|p| conf_path.starts_with(p))
                        .cloned()
                })
                .or_else(|| {
                    conf_path
                        .parent()
                        .and_then(|p| p.parent())
                        .map(Path::to_path_buf)
                });

            if let Some(ref r) = root {
                if let Some(data_path) = Self::conf_data_path(&conf_path) {
                    Self::remove_module_data(r, &data_path, name);
                }
            }
            if let Err(e) = fs::remove_file(&conf_path) {
                debug!("Could not remove conf file {:?}: {}", conf_path, e);
            }
            self.conf_paths.remove(name);
        }

        // Clean up any cached SQLite database and fallback key for this module
        if info.module_type == ModuleType::Commentary {
            let db_path = crate::backend::commentary_db::CommentaryDb::db_path_for_module(name);
            if db_path.exists() {
                let _ = fs::remove_file(&db_path);
            }
            crate::backend::commentary_db::CommentaryDb::invalidate_cache(name);
        } else {
            let db_path = crate::backend::bible_db::BibleDb::db_path_for_module(name);
            if db_path.exists() {
                let _ = fs::remove_file(&db_path);
            }
            crate::backend::bible_db::BibleDb::invalidate_cache(name);
        }
        self.remove_stored_cipher_key(name);

        // Remember the removal so a same-named built-in doesn't reappear on restart.
        self.set_hidden(name, true);

        self.modules.remove(name);
        info!("Uninstalled SWORD module: {}", name);
        Ok(())
    }

    fn conf_data_path(conf_path: &Path) -> Option<String> {
        let raw = fs::read(conf_path).ok()?;
        super::bible_db::decode_sword_bytes(&raw).lines().find_map(|line| {
            let (k, v) = line.split_once('=')?;
            k.trim().eq_ignore_ascii_case("DataPath").then(|| v.trim().to_string())
        })
    }

    /// Deletes a module's data files. `data_path` is relative to the SWORD root
    /// (e.g. `./modules/texts/ztext/kjv/`); lexicons use a file prefix instead of a dir.
    fn remove_module_data(root: &Path, data_path: &str, name: &str) {
        let rel = data_path.trim_start_matches("./");
        if rel.is_empty() || rel.contains("..") || !rel.starts_with("modules/") {
            return;
        }
        let full = root.join(rel);
        let dir = if data_path.ends_with('/') {
            Some(full)
        } else {
            full.parent()
                .filter(|p| p.file_name().map_or(false, |f| f.eq_ignore_ascii_case(name)))
                .map(Path::to_path_buf)
        };
        if let Some(dir) = dir.filter(|d| d.starts_with(root.join("modules")) && d.is_dir()) {
            if let Err(e) = fs::remove_dir_all(&dir) {
                debug!("Failed to remove module data {:?}: {}", dir, e);
            }
        }
    }
}

/// Updates or inserts `CipherKey=<key>` in raw `.conf` bytes while preserving
/// line endings (CRLF/LF) and raw non-UTF-8 (Latin-1/Windows-1252) bytes on all other lines.
pub(crate) fn update_conf_cipher_key_bytes(raw: &[u8], key: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + key.len() + 16);
    let mut replaced = false;
    let mut pos = 0usize;
    let mut uses_crlf = false;

    while pos < raw.len() {
        let rel_lf = raw[pos..].iter().position(|&b| b == b'\n');
        let (line_end, eol_start, eol_slice) = match rel_lf {
            Some(idx) => {
                let abs_lf = pos + idx;
                if abs_lf > pos && raw[abs_lf - 1] == b'\r' {
                    uses_crlf = true;
                    (abs_lf + 1, abs_lf - 1, &raw[abs_lf - 1..abs_lf + 1])
                } else {
                    (abs_lf + 1, abs_lf, &raw[abs_lf..abs_lf + 1])
                }
            }
            None => (raw.len(), raw.len(), &[][..]),
        };

        let line_bytes = &raw[pos..eol_start];
        let is_cipher_line = line_bytes
            .iter()
            .position(|&b| b == b'=')
            .map_or(false, |eq_idx| {
                let key_slice = &line_bytes[..eq_idx];
                let trimmed_str = String::from_utf8_lossy(key_slice);
                trimmed_str
                    .trim()
                    .trim_start_matches('\u{FEFF}')
                    .eq_ignore_ascii_case("CipherKey")
            });

        if is_cipher_line && !replaced {
            out.extend_from_slice(b"CipherKey=");
            out.extend_from_slice(key.as_bytes());
            out.extend_from_slice(eol_slice);
            replaced = true;
        } else if !is_cipher_line {
            out.extend_from_slice(line_bytes);
            out.extend_from_slice(eol_slice);
        }

        pos = line_end;
    }

    if !replaced {
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.extend_from_slice(if uses_crlf { b"\r\n" } else { b"\n" });
        }
        out.extend_from_slice(b"CipherKey=");
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(if uses_crlf { b"\r\n" } else { b"\n" });
    }

    out
}

/// Appends `UnlockInfo=<unlock_info>` to raw `.conf` bytes if neither `UnlockInfo` nor
/// `UnlockURL` is already present and non-empty, preserving all existing bytes verbatim.
pub(crate) fn ensure_conf_unlock_info_bytes(raw: &[u8], unlock_info: &str) -> Vec<u8> {
    let clean: String = unlock_info
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return raw.to_vec();
    }

    let decoded = super::bible_db::decode_sword_bytes(raw);
    let (_, entries) = super::repository::parse_conf_entries(&decoded);
    let already_present = entries.iter().any(|(k, v)| {
        (k.eq_ignore_ascii_case("UnlockInfo") || k.eq_ignore_ascii_case("UnlockURL"))
            && !v.trim().is_empty()
    });
    if already_present {
        return raw.to_vec();
    }

    let uses_crlf = raw.windows(2).any(|w| w == b"\r\n");
    let eol: &[u8] = if uses_crlf { b"\r\n" } else { b"\n" };

    let mut out = Vec::with_capacity(raw.len() + clean.len() + 16);
    out.extend_from_slice(raw);
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.extend_from_slice(eol);
    }
    out.extend_from_slice(b"UnlockInfo=");
    out.extend_from_slice(clean.as_bytes());
    out.extend_from_slice(eol);
    out
}

fn sanitize_conf_text(text: &str, max_len: usize) -> String {
    let cleaned: String = text
        .chars()
        .filter(|&c| c == ' ' || (!c.is_control() && c != '\0'))
        .take(max_len)
        .collect();
    cleaned.trim().to_string()
}

/// Sanitizes verse text before injecting into WebKit reader HTML, stripping any embedded
/// markup/Strong's tags and escaping HTML special characters (&, <, >, ", ').
#[allow(dead_code)]
pub fn sanitize_verse_html(text: &str) -> String {
    let cleaned = super::bible_db::clean_verse_text(text);
    glib::markup_escape_text(&cleaned).to_string()
}

/// Splits one poetic verse into `(indent level, text)` lines for plain-text copying.
///
/// Line boundaries and levels come from the `poetry-subline poetry-subline-level-N`
/// spans in the verse's `display_html` (text before the first subline sits at the
/// verse's base `poetry_level`). The words themselves are taken, in order, from the
/// verse's plain text: each line consumes as many whitespace-separated words as its
/// rendered text contains. If the two word counts disagree, the verse is returned as
/// a single line at its base level rather than risk splitting it in the wrong place.
fn poetic_lines_for_verse(display_html: &str, base_level: u8, plain: &str) -> Vec<(u8, String)> {
    const SUBLINE_MARKER: &str = "poetry-subline-level-";
    let base_level = base_level.clamp(1, 3);

    // (level, number of words) for each rendered line.
    let mut shape: Vec<(u8, usize)> = Vec::new();
    let mut cur_level = base_level;
    let mut cur_text = String::new();
    let mut rest = display_html;
    while let Some(lt) = rest.find('<') {
        cur_text.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[lt..lt + gt + 1];
        rest = &rest[lt + gt + 1..];
        if let Some(pos) = tag.find(SUBLINE_MARKER) {
            let level = tag[pos + SUBLINE_MARKER.len()..]
                .chars()
                .next()
                .and_then(|c| c.to_digit(10))
                .map_or(base_level, |d| (d as u8).clamp(1, 3));
            shape.push((cur_level, cur_text.split_whitespace().count()));
            cur_text.clear();
            cur_level = level;
        }
    }
    cur_text.push_str(rest);
    shape.push((cur_level, cur_text.split_whitespace().count()));
    shape.retain(|(_, words)| *words > 0);

    let words: Vec<&str> = plain.split_whitespace().collect();
    let shape_words: usize = shape.iter().map(|(_, n)| n).sum();
    if shape.len() < 2 || shape_words != words.len() {
        let level = shape.first().map_or(base_level, |(lvl, _)| *lvl);
        return vec![(level, words.join(" "))];
    }

    let mut out = Vec::with_capacity(shape.len());
    let mut idx = 0;
    for (level, n) in shape {
        out.push((level, words[idx..idx + n].join(" ")));
        idx += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uninstalled_placeholders_return_unavailable_error() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("John", 1, 1);

        let kjv_html = mgr.get_rendered_passage("KJV", &vk);
        assert!(kjv_html.contains("The same was in the beginning with God"));
        for v in 1..=51 {
            assert!(kjv_html.contains(&format!("id=\"v{}\"", v)), "KJV missing verse {}", v);
        }

        // Uninstalled placeholder modules must NOT return fake verses or substitute KJV text
        for placeholder in &["ESV", "WEB", "RVA", "LSG"] {
            let html = mgr.get_rendered_passage(placeholder, &vk);
            assert!(html.contains("passage-error-card"));
            assert!(html.contains("Passage Unavailable"));
            assert!(html.contains(placeholder));
            assert!(!html.contains("In the beginning was the Word, and the Word was with God"));
        }
    }

    #[test]
    fn test_genesis_1_full_chapter() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("Genesis", 1, 1);

        let kjv_html = mgr.get_rendered_passage("KJV", &vk);
        assert!(kjv_html.contains("In the beginning God created the heaven and the earth."));
        assert!(!kjv_html.contains("strongs-tag"));
        assert!(!kjv_html.contains("&lt;span"));
        assert!(!kjv_html.contains("[H7225]"));
        assert!(!kjv_html.contains("[H0430]"));
        for v in 1..=31 {
            assert!(kjv_html.contains(&format!("id=\"v{}\"", v)), "KJV missing verse {}", v);
        }
    }

    #[test]
    fn test_psalms_23_full_chapter() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("Psalms", 23, 1);

        let kjv_html = mgr.get_rendered_passage("KJV", &vk);
        assert!(kjv_html.contains("maketh me to lie down"));
        assert!(!kjv_html.contains("strongs-tag"));
        assert!(!kjv_html.contains("&lt;span"));
        assert!(!kjv_html.contains("[H3068]"));
        for v in 1..=6 {
            assert!(kjv_html.contains(&format!("id=\"v{}\"", v)), "Missing Psalms 23:{}", v);
        }
    }

    #[test]
    fn test_verses_are_in_paragraph_form() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("John", 1, 1);
        let html = mgr.get_rendered_passage("KJV", &vk);

        // Verses must be contained in <p class="passage-paragraph"> tags
        assert!(html.contains("<p class=\"passage-paragraph\">"));
        // Verses must be inline <span class="verse" ...> elements
        assert!(html.contains("<span class=\"verse\" id=\"v1\" data-verse=\"1\">"));
        assert!(html.contains("<span class=\"verse-num\">1</span>"));
    }

    #[test]
    fn test_get_verse_text_and_format_for_clipboard() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("John", 1, 1);
        let text = mgr.get_verse_text("KJV", &vk).expect("John 1:1 KJV must exist");
        assert_eq!(
            text,
            "In the beginning was the Word, and the Word was with God, and the Word was God."
        );
        let clipboard = SwordManager::format_verse_for_clipboard(&text, &vk, "KJV");
        assert_eq!(
            clipboard,
            "In the beginning was the Word, and the Word was with God, and the Word was God. John 1:1 KJV"
        );

        let gen_vk = VerseKey::new("Genesis", 1, 9);
        let kjv_text = mgr.get_verse_text("KJV", &gen_vk).expect("Genesis 1:9 KJV must exist");
        let kjv_clipboard = SwordManager::format_verse_for_clipboard(&kjv_text, &gen_vk, "KJV");
        assert_eq!(
            kjv_clipboard,
            format!("{} Genesis 1:9 KJV", kjv_text.trim())
        );
    }

    #[test]
    fn test_get_verse_range_text_and_format_for_clipboard() {
        let mgr = SwordManager::new();
        let range_text = mgr
            .get_verse_range_text("KJV", "John", 2, 1, 4)
            .expect("John 2:1-4 KJV must exist");
        let clipboard = SwordManager::format_verse_range_for_clipboard(
            &range_text,
            "John",
            2,
            1,
            4,
            "KJV",
        );
        assert_eq!(
            clipboard,
            "And the third day there was a marriage in Cana of Galilee; and the mother of Jesus was there: And both Jesus was called, and his disciples, to the marriage. And when they wanted wine, the mother of Jesus saith unto him, They have no wine. Jesus saith unto her, Woman, what have I to do with thee? mine hour is not yet come. John 2:1-4 KJV"
        );

        // Reverse selection (anchor=4, shift-click=1) must format in ascending order
        let rev_text = mgr
            .get_verse_range_text("KJV", "John", 2, 4, 1)
            .expect("John 2:4-1 KJV must exist");
        let rev_clipboard = SwordManager::format_verse_range_for_clipboard(
            &rev_text,
            "John",
            2,
            4,
            1,
            "KJV",
        );
        assert_eq!(rev_clipboard, clipboard);

        // Single-verse range falls back to single-verse format
        let single_text = mgr
            .get_verse_range_text("KJV", "John", 2, 1, 1)
            .expect("John 2:1 KJV must exist");
        let single_clipboard = SwordManager::format_verse_range_for_clipboard(
            &single_text,
            "John",
            2,
            1,
            1,
            "KJV",
        );
        assert_eq!(
            single_clipboard,
            "And the third day there was a marriage in Cana of Galilee; and the mother of Jesus was there: John 2:1 KJV"
        );
    }

    fn isolated_manager() -> SwordManager {
        let dir = std::env::temp_dir().join(format!(
            "spatha-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let mut mgr = SwordManager {
            modules: HashMap::new(),
            conf_paths: HashMap::new(),
            data_paths: Vec::new(),
            state_dir: dir,
        };
        mgr.add_built_in_fallbacks();
        mgr
    }

    #[test]
    fn test_uninstall_keeps_last_bible() {
        let mut mgr = isolated_manager();
        mgr.modules.insert(
            "NETfree".to_string(),
            ModuleInfo::new("NETfree", "NET Bible", ModuleType::Bible, "en"),
        );
        assert_eq!(mgr.bible_count(), 2);

        assert!(mgr.uninstall_module("NETfree").is_ok());
        assert!(mgr.get_module("NETfree").is_none());
        assert!(mgr.hidden_modules().contains(&"NETfree".to_string()));

        // KJV is now the only Bible and must not be removable.
        assert!(mgr.uninstall_module("KJV").is_err());
        assert!(mgr.get_module("KJV").is_some());

        // Hidden modules stay hidden when the manager is rebuilt.
        mgr.modules.clear();
        mgr.add_built_in_fallbacks();
        assert!(mgr.get_module("NETfree").is_none());
        assert!(mgr.get_module("KJV").is_some());
    }

    #[test]
    fn test_passage_unavailable_shows_user_error() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("Romans", 8, 28);
        let html = mgr.get_rendered_passage("NonExistentBible", &vk);
        assert!(html.contains("passage-error-card"));
        assert!(html.contains("Passage Unavailable"));
        assert!(html.contains("NonExistentBible"));
        assert!(html.contains("Romans 8"));

        // ESV does not have Romans 8. It must NOT silently substitute KJV text!
        let esv_html = mgr.get_rendered_passage("ESV", &vk);
        assert!(esv_html.contains("passage-error-card"));
        assert!(esv_html.contains("Passage Unavailable"));
        assert!(!esv_html.contains("all things work together"));
    }

    #[test]
    fn test_book_not_available_in_translation() {
        let mgr = SwordManager::new();
        let vk = VerseKey::new("Tobit", 1, 1);
        let html = mgr.get_rendered_passage("KJV", &vk);
        assert!(html.contains("passage-error-card"));
        assert!(html.contains("Book Not Available in Translation"));
        assert!(html.contains("Tobit"));
        assert!(html.contains("KJV"));
    }

    #[test]
    fn test_uninstall_custom_data_path_module() {
        let temp = std::env::temp_dir().join(format!("spatha-custom-mod-{}", std::process::id()));
        let sword_root = temp.join("sword_root");
        let modsd = sword_root.join("mods.d");
        let mod_data = sword_root.join("modules/texts/ztext/testmod");
        fs::create_dir_all(&modsd).unwrap();
        fs::create_dir_all(&mod_data).unwrap();

        let conf_file = modsd.join("testmod.conf");
        let conf_content = "[TESTMOD]\nDescription=Test Module\nModDrv=zText\nDataPath=./modules/texts/ztext/testmod/\n";
        fs::write(&conf_file, conf_content).unwrap();
        fs::write(mod_data.join("test.dat"), "sample data").unwrap();

        let mut mgr = isolated_manager();
        mgr.data_paths.push(sword_root.clone());
        mgr.conf_paths.insert("TESTMOD".to_string(), conf_file.clone());
        mgr.modules.insert(
            "TESTMOD".to_string(),
            ModuleInfo::new("TESTMOD", "Test Module", ModuleType::Bible, "en"),
        );

        assert!(mgr.is_installed("TESTMOD"));
        assert!(conf_file.exists());
        assert!(mod_data.exists());

        assert!(mgr.uninstall_module("TESTMOD").is_ok());
        assert!(!mgr.is_installed("TESTMOD"));
        assert!(!conf_file.exists());
        assert!(!mod_data.exists());

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_locked_conf_parsing_and_cipher_key_persistence() {
        let temp = std::env::temp_dir().join(format!(
            "spatha-lock-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let sword_root = temp.join("sword");
        let modsd = sword_root.join("mods.d");
        let state_dir = temp.join("state");
        fs::create_dir_all(&modsd).unwrap();

        // Include raw Latin-1 0xA9 copyright byte to ensure update preserves non-UTF8 bytes.
        let mut conf_bytes = Vec::new();
        conf_bytes.extend_from_slice(
            b"[NET]\n\
              ModDrv=zText\n\
              DataPath=./modules/texts/ztext/net/\n\
              Lang=en\n\
              CipherKey=\n\
              UnlockInfo=Visit <a href=\"https://store.bible.org/store/product/108\">store</a>\n\
              Copyright=Copyright ",
        );
        conf_bytes.push(0xA9);
        conf_bytes.extend_from_slice(b" Bible.org\nDescription=NET Bible\n");
        let conf_path = modsd.join("net.conf");
        fs::write(&conf_path, &conf_bytes).unwrap();

        let mut mgr = SwordManager {
            modules: HashMap::new(),
            conf_paths: HashMap::new(),
            data_paths: vec![sword_root.clone()],
            state_dir: state_dir.clone(),
        };
        mgr.scan_installed_modules();
        mgr.add_built_in_fallbacks();

        let net = mgr.get_module("NET").expect("NET must load");
        assert!(net.is_locked);
        assert!(net.is_encrypted);
        assert!(net.unlock_info.as_deref().unwrap().contains("store.bible.org"));
        assert!(mgr.is_module_locked("NET"));

        // Locked passage returns Module Locked card
        let html = mgr.get_rendered_passage("NET", &VerseKey::new("John", 1, 1));
        assert!(html.contains("passage-error-card"));
        assert!(html.contains("Module Locked"));
        assert!(html.contains("NET"));

        // Unlocking updates .conf while preserving Latin-1 0xA9 byte
        mgr.set_cipher_key("NET", "TestUnlockKey123").unwrap();
        assert!(!mgr.is_module_locked("NET"));
        let net_unlocked = mgr.get_module("NET").unwrap();
        assert!(!net_unlocked.is_locked);
        assert!(net_unlocked.is_encrypted);

        let updated_raw = fs::read(&conf_path).unwrap();
        assert!(updated_raw.contains(&0xA9));
        let updated_str = String::from_utf8_lossy(&updated_raw);
        assert!(updated_str.contains("CipherKey=TestUnlockKey123"));

        // Reload from disk stays unlocked
        let reloaded = SwordManager::parse_conf_file_with_state_dir(&conf_path, &state_dir).unwrap();
        assert!(!reloaded.is_locked);
        assert!(reloaded.is_encrypted);

        // Fallback key storage when .conf is not present/writable
        let mut fallback_mod = ModuleInfo::new("ReadOnlyBible", "Read-only encrypted", ModuleType::Bible, "en");
        fallback_mod.is_encrypted = true;
        fallback_mod.is_locked = true;
        mgr.modules.insert("ReadOnlyBible".to_string(), fallback_mod);
        mgr.set_cipher_key("ReadOnlyBible", "FallbackSecret").unwrap();
        assert!(!mgr.is_module_locked("ReadOnlyBible"));
        assert_eq!(
            SwordManager::load_stored_cipher_key_from(&state_dir, "readonlybible").as_deref(),
            Some("FallbackSecret")
        );

        // Locked Bibles can always be uninstalled even if only 1 unlocked Bible remains
        let mut locked_only = ModuleInfo::new("LockedCom", "Locked Bible", ModuleType::Bible, "en");
        locked_only.is_encrypted = true;
        locked_only.is_locked = true;
        mgr.modules.insert("LockedCom".to_string(), locked_only);
        assert!(mgr.uninstall_module("LockedCom").is_ok());

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_windows1252_conf_decoding_and_ensure_unlock_info() {
        let temp = std::env::temp_dir().join(format!(
            "spatha-win1252-conf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let modsd = temp.join("mods.d");
        fs::create_dir_all(&modsd).unwrap();

        // Simulate real Bible.org netnotes.conf: Windows-1252 bytes (0xAE '®', 0x92 '’', 0x93 '“', 0x94 '”'),
        // long About= with http:// links, and no UnlockInfo= line.
        let mut raw_conf = Vec::new();
        raw_conf.extend_from_slice(
            b"[NETnotes]\n\
              ModDrv=zCom\n\
              DataPath=./modules/comments/zcom/netnotes/\n\
              Lang=en\n\
              CipherKey=\n\
              Description=NET Bible",
        );
        raw_conf.push(0xAE);
        raw_conf.extend_from_slice(b" Footnotes\nAbout=The NET Bible");
        raw_conf.push(0xAE);
        raw_conf.extend_from_slice(b", ");
        raw_conf.push(0x93);
        raw_conf.extend_from_slice(b"The translators");
        raw_conf.push(0x92);
        raw_conf.extend_from_slice(b" notes");
        raw_conf.push(0x94);
        raw_conf.extend_from_slice(b" See http://www.bible.org/endorsements\n");

        let conf_path = modsd.join("netnotes.conf");
        fs::write(&conf_path, &raw_conf).unwrap();

        let parsed = SwordManager::parse_conf_file_with_state_dir(&conf_path, &temp.join("state"))
            .expect("Windows-1252 netnotes.conf must parse");
        assert!(parsed.is_locked);
        assert!(parsed.is_encrypted);
        assert!(!parsed.description.contains('\u{FFFD}'));
        assert!(parsed.description.contains('®'));
        let about = parsed.about.as_deref().unwrap();
        assert!(!about.contains('\u{FFFD}'));
        assert!(about.contains("®"));
        assert!(about.contains("“The translators’ notes”"));
        // About endorsements must NOT be treated as UnlockInfo
        assert_eq!(parsed.unlock_info, None);

        // Appending catalog UnlockInfo preserves original Windows-1252 bytes and avoids overwriting existing UnlockInfo
        let catalog_ui = "Please visit the online store of bible.org to purchase an unlock key: <a href=\"https://store.bible.org/store/product/108\">NET Bible</a>";
        SwordManager::persist_unlock_info_if_missing(&conf_path, catalog_ui);
        let after = fs::read(&conf_path).unwrap();
        assert!(after.contains(&0xAE));
        assert!(after.contains(&0x92));
        assert!(after.contains(&0x93));
        assert!(after.contains(&0x94));

        let reloaded = SwordManager::parse_conf_file_with_state_dir(&conf_path, &temp.join("state"))
            .expect("Reloaded netnotes.conf parses");
        assert_eq!(reloaded.unlock_info.as_deref(), Some(catalog_ui));

        // Second call with a different string must NOT overwrite existing UnlockInfo
        let unchanged = ensure_conf_unlock_info_bytes(&after, "Different text");
        assert_eq!(unchanged, after);

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_rich_scripture_rendering_keeps_clipboard_plain() {
        let mgr = SwordManager::new();

        // 1. KJV Matthew 5:3 renders Words of Christ in red + translator italics,
        //    while get_verse_text / clipboard stays clean plain text.
        let matt5 = mgr.get_rendered_passage("KJV", &VerseKey::new("Matthew", 5, 3));
        assert!(matt5.contains("<span class=\"words-of-christ\">"));
        assert!(matt5.contains("<em class=\"trans-added\">are</em>"));
        let plain_matt5 = mgr
            .get_verse_text("KJV", &VerseKey::new("Matthew", 5, 3))
            .expect("Matt 5:3 plain text");
        assert_eq!(
            plain_matt5,
            "Blessed are the poor in spirit: for theirs is the kingdom of heaven."
        );
        assert!(!plain_matt5.contains('<'));

        // 2. KJV Psalms 23:1 renders Divine Name small caps and italicized psalm superscription,
        //    while get_verse_text stays pure plain text without the heading.
        let ps23 = mgr.get_rendered_passage("KJV", &VerseKey::new("Psalms", 23, 1));
        assert!(ps23.contains("<span class=\"divine-name\">Lord</span>"));
        assert!(ps23.contains("<h3 class=\"section-heading psalm-heading\">A Psalm of David.</h3>"));
        let plain_ps23 = mgr
            .get_verse_text("KJV", &VerseKey::new("Psalms", 23, 1))
            .expect("Ps 23:1 plain text");
        assert!(!plain_ps23.contains('<'));
        assert!(!plain_ps23.contains("Psalm of David"));

        // 3. Prose + poetry stanza grouping transition test
        let blocks = super::super::sample_data::group_display_verses_into_blocks(
            vec![
                super::super::bible_db::DisplayVerse {
                    verse: 1,
                    html: "Then God spoke:".to_string(),
                    poetry_level: 0,
                    stanza_break: false,
                },
                super::super::bible_db::DisplayVerse {
                    verse: 2,
                    html: "Line one<span class=\"poetry-subline poetry-subline-level-2\">Line two</span>".to_string(),
                    poetry_level: 1,
                    stanza_break: false,
                },
                super::super::bible_db::DisplayVerse {
                    verse: 3,
                    html: "Stanza two line one".to_string(),
                    poetry_level: 2,
                    stanza_break: true,
                },
            ],
            "Genesis",
            99,
            &std::collections::HashSet::new(),
        );
        assert_eq!(blocks.len(), 3);
        assert!(matches!(blocks[0], super::super::sample_data::PassageBlock::Prose(_)));
        assert!(matches!(blocks[1], super::super::sample_data::PassageBlock::Poetry(_)));
        assert!(matches!(blocks[2], super::super::sample_data::PassageBlock::Poetry(_)));
    }
    #[test]
    fn test_poetic_lines_for_verse_uses_plain_words_and_subline_levels() {
        // NETtext Psalm 23:1: superscription at base level, then two sublines.
        let html = "<em>A psalm of David.</em><span class=\"poetry-subline poetry-subline-level-1\">The <span class=\"divine-name\">Lord</span> is my shepherd,</span><span class=\"poetry-subline poetry-subline-level-2\">I lack nothing.</span>";
        let plain = "A psalm of David. The LORD is my shepherd, I lack nothing.";
        assert_eq!(
            poetic_lines_for_verse(html, 1, plain),
            vec![
                (1, "A psalm of David.".to_string()),
                (1, "The LORD is my shepherd,".to_string()),
                (2, "I lack nothing.".to_string()),
            ]
        );

        // A verse with no sublines is one line at its base level.
        assert_eq!(
            poetic_lines_for_verse("He restores my strength.", 2, "He restores my strength."),
            vec![(2, "He restores my strength.".to_string())]
        );

        // If the word counts disagree, never split mid-thought: keep one line.
        assert_eq!(
            poetic_lines_for_verse(
                "One two<span class=\"poetry-subline poetry-subline-level-2\">three</span>",
                1,
                "One two three four"
            ),
            vec![(1, "One two three four".to_string())]
        );
    }

    #[test]
    fn test_multiline_clipboard_format_puts_reference_on_own_line() {
        let text = "The LORD is my shepherd,\n    I lack nothing.";
        assert_eq!(
            SwordManager::format_verse_range_for_clipboard(text, "Psalms", 23, 1, 1, "NETtext"),
            "The LORD is my shepherd,\n    I lack nothing.\nPsalms 23:1 NETtext"
        );
        // Leading indentation of the first line must survive.
        assert_eq!(
            SwordManager::format_verse_range_for_clipboard(
                "    indented\nnot indented",
                "Psalms",
                23,
                2,
                1,
                "NETtext"
            ),
            "    indented\nnot indented\nPsalms 23:1-2 NETtext"
        );
    }

    #[test]
    fn test_poetry_copy_matches_plain_copy_for_prose() {
        let mgr = SwordManager::new();
        assert_eq!(
            mgr.get_verse_range_text_with_poetry("KJV", "John", 2, 1, 4),
            mgr.get_verse_range_text("KJV", "John", 2, 1, 4)
        );
    }

    #[test]
    fn test_poetry_copy_real_nettext_psalm_23() {
        let sword_dir = glib::user_data_dir().join("sword");
        if !sword_dir.join("mods.d/nettext.conf").exists() {
            return;
        }
        super::super::bible_db::BibleDb::ensure_search_index("NETtext", &[sword_dir])
            .expect("NETtext indexing must succeed");
        let mgr = SwordManager::new();
        let text = mgr
            .get_verse_range_text_with_poetry("NETtext", "Psalms", 23, 1, 2)
            .expect("Ps 23:1-2 NETtext");
        assert_eq!(
            text,
            "A psalm of David.\nThe LORD is my shepherd,\n    I lack nothing.\nHe takes me to lush pastures,\n    he leads me to refreshing water."
        );
        // Every word of the plain copy is present, in order.
        let plain = mgr.get_verse_range_text("NETtext", "Psalms", 23, 1, 2).unwrap();
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>(),
            plain.split_whitespace().collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_poetry_copy_real_nasb_psalm_23() {
        let sword_dir = glib::user_data_dir().join("sword");
        if !sword_dir.join("mods.d/nasb.conf").exists() {
            return;
        }
        super::super::bible_db::BibleDb::ensure_search_index("NASB", &[sword_dir])
            .expect("NASB indexing must succeed");
        let mgr = SwordManager::new();
        let text = mgr
            .get_verse_range_text_with_poetry("NASB", "Psalms", 23, 1, 4)
            .expect("Ps 23:1-4 NASB");
        assert!(
            text.contains("\n    I will not be in need."),
            "Expected indented poetic line in NASB Ps 23:1-4, got:\n{}",
            text
        );
        assert!(
            text.contains("For the sake of His name.\n\nEven though I walk through the valley of the shadow of death,"),
            "Expected stanza break between Ps 23:3 and 23:4 in NASB, got:\n{}",
            text
        );
        let plain = mgr.get_verse_range_text("NASB", "Psalms", 23, 1, 4).unwrap();
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>(),
            plain.split_whitespace().collect::<Vec<_>>()
        );
    }
}
