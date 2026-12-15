//! Verse of the Day selection, liturgical calendar calculation, and translation fallback.

use once_cell::sync::OnceCell;
use serde::Deserialize;
use std::collections::HashSet;

use super::bible_db::{clean_verse_text, BibleDb};
use super::module::ModuleType;
use super::repository::is_rtl_language;
use super::sample_data;
use super::sword::SwordManager;

static EMBEDDED_DATASET_JSON: &str = include_str!("../../data/resources/verse-of-the-day.json");
static LOADED_DATASET: OnceCell<VotdDataset> = OnceCell::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SimpleDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl SimpleDate {
    pub const fn new(year: i32, month: u32, day: u32) -> Self {
        Self { year, month, day }
    }

    /// Returns today's date in the user's local timezone.
    pub fn today_local() -> Self {
        if let Ok(dt) = gtk::glib::DateTime::now_local() {
            Self {
                year: dt.year(),
                month: dt.month() as u32,
                day: dt.day_of_month() as u32,
            }
        } else {
            Self::new(2026, 1, 1)
        }
    }

    /// Days since 1970-01-01 (Howard Hinnant's Gregorian civil algorithm).
    pub fn to_epoch_days(self) -> i32 {
        let y = if self.month <= 2 {
            self.year - 1
        } else {
            self.year
        };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u32;
        let m_adj = if self.month > 2 {
            self.month - 3
        } else {
            self.month + 9
        };
        let doy = (153 * m_adj + 2) / 5 + self.day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe as i32 - 719_468
    }

    pub fn from_epoch_days(z: i32) -> Self {
        let z = z + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u32;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe as i32 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if month <= 2 { y + 1 } else { y };
        Self { year, month, day }
    }

    pub fn add_days(self, delta: i32) -> Self {
        Self::from_epoch_days(self.to_epoch_days() + delta)
    }

    pub fn days_since(self, other: Self) -> i32 {
        self.to_epoch_days() - other.to_epoch_days()
    }

    /// Weekday where Sunday = 0, Monday = 1, ..., Saturday = 6.
    pub fn weekday(self) -> u32 {
        (self.to_epoch_days() + 4).rem_euclid(7) as u32
    }

    /// Zero-based day of the year (0 = Jan 1, 364 = Dec 31 in non-leap years).
    pub fn day_of_year(self) -> u32 {
        self.days_since(Self::new(self.year, 1, 1)) as u32
    }

    /// Formats the date as an uppercase header string, e.g. `"SATURDAY, DECEMBER 12, 2026"`.
    pub fn format_header(self) -> String {
        let weekday_name = match self.weekday() {
            0 => "SUNDAY",
            1 => "MONDAY",
            2 => "TUESDAY",
            3 => "WEDNESDAY",
            4 => "THURSDAY",
            5 => "FRIDAY",
            _ => "SATURDAY",
        };
        let month_name = match self.month {
            1 => "JANUARY",
            2 => "FEBRUARY",
            3 => "MARCH",
            4 => "APRIL",
            5 => "MAY",
            6 => "JUNE",
            7 => "JULY",
            8 => "AUGUST",
            9 => "SEPTEMBER",
            10 => "OCTOBER",
            11 => "NOVEMBER",
            12 => "DECEMBER",
            _ => "",
        };
        format!("{}, {} {}, {}", weekday_name, month_name, self.day, self.year)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct VotdDataset {
    #[allow(dead_code)]
    pub meta: DatasetMeta,
    pub holidays: Vec<Holiday>,
    pub verses: Vec<VerseEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct DatasetMeta {
    pub name: String,
    pub source: String,
    #[serde(rename = "sourceUrl")]
    pub source_url: String,
    pub license: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Holiday {
    pub id: String,
    pub name: String,
    pub description: String,
    #[allow(dead_code)]
    pub tradition: String,
    pub symbol: String,
    pub rule: HolidayRule,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum HolidayRule {
    #[serde(rename = "fixed")]
    Fixed { month: u32, day: u32 },
    #[serde(rename = "easterOffset")]
    EasterOffset { days: i32, duration: Option<u32> },
    #[serde(rename = "adventOffset")]
    AdventOffset { days: i32, duration: Option<u32> },
    #[serde(rename = "baptismOfTheLord")]
    BaptismOfTheLord,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VerseEntry {
    pub book: String,
    pub chapter: u32,
    pub verse: u32,
    #[serde(rename = "endVerse")]
    pub end_verse: Option<u32>,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HolidayMatch {
    pub holiday: Holiday,
    pub duration: u32,
    pub day_index: u32,
}

#[derive(Debug, Clone)]
pub struct VotdSelection {
    pub date: SimpleDate,
    pub usfm_book: String,
    pub book_name: String,
    pub chapter: u32,
    pub start_verse: u32,
    pub end_verse: u32,
    pub categories: Vec<String>,
    pub holiday: Option<Holiday>,
    pub holiday_day_index: Option<u32>,
}

impl VotdSelection {
    /// Human-readable passage reference (uses en-dash for multi-verse ranges, e.g. `"Numbers 6:24–26"`).
    pub fn display_reference(&self) -> String {
        if self.end_verse > self.start_verse {
            format!(
                "{} {}:{}–{}",
                self.book_name, self.chapter, self.start_verse, self.end_verse
            )
        } else {
            format!("{} {}:{}", self.book_name, self.chapter, self.start_verse)
        }
    }

    /// Returns the first non-holiday topic formatted with title capitalization (e.g. `"Peace"`).
    pub fn primary_topic(&self) -> Option<String> {
        let holiday_id = self.holiday.as_ref().map(|h| h.id.as_str());
        self.categories
            .iter()
            .find(|c| Some(c.as_str()) != holiday_id)
            .map(|topic| capitalize_topic(topic))
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedVotd {
    pub translation: String,
    pub requested_translation: String,
    pub did_fallback: bool,
    pub verses: Vec<(u32, String)>,
    pub plain_text: String,
    pub is_rtl: bool,
}

impl ResolvedVotd {
    /// Formats the passage for Pango markup inside the dialog's `GtkLabel`.
    pub fn pango_markup(&self) -> String {
        self.pango_markup_with_verse_color(None)
    }

    /// Formats the passage for Pango markup, optionally tinting superscript verse numbers
    /// (e.g. liturgical gold `#ad731f` / `#e6b85c` on holidays).
    pub fn pango_markup_with_verse_color(&self, verse_num_color: Option<&str>) -> String {
        if self.verses.len() <= 1 {
            return gtk::glib::markup_escape_text(&self.plain_text).to_string();
        }
        let mut parts = Vec::with_capacity(self.verses.len());
        for (num, text) in &self.verses {
            let escaped = gtk::glib::markup_escape_text(text.trim());
            if let Some(color) = verse_num_color {
                parts.push(format!(
                    "<span size=\"x-small\" weight=\"semibold\" rise=\"5500\" foreground=\"{}\" alpha=\"85%\">{}</span>&#8201;{}",
                    color, num, escaped
                ));
            } else {
                parts.push(format!(
                    "<span size=\"x-small\" weight=\"semibold\" rise=\"5500\" alpha=\"85%\">{}</span>&#8201;{}",
                    num, escaped
                ));
            }
        }
        parts.join(" ")
    }

    /// Formats the passage for copying to the clipboard:
    /// - Single verse: `"{text} {Book} {chapter}:{verse} {translation}"`
    /// - Range: `"{joined_text} {Book} {chapter}:{start}-{end} {translation}"`
    pub fn clipboard_text(&self, selection: &VotdSelection) -> String {
        SwordManager::format_verse_range_for_clipboard(
            &self.plain_text,
            &selection.book_name,
            selection.chapter,
            selection.start_verse,
            selection.end_verse,
            &self.translation,
        )
    }
}

/// Loads and caches the bundled `verse-of-the-day.json` dataset.
pub fn dataset() -> &'static VotdDataset {
    LOADED_DATASET.get_or_init(|| {
        let raw_json = gtk::gio::resources_lookup_data(
            "/io/github/noremacam/Spatha/verse-of-the-day.json",
            gtk::gio::ResourceLookupFlags::NONE,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
        .unwrap_or_else(|| EMBEDDED_DATASET_JSON.to_string());

        serde_json::from_str(&raw_json).expect("Bundled verse-of-the-day.json must be valid JSON")
    })
}

/// Anonymous Gregorian / Meeus-Jones-Butcher algorithm for Easter Sunday.
pub fn easter_sunday(year: i32) -> SimpleDate {
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = ((h + l - 7 * m + 114) / 31) as u32;
    let day = (((h + l - 7 * m + 114) % 31) + 1) as u32;
    SimpleDate::new(year, month, day)
}

/// First Sunday of Advent: first Sunday on or after November 27 (Nov 27 – Dec 3).
pub fn first_sunday_of_advent(year: i32) -> SimpleDate {
    let nov27 = SimpleDate::new(year, 11, 27);
    let offset = (7 - nov27.weekday()) % 7;
    nov27.add_days(offset as i32)
}

/// Baptism of the Lord: first Sunday on or after January 7 (Jan 7 – Jan 13).
pub fn baptism_of_the_lord(year: i32) -> SimpleDate {
    let jan7 = SimpleDate::new(year, 1, 7);
    let offset = (7 - jan7.weekday()) % 7;
    jan7.add_days(offset as i32)
}

/// Matches a holiday in exact dataset array order (movable feasts precede fixed dates).
pub fn match_holiday(date: SimpleDate, ds: &VotdDataset) -> Option<HolidayMatch> {
    let easter = easter_sunday(date.year);
    let advent = first_sunday_of_advent(date.year);
    let baptism = baptism_of_the_lord(date.year);

    for holiday in &ds.holidays {
        match holiday.rule {
            HolidayRule::Fixed { month, day } => {
                if date.month == month && date.day == day {
                    return Some(HolidayMatch {
                        holiday: holiday.clone(),
                        duration: 1,
                        day_index: 0,
                    });
                }
            }
            HolidayRule::EasterOffset { days, duration } => {
                let start = easter.add_days(days);
                let dur = duration.unwrap_or(1).max(1);
                let diff = date.days_since(start);
                if diff >= 0 && (diff as u32) < dur {
                    return Some(HolidayMatch {
                        holiday: holiday.clone(),
                        duration: dur,
                        day_index: diff as u32,
                    });
                }
            }
            HolidayRule::AdventOffset { days, duration } => {
                let start = advent.add_days(days);
                let dur = duration.unwrap_or(1).max(1);
                let diff = date.days_since(start);
                if diff >= 0 && (diff as u32) < dur {
                    return Some(HolidayMatch {
                        holiday: holiday.clone(),
                        duration: dur,
                        day_index: diff as u32,
                    });
                }
            }
            HolidayRule::BaptismOfTheLord => {
                if date == baptism {
                    return Some(HolidayMatch {
                        holiday: holiday.clone(),
                        duration: 1,
                        day_index: 0,
                    });
                }
            }
        }
    }
    None
}

/// 32-bit FNV-1a over UTF-8 bytes + MurmurHash3 `fmix32` finalizer.
pub fn hash_key(key: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in key.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h
}

fn sort_entries<'a>(entries: Vec<&'a VerseEntry>, prefix: &str) -> Vec<&'a VerseEntry> {
    let mut keyed: Vec<(u32, String, &'a VerseEntry)> = entries
        .into_iter()
        .map(|entry| {
            let key = format!("{}|{} {}:{}", prefix, entry.book, entry.chapter, entry.verse);
            let h = hash_key(&key);
            (h, key, entry)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    keyed.into_iter().map(|(_, _, entry)| entry).collect()
}

/// Deterministically selects the Verse of the Day for `date` using the bundled dataset.
pub fn select_verse_for_date(date: SimpleDate) -> VotdSelection {
    select_verse_for_date_in_dataset(date, dataset())
}

pub fn select_verse_for_date_in_dataset(date: SimpleDate, ds: &VotdDataset) -> VotdSelection {
    if let Some(hm) = match_holiday(date, ds) {
        let holiday_verses: Vec<&VerseEntry> = ds
            .verses
            .iter()
            .filter(|v| v.categories.iter().any(|c| c == &hm.holiday.id))
            .collect();

        if !holiday_verses.is_empty() {
            let prefix = format!("|{}", hm.holiday.id);
            let sorted = sort_entries(holiday_verses, &prefix);
            let idx = ((date.year.max(0) as usize) * (hm.duration as usize)
                + (hm.day_index as usize))
                % sorted.len();
            let chosen = sorted[idx];
            let end_verse = chosen.end_verse.unwrap_or(chosen.verse).max(chosen.verse);
            return VotdSelection {
                date,
                usfm_book: chosen.book.clone(),
                book_name: usfm_to_canonical_book(&chosen.book)
                    .unwrap_or(&chosen.book)
                    .to_string(),
                chapter: chosen.chapter,
                start_verse: chosen.verse,
                end_verse,
                categories: chosen.categories.clone(),
                holiday: Some(hm.holiday),
                holiday_day_index: Some(hm.day_index),
            };
        }
    }

    let holiday_ids: HashSet<&str> = ds.holidays.iter().map(|h| h.id.as_str()).collect();
    let ordinary_verses: Vec<&VerseEntry> = ds
        .verses
        .iter()
        .filter(|v| !v.categories.iter().any(|c| holiday_ids.contains(c.as_str())))
        .collect();

    let prefix = format!("|{}", date.year);
    let sorted = sort_entries(ordinary_verses, &prefix);
    let doy = date.day_of_year() as usize;
    let chosen = sorted[doy % sorted.len()];
    let end_verse = chosen.end_verse.unwrap_or(chosen.verse).max(chosen.verse);

    VotdSelection {
        date,
        usfm_book: chosen.book.clone(),
        book_name: usfm_to_canonical_book(&chosen.book)
            .unwrap_or(&chosen.book)
            .to_string(),
        chapter: chosen.chapter,
        start_verse: chosen.verse,
        end_verse,
        categories: chosen.categories.clone(),
        holiday: None,
        holiday_day_index: None,
    }
}

/// Maps 66-book USFM 3-letter codes to Spatha's canonical English book names.
pub fn usfm_to_canonical_book(code: &str) -> Option<&'static str> {
    match code.trim().to_ascii_uppercase().as_str() {
        "GEN" => Some("Genesis"),
        "EXO" => Some("Exodus"),
        "LEV" => Some("Leviticus"),
        "NUM" => Some("Numbers"),
        "DEU" => Some("Deuteronomy"),
        "JOS" => Some("Joshua"),
        "JDG" => Some("Judges"),
        "RUT" => Some("Ruth"),
        "1SA" => Some("1 Samuel"),
        "2SA" => Some("2 Samuel"),
        "1KI" => Some("1 Kings"),
        "2KI" => Some("2 Kings"),
        "1CH" => Some("1 Chronicles"),
        "2CH" => Some("2 Chronicles"),
        "EZR" => Some("Ezra"),
        "NEH" => Some("Nehemiah"),
        "EST" => Some("Esther"),
        "JOB" => Some("Job"),
        "PSA" => Some("Psalms"),
        "PRO" => Some("Proverbs"),
        "ECC" => Some("Ecclesiastes"),
        "SNG" => Some("Song of Solomon"),
        "ISA" => Some("Isaiah"),
        "JER" => Some("Jeremiah"),
        "LAM" => Some("Lamentations"),
        "EZK" => Some("Ezekiel"),
        "DAN" => Some("Daniel"),
        "HOS" => Some("Hosea"),
        "JOL" => Some("Joel"),
        "AMO" => Some("Amos"),
        "OBA" => Some("Obadiah"),
        "JON" => Some("Jonah"),
        "MIC" => Some("Micah"),
        "NAM" => Some("Nahum"),
        "HAB" => Some("Habakkuk"),
        "ZEP" => Some("Zephaniah"),
        "HAG" => Some("Haggai"),
        "ZEC" => Some("Zechariah"),
        "MAL" => Some("Malachi"),
        "MAT" => Some("Matthew"),
        "MRK" => Some("Mark"),
        "LUK" => Some("Luke"),
        "JHN" => Some("John"),
        "ACT" => Some("Acts"),
        "ROM" => Some("Romans"),
        "1CO" => Some("1 Corinthians"),
        "2CO" => Some("2 Corinthians"),
        "GAL" => Some("Galatians"),
        "EPH" => Some("Ephesians"),
        "PHP" => Some("Philippians"),
        "COL" => Some("Colossians"),
        "1TH" => Some("1 Thessalonians"),
        "2TH" => Some("2 Thessalonians"),
        "1TI" => Some("1 Timothy"),
        "2TI" => Some("2 Timothy"),
        "TIT" => Some("Titus"),
        "PHM" => Some("Philemon"),
        "HEB" => Some("Hebrews"),
        "JAS" => Some("James"),
        "1PE" => Some("1 Peter"),
        "2PE" => Some("2 Peter"),
        "1JN" => Some("1 John"),
        "2JN" => Some("2 John"),
        "3JN" => Some("3 John"),
        "JUD" => Some("Jude"),
        "REV" => Some("Revelation"),
        _ => None,
    }
}

/// Maps Apple SF Symbol names in the dataset to standard GNOME symbolic icon names.
pub fn sf_symbol_to_gnome_icon(symbol: &str) -> &'static str {
    match symbol {
        "star.fill" | "star.circle.fill" | "star.leadinghalf.filled" | "sparkles" | "sparkle" => {
            "starred-symbolic"
        }
        "sun.max.fill" | "sunrise.fill" | "sun.dust.fill" | "rays" => "weather-clear-symbolic",
        "moon.stars.fill" => "weather-clear-night-symbolic",
        "flame" | "flame.fill" => "weather-clear-symbolic",
        "heart.fill" => "emblem-favorite-symbolic",
        "book.closed.fill" => "accessories-dictionary-symbolic",
        _ => "starred-symbolic",
    }
}

fn capitalize_topic(topic: &str) -> String {
    let mut chars = topic.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

/// Builds the deduplicated translation fallback candidate list in blueprint priority order:
/// 1. `preferred_translation`
/// 2. `secondary_translation` (if installed)
/// 3. Installed Bibles sharing the same language as `preferred_translation` (putting `KJV` first within English)
/// 4. Bundled `KJV`
/// 5. All remaining installed Bibles
pub fn build_translation_candidates(
    mgr: &SwordManager,
    preferred_translation: &str,
    secondary_translation: Option<&str>,
) -> Vec<String> {
    let installed_bibles = mgr.list_modules(Some(ModuleType::Bible));
    let mut candidates: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_unique = |name: &str| {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = trimmed.to_ascii_uppercase();
        if seen.insert(key) {
            candidates.push(trimmed.to_string());
        }
    };

    // 1. Preferred translation
    push_unique(preferred_translation);

    // 2. Secondary translation (if installed)
    if let Some(sec) = secondary_translation {
        if installed_bibles
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(sec))
        {
            push_unique(sec);
        }
    }

    // 3. Installed Bibles sharing the same language as preferred_translation (KJV first within English)
    let pref_lang = mgr.module_language(preferred_translation);
    let pref_primary = primary_lang_tag(&pref_lang);

    let mut same_lang: Vec<&str> = installed_bibles
        .iter()
        .filter(|m| primary_lang_tag(&m.language) == pref_primary)
        .map(|m| m.name.as_str())
        .collect();
    if pref_primary == "en" {
        same_lang.sort_by(|a, b| {
            let a_is_kjv = a.eq_ignore_ascii_case("KJV");
            let b_is_kjv = b.eq_ignore_ascii_case("KJV");
            b_is_kjv.cmp(&a_is_kjv).then_with(|| a.cmp(b))
        });
    }
    for name in same_lang {
        push_unique(name);
    }

    // 4. Bundled KJV
    push_unique("KJV");

    // 5. All remaining installed Bibles
    for bible in &installed_bibles {
        push_unique(&bible.name);
    }

    candidates
}

fn primary_lang_tag(code: &str) -> String {
    code.trim()
        .split(|c| c == '-' || c == '_')
        .next()
        .unwrap_or("en")
        .to_ascii_lowercase()
}

/// Resolves the verse text for `selection` starting with `preferred_translation` and automatically
/// falling back across installed translations if the book is unavailable or text is empty.
pub fn resolve_verse_text(
    mgr: &SwordManager,
    selection: &VotdSelection,
    preferred_translation: &str,
    secondary_translation: Option<&str>,
) -> Option<ResolvedVotd> {
    let candidates = build_translation_candidates(mgr, preferred_translation, secondary_translation);

    for candidate in candidates {
        if !BibleDb::module_contains_book(&candidate, &selection.book_name) {
            continue;
        }

        let chapter_verses =
            sample_data::get_chapter_verses(&candidate, &selection.book_name, selection.chapter);
        let mut collected: Vec<(u32, String)> = Vec::new();
        for v in selection.start_verse..=selection.end_verse {
            if let Some((_, raw)) = chapter_verses.iter().find(|(num, _)| *num == v) {
                let cleaned = clean_verse_text(raw).trim().to_string();
                if !cleaned.is_empty() {
                    collected.push((v, cleaned));
                }
            }
        }

        // Fall back to a range query if per-verse collection returned empty
        if collected.is_empty() {
            if let Some(range_text) = mgr.get_verse_range_text(
                &candidate,
                &selection.book_name,
                selection.chapter,
                selection.start_verse,
                selection.end_verse,
            ) {
                let trimmed = range_text.trim().to_string();
                if !trimmed.is_empty() {
                    collected.push((selection.start_verse, trimmed));
                }
            }
        }

        if !collected.is_empty() {
            let plain_text = collected
                .iter()
                .map(|(_, t)| t.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let lang = mgr.module_language(&candidate);
            let did_fallback = !candidate.eq_ignore_ascii_case(preferred_translation);
            return Some(ResolvedVotd {
                translation: candidate,
                requested_translation: preferred_translation.to_string(),
                did_fallback,
                verses: collected,
                plain_text,
                is_rtl: is_rtl_language(&lang),
            });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_movable_liturgical_dates_golden_vectors() {
        // Easter Sunday
        assert_eq!(easter_sunday(2026), SimpleDate::new(2026, 4, 5));
        assert_eq!(easter_sunday(2027), SimpleDate::new(2027, 3, 28));
        assert_eq!(easter_sunday(2028), SimpleDate::new(2028, 4, 16));
        assert_eq!(easter_sunday(2029), SimpleDate::new(2029, 4, 1));
        assert_eq!(easter_sunday(2030), SimpleDate::new(2030, 4, 21));

        // First Sunday of Advent
        assert_eq!(first_sunday_of_advent(2026), SimpleDate::new(2026, 11, 29));
        assert_eq!(first_sunday_of_advent(2027), SimpleDate::new(2027, 11, 28));
        assert_eq!(first_sunday_of_advent(2028), SimpleDate::new(2028, 12, 3));

        // Baptism of the Lord
        assert_eq!(baptism_of_the_lord(2026), SimpleDate::new(2026, 1, 11));
        assert_eq!(baptism_of_the_lord(2027), SimpleDate::new(2027, 1, 10));

        // Collision precedence: 2016-03-25 -> good-friday (beats annunciation)
        let ds = dataset();
        let collision = match_holiday(SimpleDate::new(2016, 3, 25), ds)
            .expect("2016-03-25 must match a holiday");
        assert_eq!(collision.holiday.id, "good-friday");
    }

    #[test]
    fn test_ordinary_days_golden_vectors() {
        let s1 = select_verse_for_date(SimpleDate::new(2026, 1, 2));
        assert!(s1.holiday.is_none());
        assert_eq!(s1.display_reference(), "Psalms 63:3");

        let s2 = select_verse_for_date(SimpleDate::new(2026, 7, 4));
        assert!(s2.holiday.is_none());
        assert_eq!(s2.display_reference(), "John 14:2");

        let s3 = select_verse_for_date(SimpleDate::new(2026, 11, 28));
        assert!(s3.holiday.is_none());
        assert_eq!(s3.display_reference(), "Psalms 40:1");

        let s4 = select_verse_for_date(SimpleDate::new(2026, 12, 12));
        assert!(s4.holiday.is_none());
        assert_eq!(s4.display_reference(), "Ecclesiastes 12:13");
        assert_eq!(s4.date.format_header(), "SATURDAY, DECEMBER 12, 2026");
    }

    #[test]
    fn test_holiday_picks_golden_vectors() {
        let easter_2026 = select_verse_for_date(SimpleDate::new(2026, 4, 5));
        assert_eq!(
            easter_2026.holiday.as_ref().map(|h| h.id.as_str()),
            Some("resurrection-sunday")
        );
        assert_eq!(easter_2026.display_reference(), "Matthew 28:9");

        let easter_week_day1 = select_verse_for_date(SimpleDate::new(2026, 4, 7));
        assert_eq!(
            easter_week_day1.holiday.as_ref().map(|h| h.id.as_str()),
            Some("post-resurrection-sunday")
        );
        assert_eq!(easter_week_day1.holiday_day_index, Some(1));
        assert_eq!(easter_week_day1.display_reference(), "John 20:27–28");

        let reformation_2026 = select_verse_for_date(SimpleDate::new(2026, 10, 31));
        assert_eq!(
            reformation_2026.holiday.as_ref().map(|h| h.id.as_str()),
            Some("reformation-day")
        );
        assert_eq!(reformation_2026.display_reference(), "Romans 3:23–24");

        let xmas_2026 = select_verse_for_date(SimpleDate::new(2026, 12, 25));
        assert_eq!(
            xmas_2026.holiday.as_ref().map(|h| h.id.as_str()),
            Some("christmas")
        );
        assert_eq!(xmas_2026.display_reference(), "Isaiah 9:6");

        let xmas_2027 = select_verse_for_date(SimpleDate::new(2027, 12, 25));
        assert_eq!(
            xmas_2027.holiday.as_ref().map(|h| h.id.as_str()),
            Some("christmas")
        );
        assert_eq!(xmas_2027.display_reference(), "Luke 2:20");
    }

    #[test]
    fn test_dataset_integrity_and_all_usfm_codes_mapped() {
        let ds = dataset();
        assert_eq!(ds.holidays.len(), 27);
        assert_eq!(ds.verses.len(), 821);
        for entry in &ds.verses {
            let book = usfm_to_canonical_book(&entry.book)
                .unwrap_or_else(|| panic!("Unmapped USFM code: {}", entry.book));
            assert!(
                crate::backend::verse_key::find_book(book).is_some(),
                "Canonical book {} not found in BIBLE_BOOKS",
                book
            );
        }
    }

    #[test]
    fn test_resolve_verse_text_and_fallback_formatting() {
        let mgr = SwordManager::new();
        // Multi-verse range: 2026-04-07 -> John 20:27-28
        let sel = select_verse_for_date(SimpleDate::new(2026, 4, 7));
        let resolved = resolve_verse_text(&mgr, &sel, "KJV", None)
            .expect("KJV must resolve John 20:27-28");
        assert_eq!(resolved.translation, "KJV");
        assert!(!resolved.did_fallback);
        assert_eq!(resolved.verses.len(), 2);
        assert_eq!(resolved.verses[0].0, 27);
        assert_eq!(resolved.verses[1].0, 28);
        assert!(resolved.pango_markup().contains("rise=\"5500\""));
        assert!(resolved.pango_markup().contains("&#8201;"));
        assert!(resolved.clipboard_text(&sel).ends_with("John 20:27-28 KJV"));

        // Requesting a module without the book falls back to KJV and flags did_fallback
        let fallback = resolve_verse_text(&mgr, &sel, "TR_MISSING", None)
            .expect("Must fall back to bundled KJV");
        assert_eq!(fallback.translation, "KJV");
        assert_eq!(fallback.requested_translation, "TR_MISSING");
        assert!(fallback.did_fallback);

        // Single verse: 2026-12-25 -> Isaiah 9:6
        let single_sel = select_verse_for_date(SimpleDate::new(2026, 12, 25));
        let single_res = resolve_verse_text(&mgr, &single_sel, "KJV", None)
            .expect("KJV must resolve Isaiah 9:6");
        assert_eq!(single_res.verses.len(), 1);
        assert!(!single_res.pango_markup().contains("rise=\"5500\""));
        assert!(single_res.clipboard_text(&single_sel).ends_with("Isaiah 9:6 KJV"));
    }
}
