use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Testament {
    OldTestament,
    Apocrypha,
    NewTestament,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BibleBook {
    pub name: &'static str,
    pub osis_name: &'static str,
    pub abbreviations: &'static [&'static str],
    pub testament: Testament,
    pub chapter_count: u32,
}

pub static BIBLE_BOOKS: &[BibleBook] = &[
    // Old Testament
    BibleBook { name: "Genesis", osis_name: "Gen", abbreviations: &["gen", "ge", "gn"], testament: Testament::OldTestament, chapter_count: 50 },
    BibleBook { name: "Exodus", osis_name: "Exod", abbreviations: &["exod", "exo", "ex"], testament: Testament::OldTestament, chapter_count: 40 },
    BibleBook { name: "Leviticus", osis_name: "Lev", abbreviations: &["lev", "le", "lv"], testament: Testament::OldTestament, chapter_count: 27 },
    BibleBook { name: "Numbers", osis_name: "Num", abbreviations: &["num", "nu", "nm", "nb"], testament: Testament::OldTestament, chapter_count: 36 },
    BibleBook { name: "Deuteronomy", osis_name: "Deut", abbreviations: &["deut", "deu", "de", "dt"], testament: Testament::OldTestament, chapter_count: 34 },
    BibleBook { name: "Joshua", osis_name: "Josh", abbreviations: &["josh", "jos", "jsh"], testament: Testament::OldTestament, chapter_count: 24 },
    BibleBook { name: "Judges", osis_name: "Judg", abbreviations: &["judg", "jdg", "jg", "jdgs"], testament: Testament::OldTestament, chapter_count: 21 },
    BibleBook { name: "Ruth", osis_name: "Ruth", abbreviations: &["ruth", "rut", "rth", "ru"], testament: Testament::OldTestament, chapter_count: 4 },
    BibleBook { name: "1 Samuel", osis_name: "1Sam", abbreviations: &["1sam", "1sa", "1s"], testament: Testament::OldTestament, chapter_count: 31 },
    BibleBook { name: "2 Samuel", osis_name: "2Sam", abbreviations: &["2sam", "2sa", "2s"], testament: Testament::OldTestament, chapter_count: 24 },
    BibleBook { name: "1 Kings", osis_name: "1Kgs", abbreviations: &["1kgs", "1kg", "1ki", "1kin", "1king", "1k"], testament: Testament::OldTestament, chapter_count: 22 },
    BibleBook { name: "2 Kings", osis_name: "2Kgs", abbreviations: &["2kgs", "2kg", "2ki", "2kin", "2king", "2k"], testament: Testament::OldTestament, chapter_count: 25 },
    BibleBook { name: "1 Chronicles", osis_name: "1Chr", abbreviations: &["1chr", "1ch"], testament: Testament::OldTestament, chapter_count: 29 },
    BibleBook { name: "2 Chronicles", osis_name: "2Chr", abbreviations: &["2chr", "2ch"], testament: Testament::OldTestament, chapter_count: 36 },
    BibleBook { name: "Ezra", osis_name: "Ezra", abbreviations: &["ezra", "ezr"], testament: Testament::OldTestament, chapter_count: 10 },
    BibleBook { name: "Nehemiah", osis_name: "Neh", abbreviations: &["neh", "ne"], testament: Testament::OldTestament, chapter_count: 13 },
    BibleBook { name: "Esther", osis_name: "Esth", abbreviations: &["esth", "est", "es"], testament: Testament::OldTestament, chapter_count: 10 },
    BibleBook { name: "Job", osis_name: "Job", abbreviations: &["job", "jb"], testament: Testament::OldTestament, chapter_count: 42 },
    BibleBook { name: "Psalms", osis_name: "Ps", abbreviations: &["ps", "psalm", "psalms", "psa", "pss"], testament: Testament::OldTestament, chapter_count: 150 },
    BibleBook { name: "Proverbs", osis_name: "Prov", abbreviations: &["prov", "pro", "pr", "prv"], testament: Testament::OldTestament, chapter_count: 31 },
    BibleBook { name: "Ecclesiastes", osis_name: "Eccl", abbreviations: &["eccl", "ecc", "ec", "qoh"], testament: Testament::OldTestament, chapter_count: 12 },
    BibleBook { name: "Song of Solomon", osis_name: "Song", abbreviations: &["song", "sng", "sos", "sol", "ss", "canticles", "cant", "songofsongs"], testament: Testament::OldTestament, chapter_count: 8 },
    BibleBook { name: "Isaiah", osis_name: "Isa", abbreviations: &["isa", "is"], testament: Testament::OldTestament, chapter_count: 66 },
    BibleBook { name: "Jeremiah", osis_name: "Jer", abbreviations: &["jer", "je", "jr"], testament: Testament::OldTestament, chapter_count: 52 },
    BibleBook { name: "Lamentations", osis_name: "Lam", abbreviations: &["lam", "la"], testament: Testament::OldTestament, chapter_count: 5 },
    BibleBook { name: "Ezekiel", osis_name: "Ezek", abbreviations: &["ezek", "eze", "ezk"], testament: Testament::OldTestament, chapter_count: 48 },
    BibleBook { name: "Daniel", osis_name: "Dan", abbreviations: &["dan", "da", "dn"], testament: Testament::OldTestament, chapter_count: 12 },
    BibleBook { name: "Hosea", osis_name: "Hos", abbreviations: &["hos", "ho"], testament: Testament::OldTestament, chapter_count: 14 },
    BibleBook { name: "Joel", osis_name: "Joel", abbreviations: &["joel", "joe", "jol", "jl"], testament: Testament::OldTestament, chapter_count: 3 },
    BibleBook { name: "Amos", osis_name: "Amos", abbreviations: &["amos", "amo", "am"], testament: Testament::OldTestament, chapter_count: 9 },
    BibleBook { name: "Obadiah", osis_name: "Obad", abbreviations: &["obad", "oba", "ob"], testament: Testament::OldTestament, chapter_count: 1 },
    BibleBook { name: "Jonah", osis_name: "Jonah", abbreviations: &["jonah", "jon", "jnh"], testament: Testament::OldTestament, chapter_count: 4 },
    BibleBook { name: "Micah", osis_name: "Mic", abbreviations: &["mic", "mc"], testament: Testament::OldTestament, chapter_count: 7 },
    BibleBook { name: "Nahum", osis_name: "Nah", abbreviations: &["nah", "nam", "na"], testament: Testament::OldTestament, chapter_count: 3 },
    BibleBook { name: "Habakkuk", osis_name: "Hab", abbreviations: &["hab", "hb"], testament: Testament::OldTestament, chapter_count: 3 },
    BibleBook { name: "Zephaniah", osis_name: "Zeph", abbreviations: &["zeph", "zep", "zp"], testament: Testament::OldTestament, chapter_count: 3 },
    BibleBook { name: "Haggai", osis_name: "Hag", abbreviations: &["hag", "hg"], testament: Testament::OldTestament, chapter_count: 2 },
    BibleBook { name: "Zechariah", osis_name: "Zech", abbreviations: &["zech", "zec", "zc"], testament: Testament::OldTestament, chapter_count: 14 },
    BibleBook { name: "Malachi", osis_name: "Mal", abbreviations: &["mal", "ml"], testament: Testament::OldTestament, chapter_count: 4 },

    // Apocrypha / Deuterocanonical Books (KJVA Canon)
    BibleBook { name: "1 Esdras", osis_name: "1Esd", abbreviations: &["1esd", "1esdras", "1 esdras", "i esdras"], testament: Testament::Apocrypha, chapter_count: 9 },
    BibleBook { name: "2 Esdras", osis_name: "2Esd", abbreviations: &["2esd", "2esdras", "2 esdras", "ii esdras"], testament: Testament::Apocrypha, chapter_count: 16 },
    BibleBook { name: "Tobit", osis_name: "Tob", abbreviations: &["tob", "tobit"], testament: Testament::Apocrypha, chapter_count: 14 },
    BibleBook { name: "Judith", osis_name: "Jdt", abbreviations: &["jdt", "judith", "jth"], testament: Testament::Apocrypha, chapter_count: 16 },
    BibleBook { name: "Additions to Esther", osis_name: "AddEsth", abbreviations: &["addesth", "rest of esther"], testament: Testament::Apocrypha, chapter_count: 16 },
    BibleBook { name: "Wisdom", osis_name: "Wis", abbreviations: &["wis", "wisdom", "wisdom of solomon"], testament: Testament::Apocrypha, chapter_count: 19 },
    BibleBook { name: "Sirach", osis_name: "Sir", abbreviations: &["sir", "sirach", "ecclesiasticus"], testament: Testament::Apocrypha, chapter_count: 51 },
    BibleBook { name: "Baruch", osis_name: "Bar", abbreviations: &["bar", "baruch"], testament: Testament::Apocrypha, chapter_count: 6 },
    BibleBook { name: "Prayer of Azariah", osis_name: "PrAzar", abbreviations: &["prazar", "azariah", "song of the three holy children", "song of three children"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "Susanna", osis_name: "Sus", abbreviations: &["sus", "susanna"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "Bel and the Dragon", osis_name: "Bel", abbreviations: &["bel", "bel and the dragon"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "Prayer of Manasses", osis_name: "PrMan", abbreviations: &["prman", "manasses", "prayer of manasseh"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "1 Maccabees", osis_name: "1Macc", abbreviations: &["1macc", "1 maccabees", "i maccabees", "1 mac"], testament: Testament::Apocrypha, chapter_count: 16 },
    BibleBook { name: "2 Maccabees", osis_name: "2Macc", abbreviations: &["2macc", "2 maccabees", "ii maccabees", "2 mac"], testament: Testament::Apocrypha, chapter_count: 15 },
    BibleBook { name: "Esther (Greek)", osis_name: "EsthGr", abbreviations: &["esthgr", "greek esther", "esther greek", "esg"], testament: Testament::Apocrypha, chapter_count: 16 },
    BibleBook { name: "Letter of Jeremiah", osis_name: "EpJer", abbreviations: &["epjer", "epistle of jeremiah", "epistle of jeremy", "letter of jeremiah", "lje"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "Additions to Daniel", osis_name: "AddDan", abbreviations: &["adddan", "additions to daniel", "danadd"], testament: Testament::Apocrypha, chapter_count: 3 },
    BibleBook { name: "3 Maccabees", osis_name: "3Macc", abbreviations: &["3macc", "3 maccabees", "iii maccabees", "3 mac", "3ma"], testament: Testament::Apocrypha, chapter_count: 7 },
    BibleBook { name: "4 Maccabees", osis_name: "4Macc", abbreviations: &["4macc", "4 maccabees", "iv maccabees", "4 mac", "4ma"], testament: Testament::Apocrypha, chapter_count: 18 },
    BibleBook { name: "Psalm 151", osis_name: "AddPs", abbreviations: &["addps", "additional psalm", "psalm 151", "ps151", "ps2"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "Laodiceans", osis_name: "EpLao", abbreviations: &["eplao", "laodiceans", "epistle to the laodiceans", "lao"], testament: Testament::Apocrypha, chapter_count: 1 },
    BibleBook { name: "Psalms of Solomon", osis_name: "PssSol", abbreviations: &["psssol", "psalms of solomon", "pssol"], testament: Testament::Apocrypha, chapter_count: 18 },
    BibleBook { name: "Odes", osis_name: "Odes", abbreviations: &["odes", "ode"], testament: Testament::Apocrypha, chapter_count: 14 },
    BibleBook { name: "1 Enoch", osis_name: "1En", abbreviations: &["1en", "1 enoch", "i enoch", "enoch"], testament: Testament::Apocrypha, chapter_count: 108 },
    BibleBook { name: "Fourteenth Vision of Daniel", osis_name: "FVD", abbreviations: &["fvd", "14th vision of daniel", "fourteenth vision of daniel"], testament: Testament::Apocrypha, chapter_count: 1 },

    // New Testament
    BibleBook { name: "Matthew", osis_name: "Matt", abbreviations: &["matt", "mat", "mt"], testament: Testament::NewTestament, chapter_count: 28 },
    BibleBook { name: "Mark", osis_name: "Mark", abbreviations: &["mark", "mrk", "mar", "mk", "mr"], testament: Testament::NewTestament, chapter_count: 16 },
    BibleBook { name: "Luke", osis_name: "Luke", abbreviations: &["luke", "luk", "lk"], testament: Testament::NewTestament, chapter_count: 24 },
    BibleBook { name: "John", osis_name: "John", abbreviations: &["john", "jhn", "joh", "jn"], testament: Testament::NewTestament, chapter_count: 21 },
    BibleBook { name: "Acts", osis_name: "Acts", abbreviations: &["acts", "act", "ac"], testament: Testament::NewTestament, chapter_count: 28 },
    BibleBook { name: "Romans", osis_name: "Rom", abbreviations: &["rom", "ro", "rm"], testament: Testament::NewTestament, chapter_count: 16 },
    BibleBook { name: "1 Corinthians", osis_name: "1Cor", abbreviations: &["1cor", "1co"], testament: Testament::NewTestament, chapter_count: 16 },
    BibleBook { name: "2 Corinthians", osis_name: "2Cor", abbreviations: &["2cor", "2co"], testament: Testament::NewTestament, chapter_count: 13 },
    BibleBook { name: "Galatians", osis_name: "Gal", abbreviations: &["gal", "ga"], testament: Testament::NewTestament, chapter_count: 6 },
    BibleBook { name: "Ephesians", osis_name: "Eph", abbreviations: &["eph", "ep"], testament: Testament::NewTestament, chapter_count: 6 },
    BibleBook { name: "Philippians", osis_name: "Phil", abbreviations: &["phil", "phi", "php", "pp"], testament: Testament::NewTestament, chapter_count: 4 },
    BibleBook { name: "Colossians", osis_name: "Col", abbreviations: &["col", "co"], testament: Testament::NewTestament, chapter_count: 4 },
    BibleBook { name: "1 Thessalonians", osis_name: "1Thess", abbreviations: &["1thess", "1thes", "1th"], testament: Testament::NewTestament, chapter_count: 5 },
    BibleBook { name: "2 Thessalonians", osis_name: "2Thess", abbreviations: &["2thess", "2thes", "2th"], testament: Testament::NewTestament, chapter_count: 3 },
    BibleBook { name: "1 Timothy", osis_name: "1Tim", abbreviations: &["1tim", "1ti"], testament: Testament::NewTestament, chapter_count: 6 },
    BibleBook { name: "2 Timothy", osis_name: "2Tim", abbreviations: &["2tim", "2ti"], testament: Testament::NewTestament, chapter_count: 4 },
    BibleBook { name: "Titus", osis_name: "Titus", abbreviations: &["titus", "tit", "ti"], testament: Testament::NewTestament, chapter_count: 3 },
    BibleBook { name: "Philemon", osis_name: "Phlm", abbreviations: &["phlm", "phile", "philem", "phm", "pm"], testament: Testament::NewTestament, chapter_count: 1 },
    BibleBook { name: "Hebrews", osis_name: "Heb", abbreviations: &["heb", "he"], testament: Testament::NewTestament, chapter_count: 13 },
    BibleBook { name: "James", osis_name: "Jas", abbreviations: &["jas", "jam", "jm", "ja"], testament: Testament::NewTestament, chapter_count: 5 },
    BibleBook { name: "1 Peter", osis_name: "1Pet", abbreviations: &["1pet", "1pe", "1pt"], testament: Testament::NewTestament, chapter_count: 5 },
    BibleBook { name: "2 Peter", osis_name: "2Pet", abbreviations: &["2pet", "2pe", "2pt"], testament: Testament::NewTestament, chapter_count: 3 },
    BibleBook { name: "1 John", osis_name: "1John", abbreviations: &["1john", "1jhn", "1joh", "1jn", "1jo"], testament: Testament::NewTestament, chapter_count: 5 },
    BibleBook { name: "2 John", osis_name: "2John", abbreviations: &["2john", "2jhn", "2joh", "2jn", "2jo"], testament: Testament::NewTestament, chapter_count: 1 },
    BibleBook { name: "3 John", osis_name: "3John", abbreviations: &["3john", "3jhn", "3joh", "3jn", "3jo"], testament: Testament::NewTestament, chapter_count: 1 },
    BibleBook { name: "Jude", osis_name: "Jude", abbreviations: &["jude", "jud", "jd"], testament: Testament::NewTestament, chapter_count: 1 },
    BibleBook { name: "Revelation", osis_name: "Rev", abbreviations: &["rev", "re", "rv", "apoc"], testament: Testament::NewTestament, chapter_count: 22 },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerseKey {
    pub book: String,
    pub osis_book: String,
    pub chapter: u32,
    pub verse: u32,
}

impl Default for VerseKey {
    fn default() -> Self {
        Self {
            book: "John".to_string(),
            osis_book: "John".to_string(),
            chapter: 1,
            verse: 1,
        }
    }
}

impl fmt::Display for VerseKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}:{}", self.book, self.chapter, self.verse)
    }
}

impl VerseKey {
    pub fn new(book: &str, chapter: u32, verse: u32) -> Self {
        let osis = find_book(book).map(|b| b.osis_name).unwrap_or(book);
        Self {
            book: book.to_string(),
            osis_book: osis.to_string(),
            chapter,
            verse,
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }

        let parts: Vec<&str> = s.split(|c| c == ':' || c == '.' || c == ',').collect();
        let (book_chapter_part, verse_num) = if parts.len() >= 2 {
            (parts[0].trim(), parts[1].trim().parse::<u32>().unwrap_or(1))
        } else {
            (s, 1)
        };

        let last_space = book_chapter_part.rfind(' ');
        let (book_str, chapter_num) = if let Some(idx) = last_space {
            let potential_chap = book_chapter_part[idx + 1..].trim();
            if let Ok(c) = potential_chap.parse::<u32>() {
                (book_chapter_part[..idx].trim(), c)
            } else {
                (book_chapter_part, 1)
            }
        } else {
            (book_chapter_part, 1)
        };

        let book = find_book(book_str)?;
        let chapter = chapter_num.clamp(1, book.chapter_count);

        Some(Self {
            book: book.name.to_string(),
            osis_book: book.osis_name.to_string(),
            chapter,
            verse: verse_num.max(1),
        })
    }

    pub fn next_chapter_in_books(&mut self, books: &[BibleBook]) -> bool {
        if let Some(book_idx) = books.iter().position(|b| b.name == self.book || b.osis_name == self.osis_book) {
            let cur_book = &books[book_idx];
            if self.chapter < cur_book.chapter_count {
                self.chapter += 1;
                self.verse = 1;
                return true;
            } else if book_idx + 1 < books.len() {
                let next_book = &books[book_idx + 1];
                self.book = next_book.name.to_string();
                self.osis_book = next_book.osis_name.to_string();
                self.chapter = 1;
                self.verse = 1;
                return true;
            }
        }
        false
    }

    pub fn prev_chapter_in_books(&mut self, books: &[BibleBook]) -> bool {
        if let Some(book_idx) = books.iter().position(|b| b.name == self.book || b.osis_name == self.osis_book) {
            if self.chapter > 1 {
                self.chapter -= 1;
                self.verse = 1;
                return true;
            } else if book_idx > 0 {
                let prev_book = &books[book_idx - 1];
                self.book = prev_book.name.to_string();
                self.osis_book = prev_book.osis_name.to_string();
                self.chapter = prev_book.chapter_count;
                self.verse = 1;
                return true;
            }
        }
        false
    }

    pub fn next_chapter(&mut self) -> bool {
        self.next_chapter_in_books(BIBLE_BOOKS)
    }

    pub fn prev_chapter(&mut self) -> bool {
        self.prev_chapter_in_books(BIBLE_BOOKS)
    }
}

pub fn find_book(query: &str) -> Option<&'static BibleBook> {
    let raw = query.trim().to_lowercase().replace('.', "").replace('_', " ");
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let clean = if let Some(rest) = collapsed.strip_prefix("iv ") {
        format!("4 {}", rest)
    } else if let Some(rest) = collapsed.strip_prefix("iii ") {
        format!("3 {}", rest)
    } else if let Some(rest) = collapsed.strip_prefix("ii ") {
        format!("2 {}", rest)
    } else if let Some(rest) = collapsed.strip_prefix("i ") {
        format!("1 {}", rest)
    } else {
        collapsed
    };
    let no_space = clean.replace(' ', "");
    for book in BIBLE_BOOKS {
        let b_lower = book.name.to_lowercase();
        let b_no_space = b_lower.replace(' ', "");
        let osis_lower = book.osis_name.to_lowercase();

        if b_lower == clean || b_no_space == no_space || osis_lower == clean || osis_lower == no_space {
            return Some(book);
        }
        for abbr in book.abbreviations {
            let abbr_no_space = abbr.replace(' ', "");
            if *abbr == clean || *abbr == no_space || abbr_no_space == no_space {
                return Some(book);
            }
        }
    }
    None
}

/// Returns the canonical index of a book in `BIBLE_BOOKS` matching either its
/// display name or OSIS identifier (case-insensitively).
pub fn book_canonical_order(osis_or_name: &str) -> Option<u32> {
    let q = osis_or_name.trim();
    BIBLE_BOOKS
        .iter()
        .position(|b| b.name.eq_ignore_ascii_case(q) || b.osis_name.eq_ignore_ascii_case(q))
        .map(|idx| idx as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_reference() {
        let vk = VerseKey::parse("John 3:16").expect("Failed to parse John 3:16");
        assert_eq!(vk.book, "John");
        assert_eq!(vk.osis_book, "John");
        assert_eq!(vk.chapter, 3);
        assert_eq!(vk.verse, 16);
    }

    #[test]
    fn test_parse_abbreviations() {
        let vk1 = VerseKey::parse("gen 1:1").expect("Failed to parse gen 1:1");
        assert_eq!(vk1.book, "Genesis");
        assert_eq!(vk1.chapter, 1);
        assert_eq!(vk1.verse, 1);

        let vk2 = VerseKey::parse("1 cor 13:4").expect("Failed to parse 1 cor 13:4");
        assert_eq!(vk2.book, "1 Corinthians");
        assert_eq!(vk2.chapter, 13);
        assert_eq!(vk2.verse, 4);

        let vk3 = VerseKey::parse("Rev 22:21").expect("Failed to parse Rev 22:21");
        assert_eq!(vk3.book, "Revelation");
        assert_eq!(vk3.chapter, 22);
        assert_eq!(vk3.verse, 21);
    }

    #[test]
    fn test_chapter_navigation() {
        let mut vk = VerseKey::new("Genesis", 50, 1);
        assert!(vk.next_chapter());
        assert_eq!(vk.book, "Exodus");
        assert_eq!(vk.chapter, 1);

        assert!(vk.prev_chapter());
        assert_eq!(vk.book, "Genesis");
        assert_eq!(vk.chapter, 50);

        let mut first = VerseKey::new("Genesis", 1, 1);
        assert!(!first.prev_chapter());

        let mut last = VerseKey::new("Revelation", 22, 1);
        assert!(!last.next_chapter());
    }

    #[test]
    fn test_find_book_commentary_abbreviations_and_roman_prefixes() {
        assert_eq!(find_book("Deu").map(|b| b.name), Some("Deuteronomy"));
        assert_eq!(find_book("Jam").map(|b| b.name), Some("James"));
        assert_eq!(find_book("Phi").map(|b| b.name), Some("Philippians"));
        assert_eq!(find_book("1_Cor").map(|b| b.name), Some("1 Corinthians"));
        assert_eq!(find_book("I Cor").map(|b| b.name), Some("1 Corinthians"));
        assert_eq!(find_book("II Kgs").map(|b| b.name), Some("2 Kings"));
        assert_eq!(find_book("III John").map(|b| b.name), Some("3 John"));
        assert_eq!(find_book("Sng").map(|b| b.name), Some("Song of Solomon"));
        assert_eq!(find_book("1Jo").map(|b| b.name), Some("1 John"));
        assert_eq!(find_book("Apoc").map(|b| b.name), Some("Revelation"));
    }
}
